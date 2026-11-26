//! End-to-end CLI integration tests for the `leap` binary.
//!
//! These tests run the actual `leap` binary (CARGO_BIN_EXE_leap) and compare
//! its output against direct leap_stats / leap_data API calls, requiring
//! exact numerical parity.

use std::path::Path;
use std::process::Command;

use leap_core::{CancelToken, RowId, SelectionSet};
use leap_data::io::{import_csv, export_parquet};
use leap_stats::descriptives::{descriptives, SeriesPoint};
use leap_stats::diagnostics::{residual_diagnostics, DiagnosticsInput};
use leap_stats::ols::{fit_ols, Basis, OlsSpec};
use leap_stats::profiler::{even_grid, OlsProfileModel, PredictorSpec};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn leap_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_leap"))
}

fn run_leap(args: &[&str]) -> (i32, String, String) {
    let output = leap_bin().args(args).output().expect("run leap");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    (code, stdout, stderr)
}

fn run_ok(args: &[&str]) -> serde_json::Value {
    let (code, stdout, stderr) = run_leap(args);
    assert!(
        code == 0,
        "expected success (code {code})\nstdout: {stdout}\nstderr: {stderr}"
    );
    serde_json::from_str(&stdout).expect("stdout should be valid JSON")
}

fn write_csv(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
}

/// Write a parquet fixture by importing a CSV and re-exporting (leap-cli has
/// no direct arrow dependency of its own).
fn write_parquet_from_csv(csv_path: &Path, parquet_path: &Path) {
    let outcome = import_csv(csv_path).unwrap();
    export_parquet(&outcome.batch, parquet_path).unwrap();
}

/// Deterministic test dataset: y = 2 + 3x1 - 1.5x2 with mild variation,
/// 12 rows. No missing cells.
fn sample_rows() -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut zs = Vec::new();
    for i in 0..12 {
        let x1 = -2.0 + 0.4 * i as f64;
        let x2 = 0.5 + 0.2 * (i as f64).sin() * 2.0;
        let y = 2.0 + 3.0 * x1 - 1.5 * x2 + 0.3 * (i as f64 * 0.7).sin();
        xs.push(x1);
        zs.push(x2);
        ys.push(y);
    }
    (ys, xs, zs)
}

fn sample_csv_text() -> String {
    let (ys, xs, zs) = sample_rows();
    let mut s = String::from("y,x1,x2\n");
    for i in 0..ys.len() {
        s.push_str(&format!("{},{},{}\n", ys[i], xs[i], zs[i]));
    }
    s
}

fn assert_close(a: f64, b: f64, tol: f64, msg: &str) {
    assert!(
        (a - b).abs() <= tol,
        "{msg}: {a} vs {b} (tol {tol})"
    );
}

// ---------------------------------------------------------------------------
// inspect
// ---------------------------------------------------------------------------

#[test]
fn inspect_csv_summary() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());

    let out = run_ok(&["inspect", csv.to_str().unwrap()]);
    assert_eq!(out["format"], "csv");
    assert_eq!(out["row_count"], 12);
    let cols = out["columns"].as_array().unwrap();
    let names: Vec<&str> = cols.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["y", "x1", "x2"]);

    // Descriptives parity with leap_stats.
    let outcome = import_csv(&csv).unwrap();
    assert_eq!(outcome.batch.num_rows(), 12);
    let data = {
        // Rebuild the same series the CLI sees (no missing values here).
        let (ys, xs, zs) = sample_rows();
        let _ = outcome;
        (ys, xs, zs)
    };
    let y_pts: Vec<SeriesPoint> = data.0.iter().enumerate()
        .map(|(i, v)| SeriesPoint::value(RowId(i as u64), *v))
        .collect();
    let d = descriptives(&y_pts);
    assert_close(
        out["columns"][0]["descriptives"]["mean"].as_f64().unwrap(),
        d.mean.unwrap(),
        1e-12,
        "inspect y mean",
    );
    assert_close(
        out["columns"][0]["descriptives"]["sd"].as_f64().unwrap(),
        d.sd.unwrap(),
        1e-12,
        "inspect y sd",
    );
}

