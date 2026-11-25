//! Offline integration tests for the G4 leap-cli subcommands.

use std::path::Path;
use std::process::Command;

fn run_ok(args: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_leap"))
        .args(args)
        .output()
        .expect("run leap");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(code == 0, "expected success (code {code})\nstdout: {stdout}\nstderr: {stderr}");
    serde_json::from_str(&stdout).expect("stdout should be valid JSON")
}

fn run_err(args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_leap"))
        .args(args)
        .output()
        .expect("run leap");
    let code = output.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    (code, stderr)
}

/// Deterministic 12-row dataset with two numeric predictors, a response,
/// a categorical group column and two categorical columns for contingency.
fn sample_csv_text() -> String {
    let mut s = String::from("y,x1,x2,group,cat_a,cat_b\n");
    for i in 0..12 {
        let x1 = -2.0 + 0.4 * i as f64;
        let x2 = 0.5 + 0.2 * (i as f64).sin() * 2.0;
        let y = 2.0 + 3.0 * x1 - 1.5 * x2 + 0.3 * (i as f64 * 0.7).sin();
        let group = if i % 2 == 0 { "A" } else { "B" };
        let cat_a = if i % 3 == 0 { "low" } else { "high" };
        let cat_b = if i % 2 == 0 { "x" } else { "y" };
        s.push_str(&format!("{y},{x1},{x2},{group},{cat_a},{cat_b}\n"));
    }
    s
}

fn write_sample(dir: &Path) -> std::path::PathBuf {
    let csv = dir.join("data.csv");
    std::fs::write(&csv, sample_csv_text()).unwrap();
    csv
}

fn write_binary_csv(dir: &Path) -> std::path::PathBuf {
    let csv = dir.join("binary.csv");
    let mut s = String::from("y,x\n");
    for i in 0..20 {
        // Deterministic pseudo-binary outcome.
        let x = -2.0 + 0.2 * i as f64;
        let y = if ((i * 7 + 3) % 5) < 2 { 1.0 } else { 0.0 };
        s.push_str(&format!("{y},{x}\n"));
    }
    std::fs::write(&csv, s).unwrap();
    csv
}

// ---------------------------------------------------------------------------
// ttest
// ---------------------------------------------------------------------------

#[test]
fn ttest_one_sample() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["ttest", csv.to_str().unwrap(), "--mode", "one", "--column", "y", "--mu0", "2.0"]);
    assert_eq!(out["mode"], "one");
    assert_eq!(out["n"].as_u64().unwrap(), 12);
    assert!(out["t"].as_f64().unwrap().is_finite());
    assert!(out["p_value"].as_f64().unwrap() >= 0.0);
    assert!(out["p_value"].as_f64().unwrap() <= 1.0);
}

#[test]
fn ttest_two_sample_equal_var() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["ttest", csv.to_str().unwrap(), "--mode", "two", "--a", "x1", "--b", "x2", "--equal-var"]);
    assert_eq!(out["mode"], "two");
    assert!(out["t"].as_f64().unwrap().is_finite());
    assert!(out["df"].as_f64().unwrap() > 0.0);
}

#[test]
fn ttest_paired() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["ttest", csv.to_str().unwrap(), "--mode", "paired", "--a", "x1", "--b", "x2"]);
    assert_eq!(out["mode"], "paired");
    assert_eq!(out["n"].as_u64().unwrap(), 12);
}

#[test]
fn ttest_missing_mu0_fails() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let (code, stderr) = run_err(&["ttest", csv.to_str().unwrap(), "--mode", "one", "--column", "y"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("error:"), "stderr={stderr}");
}

// ---------------------------------------------------------------------------
// nonparametric
// ---------------------------------------------------------------------------

#[test]
fn nonparametric_mann_whitney() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["nonparametric", csv.to_str().unwrap(), "--mode", "mann-whitney", "--a", "x1", "--b", "x2"]);
    assert_eq!(out["mode"], "mann-whitney");
    assert!(out["u"].as_f64().is_some());
    assert!(out["p_value"].as_f64().unwrap() >= 0.0);
}