#[test]
fn inspect_parquet_summary() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());
    let pq = dir.path().join("data.parquet");
    write_parquet_from_csv(&csv, &pq);

    let out = run_ok(&["inspect", pq.to_str().unwrap()]);
    assert_eq!(out["format"], "parquet");
    assert_eq!(out["row_count"], 12);
    let cols = out["columns"].as_array().unwrap();
    let names: Vec<&str> = cols.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["y", "x1", "x2"]);
}

#[test]
fn inspect_missing_file_fails() {
    let (code, _stdout, stderr) = run_leap(&["inspect", "/nonexistent/file.csv"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("error:"), "stderr={stderr}");
}

// ---------------------------------------------------------------------------
// fit-ols
// ---------------------------------------------------------------------------

fn direct_ols(y_vals: &[f64], x_vals: &[Vec<f64>], mask: Option<&[bool]>) -> (f64, f64, f64, f64, f64, f64, f64, f64) {
    let names: Vec<String> = vec!["x1".to_string(), "x2".to_string()];
    let spec = OlsSpec {
        y: y_vals,
        x: x_vals,
        selection: mask,
        intercept: true,
        basis: Basis::Linear,
        x_names: Some(&names),
    };
    let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
    (
        fit.coefficients[0].estimate, // intercept
        fit.coefficients[1].estimate, // x1
        fit.coefficients[2].estimate, // x2
        fit.r_squared,
        fit.residual_sd,
        fit.rss,
        fit.tss,
        fit.f_stat,
    )
}

#[test]
fn fit_ols_parity_full_sample() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());

    let out = run_ok(&[
        "fit-ols",
        csv.to_str().unwrap(),
        "--y", "y",
        "--x", "x1,x2",
        "--json",
    ]);

    let (ys, xs, zs) = sample_rows();
    let x_vals: Vec<Vec<f64>> = (0..12).map(|i| vec![xs[i], zs[i]]).collect();
    let (intercept, b1, b2, r2, resid_sd, rss, tss, f_stat) = direct_ols(&ys, &x_vals, None);

    assert_close(out["n_total"].as_u64().unwrap() as f64, 12.0, 0.0, "n_total");
    assert_eq!(out["n_used"].as_u64().unwrap(), 12);
    assert_eq!(out["selected_only"], false);

    let coefs = out["coefficients"].as_array().unwrap();
    assert_eq!(coefs.len(), 3);
    assert!(coefs[0]["name"].as_str().unwrap().contains("Intercept"));
    assert_close(coefs[0]["estimate"].as_f64().unwrap(), intercept, 1e-10, "intercept");
    assert_close(coefs[1]["estimate"].as_f64().unwrap(), b1, 1e-10, "b_x1");
    assert_close(coefs[2]["estimate"].as_f64().unwrap(), b2, 1e-10, "b_x2");
    assert_close(out["r_squared"].as_f64().unwrap(), r2, 1e-12, "r_squared");
    assert_close(out["residual_sd"].as_f64().unwrap(), resid_sd, 1e-12, "residual_sd");
    assert_close(out["rss"].as_f64().unwrap(), rss, 1e-12, "rss");
    assert_close(out["tss"].as_f64().unwrap(), tss, 1e-12, "tss");
    assert_close(out["f_stat"].as_f64().unwrap(), f_stat, 1e-10, "f_stat");

    // Diagnostics parity: same eligible rows, same inputs.
    let names: Vec<String> = vec!["x1".to_string(), "x2".to_string()];
    let diag_input = DiagnosticsInput {
        row_ids: (0..12).map(|i| RowId(i as u64)).collect(),
        y: ys.clone(),
        design: (0..12).map(|i| vec![1.0, xs[i], zs[i]]).collect(),
    };
    let diag_direct = residual_diagnostics(&diag_input).unwrap();
    assert_close(
        out["diagnostics"]["leverage_trace"].as_f64().unwrap(),
        diag_direct.leverage_trace,
        1e-8,
        "leverage_trace",
    );
    assert_eq!(out["diagnostics"]["rows"].as_array().unwrap().len(), 12);
    assert_close(
        out["diagnostics"]["rss"].as_f64().unwrap(),
        diag_direct.rss,
        1e-8,
        "diagnostics rss",
    );

    // Profiler parity: same construction as the CLI.
    let s2 = resid_sd * resid_sd;
    let spec = OlsSpec {
        y: &ys,
        x: &x_vals,
        selection: None,
        intercept: true,
        basis: Basis::Linear,
        x_names: Some(&names),
    };
    let fit_direct = fit_ols(&spec, &CancelToken::new()).unwrap();
    let mut means = Vec::new();
    let mut mins = Vec::new();
    let mut maxs = Vec::new();
    for j in 0..2 {
        let vals: Vec<f64> = (0..12).map(|i| x_vals[i][j]).collect();
        means.push(vals.iter().sum::<f64>() / 12.0);
        mins.push(vals.iter().cloned().fold(f64::INFINITY, f64::min));
        maxs.push(vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    }
    let cov_factor: Vec<Vec<f64>> = fit_direct.covariance.iter()
        .map(|row| row.iter().map(|v| v / s2).collect())
        .collect();
    let model = OlsProfileModel {
        coefficients: fit_direct.coefficients.iter().map(|c| c.estimate).collect(),
        cov_factor,
        residual_sd: fit_direct.residual_sd,
        df: fit_direct.df_residual,
        predictors: (0..2)
            .map(|j| PredictorSpec {
                name: names[j].clone(),
                mean: means[j],
                min: mins[j],
                max: maxs[j],
            })
            .collect(),
        settings: means.clone(),
    };
    let slices = out["profiler"].as_array().unwrap();
    assert_eq!(slices.len(), 2);
    for (j, slice) in slices.iter().enumerate() {
        let grid = even_grid(mins[j], maxs[j], 21).unwrap();
        let direct = model.profile_predictor(j, &grid).unwrap();
        let points = slice["points"].as_array().unwrap();
        assert_eq!(points.len(), 21);
        for (a, b) in points.iter().zip(direct.points.iter()) {
            assert_close(a["predicted_y"].as_f64().unwrap(), b.predicted_y, 1e-9, "profile predicted_y");
            assert_close(a["ci_upper"].as_f64().unwrap(), b.ci_upper, 1e-9, "ci_upper");
            assert_close(a["pi_lower"].as_f64().unwrap(), b.pi_lower, 1e-9, "pi_lower");
        }
    }
}

#[test]
fn fit_ols_selected_subset_parity() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());

    let out = run_ok(&[
        "fit-ols",
        csv.to_str().unwrap(),
        "--y", "y",
        "--x", "x1,x2",
        "--selected", "0,2,4,6,8,10",
        "--json",
    ]);

    let (ys, xs, zs) = sample_rows();
    let x_vals: Vec<Vec<f64>> = (0..12).map(|i| vec![xs[i], zs[i]]).collect();
    let sel: Vec<u64> = vec![0, 2, 4, 6, 8, 10];
    let sel_set = SelectionSet::from_ids(sel.iter().map(|&id| RowId(id)));
    let mask: Vec<bool> = (0..12).map(|i| sel_set.contains(RowId(i as u64))).collect();

    let (intercept, b1, b2, r2, resid_sd, _rss, _tss, _f) = direct_ols(&ys, &x_vals, Some(&mask));

    assert_eq!(out["selected_only"], true);
    assert_eq!(out["n_used"].as_u64().unwrap(), 6);
    assert_eq!(out["n_excluded_unselected"].as_u64().unwrap(), 6);
    let coefs = out["coefficients"].as_array().unwrap();
    assert_close(coefs[0]["estimate"].as_f64().unwrap(), intercept, 1e-10, "intercept");
    assert_close(coefs[1]["estimate"].as_f64().unwrap(), b1, 1e-10, "b_x1");
    assert_close(coefs[2]["estimate"].as_f64().unwrap(), b2, 1e-10, "b_x2");
    assert_close(out["r_squared"].as_f64().unwrap(), r2, 1e-12, "r_squared");
    assert_close(out["residual_sd"].as_f64().unwrap(), resid_sd, 1e-12, "residual_sd");
}

#[test]
fn fit_ols_missing_y_column_fails() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());
    let (code, _stdout, stderr) = run_leap(&[
        "fit-ols",
        csv.to_str().unwrap(),
        "--y", "nope",
        "--x", "x1",
    ]);
    assert_ne!(code, 0);
    assert!(stderr.contains("unknown column"), "stderr={stderr}");
}