#[test]
fn nonparametric_wilcoxon() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["nonparametric", csv.to_str().unwrap(), "--mode", "wilcoxon", "--a", "x1", "--b", "x2"]);
    assert_eq!(out["mode"], "wilcoxon");
    assert!(out["w_plus"].as_f64().unwrap() > 0.0);
}

#[test]
fn nonparametric_kruskal() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["nonparametric", csv.to_str().unwrap(), "--mode", "kruskal", "--value", "y", "--group", "group"]);
    assert_eq!(out["mode"], "kruskal");
    assert_eq!(out["df"].as_u64().unwrap(), 1);
    assert_eq!(out["groups"].as_array().unwrap().len(), 2);
}

#[test]
fn nonparametric_spearman_and_kendall() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let sp = run_ok(&["nonparametric", csv.to_str().unwrap(), "--mode", "spearman", "--x", "x1", "--y", "x2"]);
    assert!(sp["rho"].as_f64().unwrap().abs() <= 1.0 + 1e-12);
    let kt = run_ok(&["nonparametric", csv.to_str().unwrap(), "--mode", "kendall", "--x", "x1", "--y", "x2"]);
    assert!(kt["tau"].as_f64().unwrap().abs() <= 1.0 + 1e-12);
}

// ---------------------------------------------------------------------------
// contingency
// ---------------------------------------------------------------------------

#[test]
fn contingency_table_output() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["contingency", csv.to_str().unwrap(), "--rows", "cat_a", "--cols", "cat_b"]);
    assert_eq!(out["row_labels"].as_array().unwrap().len(), 2);
    assert_eq!(out["col_labels"].as_array().unwrap().len(), 2);
    assert_eq!(out["grand_total"].as_f64().unwrap(), 12.0);
    assert!(out["chi_square"]["statistic"].as_f64().unwrap().is_finite());
    assert!(out["likelihood_ratio"]["p_value"].as_f64().unwrap() >= 0.0);
    // 2x2: Fisher and odds ratio are present.
    assert!(out["fisher_exact"]["p_value"].as_f64().unwrap() >= 0.0);
    assert!(out["odds_ratio"]["odds_ratio"].as_f64().unwrap().is_finite());
}

// ---------------------------------------------------------------------------
// glm
// ---------------------------------------------------------------------------

#[test]
fn glm_binomial() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_binary_csv(dir.path());
    let out = run_ok(&["glm", csv.to_str().unwrap(), "--y", "y", "--x", "x", "--family", "binomial"]);
    assert_eq!(out["family"], "binomial");
    assert!(out["n_used"].as_u64().unwrap() >= 2);
    assert!(out["coefficients"].as_array().unwrap().len() >= 2);
}

#[test]
fn glm_poisson() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("counts.csv");
    let mut s = String::from("y,x\n");
    for i in 0..15 {
        let x = 0.5 + 0.1 * i as f64;
        let y = (x * 3.0).round().max(0.0);
        s.push_str(&format!("{y},{x}\n"));
    }
    std::fs::write(&csv, s).unwrap();
    let out = run_ok(&["glm", csv.to_str().unwrap(), "--y", "y", "--x", "x", "--family", "poisson"]);
    assert_eq!(out["family"], "poisson");
    assert!(out["converged"].as_bool().unwrap());
}

// ---------------------------------------------------------------------------
// pca
// ---------------------------------------------------------------------------

#[test]
fn pca_standardized_and_centered() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["pca", csv.to_str().unwrap(), "--columns", "x1,x2"]);
    assert_eq!(out["mode"], "standardized");
    assert_eq!(out["eigenvalues"].as_array().unwrap().len(), 2);
    assert_eq!(out["loadings"].as_array().unwrap().len(), 2);
    let out2 = run_ok(&["pca", csv.to_str().unwrap(), "--columns", "x1,x2", "--mode", "centered"]);
    assert_eq!(out2["mode"], "centered");
}