#[test]
fn fit_ols_rejects_non_numeric_column() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, "y,s\n1,a\n2,b\n3,c\n4,d\n5,e\n");
    let (code, _stdout, stderr) = run_leap(&[
        "fit-ols",
        csv.to_str().unwrap(),
        "--y", "y",
        "--x", "s",
    ]);
    assert_ne!(code, 0);
    assert!(stderr.contains("not numeric"), "stderr={stderr}");
}

// ---------------------------------------------------------------------------
// export-svg
// ---------------------------------------------------------------------------

#[test]
fn export_svg_produces_svg() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());
    let svg = dir.path().join("plot.svg");

    let out = run_ok(&[
        "export-svg",
        csv.to_str().unwrap(),
        "--x", "x1",
        "--y", "y",
        "--out", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["points"].as_u64().unwrap(), 12);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<svg"), "svg missing root: {text}");
    assert!(text.contains("</svg>"), "svg unclosed: {text}");
}

#[test]
fn export_svg_is_deterministic_and_marks_selection() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());
    let svg1 = dir.path().join("p1.svg");
    let svg2 = dir.path().join("p2.svg");
    let svg3 = dir.path().join("p3.svg");

    run_ok(&["export-svg", csv.to_str().unwrap(), "--x", "x1", "--y", "y", "--out", svg1.to_str().unwrap()]);
    run_ok(&["export-svg", csv.to_str().unwrap(), "--x", "x1", "--y", "y", "--out", svg2.to_str().unwrap()]);
    let out3 = run_ok(&["export-svg", csv.to_str().unwrap(), "--x", "x1", "--y", "y", "--out", svg3.to_str().unwrap(), "--selected", "0,1,2"]);

    assert_eq!(std::fs::read_to_string(&svg1).unwrap(), std::fs::read_to_string(&svg2).unwrap());
    assert_eq!(out3["selected_points"].as_u64().unwrap(), 3);
    // The selected variant differs from the unselected one.
    assert_ne!(std::fs::read_to_string(&svg1).unwrap(), std::fs::read_to_string(&svg3).unwrap());
}

// ---------------------------------------------------------------------------
// project save/open
// ---------------------------------------------------------------------------

#[test]
fn project_save_and_open_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    let proj = dir.path().join("proj.leap");
    write_csv(&csv, &sample_csv_text());

    let save = run_ok(&[
        "project", "save",
        csv.to_str().unwrap(),
        "--out", proj.to_str().unwrap(),
    ]);
    assert_eq!(save["row_count"], 12);
    assert_eq!(save["version"], 1);
    assert_eq!(save["format"], "csv");

    let open = run_ok(&["project", "open", proj.to_str().unwrap()]);
    assert_eq!(open["row_count"], 12);
    assert_eq!(open["version"], 1);
    assert_eq!(open["dataset_id"], csv.to_str().unwrap());
    // Project columns are stored in a BTreeMap, so they enumerate sorted.
    let names: Vec<&str> = open["columns"].as_array().unwrap()
        .iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["row_id", "x1", "x2", "y"]);
    // Selections and analyses are empty by construction.
    assert_eq!(open["selections"].as_array().unwrap().len(), 0);
    assert_eq!(open["analyses"].as_array().unwrap().len(), 0);
}

#[test]
fn project_open_missing_fails() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path().join("nope.leap");
    let (code, _stdout, stderr) = run_leap(&["project", "open", proj.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(stderr.contains("error:"), "stderr={stderr}");
}

// ---------------------------------------------------------------------------
// Parquet parity
// ---------------------------------------------------------------------------

#[test]
fn fit_ols_parquet_parity() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    write_csv(&csv, &sample_csv_text());
    let pq = dir.path().join("data.parquet");
    write_parquet_from_csv(&csv, &pq);

    let out = run_ok(&[
        "fit-ols",
        pq.to_str().unwrap(),
        "--y", "y",
        "--x", "x1,x2",
        "--json",
    ]);
    assert_eq!(out["format"], "parquet");
    let (ys, xs, zs) = sample_rows();
    let x_vals: Vec<Vec<f64>> = (0..12).map(|i| vec![xs[i], zs[i]]).collect();
    let (_i, b1, _b2, r2, resid_sd, _rss, _tss, _f) = direct_ols(&ys, &x_vals, None);
    assert_close(out["r_squared"].as_f64().unwrap(), r2, 1e-12, "r_squared (parquet)");
    assert_close(out["residual_sd"].as_f64().unwrap(), resid_sd, 1e-12, "residual_sd (parquet)");
    let coefs = out["coefficients"].as_array().unwrap();
    assert_close(coefs[1]["estimate"].as_f64().unwrap(), b1, 1e-10, "b_x1 (parquet)");
}

// ---------------------------------------------------------------------------
// workspace inspect (.leapw)
// ---------------------------------------------------------------------------

#[test]
fn workspace_inspect_valid_relative_dataset() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let ws_dir = dir.path().join("workspaces");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();

    let csv = data_dir.join("sample.csv");
    write_csv(&csv, &sample_csv_text());

    let ws_path = ws_dir.join("study.leapw");
    let doc = serde_json::json!({
        "format": "leap-workspace",
        "schema_version": 1,
        "workspace": {
            "profile": "ClassicWorkbench"
        },
        "dataset": {
            "kind": "file",
            "path": "../data/sample.csv",
            "fallback_absolute": csv.to_str().unwrap(),
            "expected_rows": 12,
            "expected_columns": 3
        },
        "reports": [
            { "id": 1, "platform": "Distribution", "title": "Distribution of y" },
            { "id": 2, "platform": "FitYByX", "title": "Fit y by x1" }
        ],
        "graph_builder": {
            "open": true,
            "x": "x1",
            "y": "y"
        },
        "formulas": [
            { "name": "z", "expression": "x1 + x2" },
            { "name": "y_centered", "expression": "y - 2.0" }
        ],
        "sidebar": {
            "scripts": [
                { "id": "s1", "name": "Distribution y" },
                { "id": "s2", "name": "OLS y ~ x1 + x2" },
                { "id": "s3", "name": "Graph Builder" }
            ]
        },
        "row_states": [
            { "selected": true, "excluded": false, "hidden": false, "labeled": true },
            { "selected": false, "excluded": true, "hidden": true, "labeled": false },
            { "selected": true, "excluded": false, "hidden": false, "labeled": false },
            { "selected": false, "excluded": true, "hidden": false, "labeled": true }
        ]
    });
    std::fs::write(&ws_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let out = run_ok(&["workspace", "inspect", ws_path.to_str().unwrap()]);
    assert_eq!(out["workspace"], ws_path.to_str().unwrap());
    assert_eq!(out["format"], "leap-workspace");
    assert_eq!(out["schema_version"], 1);
    assert_eq!(out["dataset_kind"], "file");
    assert_eq!(out["dataset_path"], "../data/sample.csv");
    assert_eq!(out["resolved_dataset_path"], csv.to_str().unwrap());
    assert_eq!(out["dataset_exists"], true);
    assert_eq!(out["report_count"], 2);
    assert_eq!(
        out["report_platforms"],
        serde_json::json!(["Distribution", "FitYByX"])
    );
    assert_eq!(out["graph_builder_open"], true);
    assert_eq!(out["formula_count"], 2);
    assert_eq!(out["script_count"], 3);
    assert_eq!(out["row_states"]["selected"], 2);
    assert_eq!(out["row_states"]["excluded"], 2);
    assert_eq!(out["row_states"]["hidden"], 1);
    assert_eq!(out["row_states"]["labeled"], 2);
    assert_eq!(out["profile"], "ClassicWorkbench");
}

#[test]
fn workspace_inspect_missing_dataset_reports_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("workspaces");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let ws_path = ws_dir.join("missing_data.leapw");
    let doc = serde_json::json!({
        "format": "leap-workspace",
        "schema_version": 1,
        "dataset": {
            "kind": "file",
            "path": "../data/does_not_exist.csv",
            "fallback_absolute": "/nonexistent/fallback/does_not_exist.csv",
            "expected_rows": 100,
            "expected_columns": 4
        },
        "reports": [],
        "formulas": [],
        "sidebar": { "scripts": [] },
        "row_states": []
    });
    std::fs::write(&ws_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let out = run_ok(&["workspace", "inspect", ws_path.to_str().unwrap()]);
    assert_eq!(out["format"], "leap-workspace");
    assert_eq!(out["schema_version"], 1);
    assert_eq!(out["dataset_kind"], "file");
    assert_eq!(out["dataset_path"], "../data/does_not_exist.csv");
    assert_eq!(
        out["resolved_dataset_path"],
        dir.path().join("data/does_not_exist.csv").to_str().unwrap()
    );
    assert_eq!(out["dataset_exists"], false);
    assert_eq!(out["report_count"], 0);
    assert_eq!(out["graph_builder_open"], false);
    assert_eq!(out["formula_count"], 0);
    assert_eq!(out["script_count"], 0);
    assert_eq!(out["row_states"]["selected"], 0);
    assert_eq!(out["row_states"]["excluded"], 0);
    assert_eq!(out["row_states"]["hidden"], 0);
    assert_eq!(out["row_states"]["labeled"], 0);
}