// ---------------------------------------------------------------------------
// distribution
// ---------------------------------------------------------------------------

#[test]
fn distribution_fits_and_quantiles() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["distribution", csv.to_str().unwrap(), "--column", "x1"]);
    let fits = out["fits"].as_array().unwrap();
    assert!(!fits.is_empty());
    assert!(fits.iter().any(|f| f["kind"] == "normal"));
    assert_eq!(out["quantiles"]["p5"].as_f64().unwrap() <= out["quantiles"]["p95"].as_f64().unwrap(), true);
    assert!(out["anderson_darling"]["p_value"].as_f64().is_some());
}

// ---------------------------------------------------------------------------
// formula
// ---------------------------------------------------------------------------

#[test]
fn formula_evaluates_expression() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let out = run_ok(&["formula", csv.to_str().unwrap(), "--formula", "z = x1 + x2", "--formula", "w = x1 * 2"]);
    let formulas = out["formulas"].as_array().unwrap();
    assert_eq!(formulas.len(), 2);
    let z = formulas.iter().find(|f| f["name"] == "z").unwrap();
    let values = z["values"].as_array().unwrap();
    assert_eq!(values.len(), 12);
    assert!(values.iter().all(|v| v.as_f64().is_some()));

    // Parse the sample CSV and verify z = x1 + x2 numerically.
    let text = std::fs::read_to_string(&csv).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    for i in 0..12 {
        let cols: Vec<&str> = lines[i + 1].split(',').collect();
        let x1: f64 = cols[1].parse().unwrap();
        let x2: f64 = cols[2].parse().unwrap();
        let expected = x1 + x2;
        let actual = values[i].as_f64().unwrap();
        assert!((actual - expected).abs() < 1e-9, "row {i}: {actual} vs {expected}");
    }
}

// ---------------------------------------------------------------------------
// graph-svg
// ---------------------------------------------------------------------------

#[test]
fn graph_svg_scatter_line_histogram() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());

    let svg1 = dir.path().join("scatter.svg");
    let out = run_ok(&["graph-svg", csv.to_str().unwrap(), "--kind", "scatter", "--x", "x1", "--y", "y", "--out", svg1.to_str().unwrap()]);
    assert_eq!(out["points"].as_u64().unwrap(), 12);
    assert!(std::fs::read_to_string(&svg1).unwrap().contains("<svg"));

    let svg2 = dir.path().join("line.svg");
    run_ok(&["graph-svg", csv.to_str().unwrap(), "--kind", "line", "--x", "x1", "--y", "y", "--out", svg2.to_str().unwrap()]);
    assert!(std::fs::read_to_string(&svg2).unwrap().contains("<svg"));

    let svg3 = dir.path().join("hist.svg");
    let out = run_ok(&["graph-svg", csv.to_str().unwrap(), "--kind", "histogram", "--column", "x1", "--bins", "5", "--out", svg3.to_str().unwrap()]);
    assert_eq!(out["bin_count"].as_u64().unwrap(), 5);
    assert!(std::fs::read_to_string(&svg3).unwrap().contains("<svg"));
}

#[test]
fn graph_svg_scatter_selected_differs() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_sample(dir.path());
    let s1 = dir.path().join("a.svg");
    let s2 = dir.path().join("b.svg");
    run_ok(&["graph-svg", csv.to_str().unwrap(), "--kind", "scatter", "--x", "x1", "--y", "y", "--out", s1.to_str().unwrap()]);
    run_ok(&["graph-svg", csv.to_str().unwrap(), "--kind", "scatter", "--x", "x1", "--y", "y", "--out", s2.to_str().unwrap(), "--selected", "0,1,2"]);
    assert_ne!(std::fs::read_to_string(&s1).unwrap(), std::fs::read_to_string(&s2).unwrap());
}