#[test]
fn workspace_inspect_falls_back_to_absolute_and_supports_demo() {
    let dir = tempfile::tempdir().unwrap();
    let backup_csv = dir.path().join("backup.csv");
    write_csv(&backup_csv, &sample_csv_text());

    let ws_fallback = dir.path().join("fallback.leapw");
    let fallback_doc = serde_json::json!({
        "format": "leap-workspace",
        "schema_version": 1,
        "dataset": {
            "kind": "file",
            "path": "../moved/missing.csv",
            "fallback_absolute": backup_csv.to_str().unwrap()
        }
    });
    std::fs::write(
        &ws_fallback,
        serde_json::to_string_pretty(&fallback_doc).unwrap(),
    )
    .unwrap();

    let out = run_ok(&["workspace", "inspect", ws_fallback.to_str().unwrap()]);
    assert_eq!(out["dataset_kind"], "file");
    assert_eq!(out["dataset_path"], "../moved/missing.csv");
    assert_eq!(out["resolved_dataset_path"], backup_csv.to_str().unwrap());
    assert_eq!(out["dataset_exists"], true);

    let ws_demo = dir.path().join("demo.leapw");
    let demo_doc = serde_json::json!({
        "format": "leap-workspace",
        "schema_version": 1,
        "workspace": { "profile": "ModernDocked" },
        "dataset": { "kind": "demo" }
    });
    std::fs::write(&ws_demo, serde_json::to_string_pretty(&demo_doc).unwrap()).unwrap();

    let demo_out = run_ok(&["workspace", "inspect", ws_demo.to_str().unwrap()]);
    assert_eq!(demo_out["dataset_kind"], "demo");
    assert!(demo_out["dataset_path"].is_null());
    assert!(demo_out["resolved_dataset_path"].is_null());
    assert_eq!(demo_out["dataset_exists"], true);
    assert_eq!(demo_out["profile"], "ModernDocked");
}

#[test]
fn workspace_inspect_rejects_corrupt_wrong_format_and_unsupported_version() {
    let dir = tempfile::tempdir().unwrap();

    // Corrupt JSON
    let corrupt = dir.path().join("corrupt.leapw");
    std::fs::write(&corrupt, "{ not valid json").unwrap();
    let (code, _stdout, stderr) = run_leap(&["workspace", "inspect", corrupt.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(stderr.contains("error:"), "stderr={stderr}");

    // Wrong format
    let wrong_fmt = dir.path().join("wrong_format.leapw");
    std::fs::write(
        &wrong_fmt,
        serde_json::json!({
            "format": "other-format",
            "schema_version": 1,
            "dataset": { "kind": "demo" }
        })
        .to_string(),
    )
    .unwrap();
    let (code, _stdout, stderr) = run_leap(&["workspace", "inspect", wrong_fmt.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(stderr.contains("unsupported workspace format"), "stderr={stderr}");

    // Unsupported schema_version
    let bad_ver = dir.path().join("bad_version.leapw");
    std::fs::write(
        &bad_ver,
        serde_json::json!({
            "format": "leap-workspace",
            "schema_version": 99,
            "dataset": { "kind": "demo" }
        })
        .to_string(),
    )
    .unwrap();
    let (code, _stdout, stderr) = run_leap(&["workspace", "inspect", bad_ver.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(stderr.contains("unsupported workspace schema_version"), "stderr={stderr}");

    // Missing file
    let missing = dir.path().join("nope.leapw");
    let (code, _stdout, stderr) = run_leap(&["workspace", "inspect", missing.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(stderr.contains("error:"), "stderr={stderr}");
}
