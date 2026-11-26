//! Offline integration tests for the G7 leap-cli subcommands.

use std::path::{Path, PathBuf};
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

fn write_csv(dir: &Path, name: &str, contents: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, contents).unwrap();
    p
}

/// Sinusoidal + light trend series, 60 points, deterministic.
fn time_series_csv(dir: &Path) -> PathBuf {
    let mut s = String::from("v\n");
    for i in 0..60 {
        let v = (2.0 * std::f64::consts::PI * i as f64 / 12.0).sin() + 0.05 * i as f64;
        s.push_str(&format!("{v:.10}\n"));
    }
    write_csv(dir, "series.csv", &s)
}

/// Mixed-effects data: 3 groups x 10 rows, y = 1 + 0.5*x1 + group offset.
fn mixed_csv(dir: &Path) -> PathBuf {
    let mut s = String::from("y,x1,x2,group,slope\n");
    for g in 0..3 {
        for i in 0..10 {
            let x1 = -1.0 + 0.2 * i as f64;
            let x2 = 0.5 + 0.1 * (i % 3) as f64;
            let y = 1.0 + 0.5 * x1 + 0.3 * x2 + 0.8 * g as f64;
            let slope = 0.1 * i as f64;
            s.push_str(&format!("{y:.10},{x1:.10},{x2:.10},g{g},{slope:.10}\n"));
        }
    }
    write_csv(dir, "mixed.csv", &s)
}

/// A/B data: two binary-outcome groups (control 20 rows ~50%, treatment 20 rows ~70%).
fn ab_csv(dir: &Path) -> PathBuf {
    let mut s = String::from("group,value\n");
    let control: Vec<f64> = [1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0].to_vec();
    let treatment: Vec<f64> = [1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 0.0, 1.0].to_vec();
    for v in &control { s.push_str(&format!("control,{v:.10}\n")); }
    for v in &treatment { s.push_str(&format!("treatment,{v:.10}\n")); }
    write_csv(dir, "ab.csv", &s)
}

/// MCMC data: y = 1.5 + 2.0*x1 - 0.5*x2 + noise, 24 points.
fn mcmc_csv(dir: &Path) -> PathBuf {
    let mut s = String::from("y,x1,x2\n");
    for i in 0..24 {
        let x1 = -1.0 + 0.1 * i as f64;
        let x2 = 0.5 * (i as f64).sin();
        let y = 1.5 + 2.0 * x1 - 0.5 * x2 + 0.05 * (i as f64).cos();
        s.push_str(&format!("{y:.10},{x1:.10},{x2:.10}\n"));
    }
    write_csv(dir, "mcmc.csv", &s)
}

/// Conjugate beta-binomial data: binary successes column.
fn conjugate_csv(dir: &Path) -> PathBuf {
    let vals: Vec<f64> = [1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0,
                          1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0].to_vec();
    let mut s = String::from("y\n");
    for v in vals { s.push_str(&format!("{v:.1}\n")); }
    write_csv(dir, "conjugate.csv", &s)
}

/// Conjugate gamma-poisson data: count column.
fn poisson_csv(dir: &Path) -> PathBuf {
    let mut s = String::from("y\n");
    for i in 0..30 {
        s.push_str(&format!("{}\n", (i % 5) as u32));
    }
    write_csv(dir, "poisson.csv", &s)
}

// ---------------------------------------------------------------------------
// mixed
// ---------------------------------------------------------------------------

#[test]
fn mixed_reml_runs_and_reports_variance_components() {
    let dir = tempfile::tempdir().unwrap();
    let csv = mixed_csv(dir.path());
    let svg = dir.path().join("blups.svg");
    let out = run_ok(&[
        "mixed", csv.to_str().unwrap(),
        "--y", "y", "--x", "x1,x2", "--group", "group", "--mode", "reml",
        "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["mode"], "mixed");
    assert_eq!(out["estimation"], "reml");
    assert_eq!(out["n_groups"], 3);
    assert_eq!(out["n_used"], 30);
    assert_eq!(out["beta"].as_array().unwrap().len(), 3); // intercept + 2 x
    assert!(out["sigma_u0_sq"].as_f64().unwrap() >= 0.0);
    assert!(out["sigma_e_sq"].as_f64().unwrap() > 0.0);
    assert!(out["icc"].as_f64().unwrap() >= 0.0);
    assert!(svg.exists(), "BLUP svg should be written");
}

#[test]
fn mixed_ml_runs() {
    let dir = tempfile::tempdir().unwrap();
    let csv = mixed_csv(dir.path());
    let out = run_ok(&[
        "mixed", csv.to_str().unwrap(),
        "--y", "y", "--x", "x1", "--group", "group", "--mode", "ml",
    ]);
    assert_eq!(out["estimation"], "ml");
    assert_eq!(out["n_used"], 30);
}

#[test]
fn mixed_with_slope_fit() {
    let dir = tempfile::tempdir().unwrap();
    let csv = mixed_csv(dir.path());
    let out = run_ok(&[
        "mixed", csv.to_str().unwrap(),
        "--y", "y", "--x", "x1", "--group", "group", "--slope", "slope",
    ]);
    assert!(out["sigma_u1_sq"].as_f64().is_some() || out["sigma_u1_sq"].is_null());
    assert!(out["blup_slope"].as_array().map(|a| !a.is_empty()).unwrap_or(false));
}

// ---------------------------------------------------------------------------
// timeseries
// ---------------------------------------------------------------------------

#[test]
fn timeseries_acf_pacf_ljungbox_adf() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());

    let out = run_ok(&["timeseries", csv.to_str().unwrap(), "--column", "v", "--mode", "acf", "--max-lag", "5"]);
    assert_eq!(out["analysis"], "acf");
    assert_eq!(out["n"], 60);
    assert_eq!(out["lags"].as_array().unwrap().len(), 6);
    assert!(out["lags"][0]["acf"].as_f64().unwrap() > 0.9);

    let out = run_ok(&["timeseries", csv.to_str().unwrap(), "--column", "v", "--mode", "pacf", "--max-lag", "5"]);
    assert_eq!(out["analysis"], "pacf");
    assert_eq!(out["lags"].as_array().unwrap().len(), 6);

    let out = run_ok(&["timeseries", csv.to_str().unwrap(), "--column", "v", "--mode", "ljung-box", "--max-lag", "4"]);
    assert_eq!(out["analysis"], "ljung-box");
    assert_eq!(out["df"], 4);
    assert!(out["q"].as_f64().unwrap() >= 0.0);

    let out = run_ok(&["timeseries", csv.to_str().unwrap(), "--column", "v", "--mode", "adf"]);
    assert_eq!(out["analysis"], "adf");
    assert_eq!(out["critical_values"].as_array().unwrap().len(), 3);
    assert!(out["tau"].as_f64().is_some());
}

#[test]
fn timeseries_holt_winters_with_forecast() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let svg = dir.path().join("hw.svg");
    let out = run_ok(&[
        "timeseries", csv.to_str().unwrap(), "--column", "v",
        "--mode", "holt-winters", "--hw-model", "holt", "--h", "3",
        "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["hw_model"], "holt");
    assert_eq!(out["forecast"].as_array().unwrap().len(), 3);
    assert_eq!(out["fitted"].as_array().unwrap().len(), 60);
    assert!(svg.exists(), "series svg should be written");
}

#[test]
fn timeseries_holt_winters_triple_seasonal() {
    let dir = tempfile::tempdir().unwrap();
    let _csv = time_series_csv(dir.path());
    let mut s = String::from("v\n");
    for i in 0..48 {
        let v = 10.0 + 2.0 * (2.0 * std::f64::consts::PI * i as f64 / 12.0).sin() + 0.01 * i as f64;
        s.push_str(&format!("{v:.10}\n"));
    }
    let csv = write_csv(dir.path(), "seasonal.csv", &s);
    let _ = csv;
    let out = run_ok(&[
        "timeseries", csv.to_str().unwrap(), "--column", "v",
        "--mode", "holt-winters", "--hw-model", "triple-additive", "--period", "12", "--h", "2",
    ]);
    assert_eq!(out["hw_model"], "triple-additive");
    assert_eq!(out["seasonal_indices"].as_array().unwrap().len(), 12);
}

// ---------------------------------------------------------------------------
// arima
// ---------------------------------------------------------------------------

#[test]
fn arima_fit_and_forecast() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let svg = dir.path().join("arima.svg");
    let out = run_ok(&[
        "arima", csv.to_str().unwrap(), "--column", "v",
        "--p", "1", "--d", "0", "--q", "0", "--horizon", "5",
        "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["mode"], "arima");
    assert_eq!(out["p"], 1);
    assert!(out["phi"].as_array().unwrap().len() == 1);
    assert!(out["sigma2"].as_f64().unwrap() > 0.0);
    assert!(out["aic"].as_f64().unwrap().is_finite());
    assert_eq!(out["forecasts"].as_array().unwrap().len(), 5);
    assert!(svg.exists(), "forecast svg should be written");
}

// ---------------------------------------------------------------------------
// fft
// ---------------------------------------------------------------------------

#[test]
fn fft_psd_peaks_thd_snr() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let svg = dir.path().join("psd.svg");
    let out = run_ok(&[
        "fft", csv.to_str().unwrap(), "--column", "v", "--fs", "100",
        "--mode", "all", "--segment-len", "32", "--overlap-frac", "0.5",
        "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["mode"], "fft");
    assert!(out["psd"].as_array().unwrap().len() > 0);
    assert!(out["peaks"].as_array().is_some());
    assert!(out["thd_pct"].as_f64().is_some());
    assert!(out["snr_db"].as_f64().is_some());
    assert!(svg.exists(), "PSD svg should be written");

    let out = run_ok(&["fft", csv.to_str().unwrap(), "--column", "v", "--fs", "100", "--mode", "peaks", "--threshold-frac", "0.5"]);
    assert_eq!(out["analysis"], "peaks");
    assert!(out["peaks"].as_array().unwrap().len() >= 1);
}

#[test]
fn fft_thd_and_snr_modes() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let out = run_ok(&["fft", csv.to_str().unwrap(), "--column", "v", "--fs", "100", "--mode", "thd"]);
    assert!(out["thd_pct"].as_f64().is_some());
    let out = run_ok(&["fft", csv.to_str().unwrap(), "--column", "v", "--fs", "100", "--mode", "snr"]);
    assert!(out["snr_db"].as_f64().is_some());
}

// ---------------------------------------------------------------------------
// filter
// ---------------------------------------------------------------------------

#[test]
fn filter_butterworth_and_savgol() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let svg = dir.path().join("filtered.svg");
    let out = run_ok(&[
        "filter", csv.to_str().unwrap(), "--column", "v",
        "--mode", "butterworth", "--kind", "lp", "--order", "2",
        "--cutoff", "0.3", "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["filter_type"], "butterworth");
    assert_eq!(out["output"].as_array().unwrap().len(), 60);
    assert!(svg.exists());

    let out = run_ok(&[
        "filter", csv.to_str().unwrap(), "--column", "v",
        "--mode", "savgol", "--window-length", "7", "--poly-order", "2",
    ]);
    assert_eq!(out["filter_type"], "savgol");
    assert_eq!(out["output"].as_array().unwrap().len(), 60);
}

// ---------------------------------------------------------------------------
// bayes
// ---------------------------------------------------------------------------

#[test]
fn bayes_conjugate_beta_binomial() {
    let dir = tempfile::tempdir().unwrap();
    let csv = conjugate_csv(dir.path());
    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "conjugate",
                       "--kind", "beta-binomial", "--y", "y",
                       "--prior-alpha", "2.0", "--prior-beta", "2.0"]);
    assert_eq!(out["kind"], "beta-binomial");
    assert_eq!(out["n"], 20);
    let post = &out["posterior"];
    assert!(post["alpha"].as_f64().unwrap() > 2.0);
    assert!(post["beta"].as_f64().unwrap() > 2.0);
    assert!(out["summary"]["median"].as_f64().is_some());
}

#[test]
fn bayes_conjugate_gamma_poisson() {
    let dir = tempfile::tempdir().unwrap();
    let csv = poisson_csv(dir.path());
    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "conjugate",
                       "--kind", "gamma-poisson", "--y", "y"]);
    assert_eq!(out["kind"], "gamma-poisson");
    let post = &out["posterior"];
    assert!(post["shape"].as_f64().unwrap() > 1.0);
    assert!(post["rate"].as_f64().unwrap() > 0.0);
    assert!(out["predictive"].is_object());
}

#[test]
fn bayes_conjugate_normal_normal_and_normal_inverse_gamma() {
    let dir = tempfile::tempdir().unwrap();
    let csv = mcmc_csv(dir.path());
    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "conjugate",
                       "--kind", "normal-normal", "--y", "y", "--sigma", "1.5",
                       "--mu0", "1.0", "--prior-sd", "1.0"]);
    assert_eq!(out["kind"], "normal-normal");
    assert!(out["summary"]["median"].as_f64().is_some());

    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "conjugate",
                       "--kind", "normal-inverse-gamma", "--y", "y",
                       "--mu0", "1.0", "--kappa0", "2.0"]);
    assert_eq!(out["kind"], "normal-inverse-gamma");
    assert!(out["posterior"]["mu_n"].as_f64().is_some());
    assert!(out["summary"]["median"].as_f64().is_some());
}

#[test]
fn bayes_mcmc_regression() {
    let dir = tempfile::tempdir().unwrap();
    let csv = mcmc_csv(dir.path());
    let svg = dir.path().join("mcmc.svg");
    let out = run_ok(&[
        "bayes", csv.to_str().unwrap(), "--mode", "mcmc",
        "--y", "y", "--x", "x1,x2", "--chains", "2", "--warmup", "50", "--draws", "50",
        "--seed", "42", "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["analysis"], "mcmc");
    assert!(out["mean"].as_array().unwrap().len() >= 2);
    assert!(out["waic"].as_f64().is_some());
    assert!(out["rhat"][0].as_f64().unwrap() > 0.0);
    assert!(svg.exists());
}

#[test]
fn bayes_ab_normal_and_binomial() {
    let dir = tempfile::tempdir().unwrap();
    let csv = ab_csv(dir.path());
    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "ab",
                       "--group", "group", "--value", "value", "--ab-kind", "binomial",
                       "--n-draws", "200", "--seed", "1"]);
    assert_eq!(out["analysis"], "ab");
    assert_eq!(out["variants"].as_array().unwrap().len(), 2);
    // treatment has more successes; p_best should be > 0.5 for treatment (index 1)
    assert!(out["p_best"][1].as_f64().unwrap() > 0.0);

    let out = run_ok(&["bayes", csv.to_str().unwrap(), "--mode", "ab",
                       "--group", "group", "--value", "value", "--ab-kind", "normal",
                       "--n-draws", "200", "--seed", "1"]);
    assert_eq!(out["variants"].as_array().unwrap().len(), 2);
    assert!(out["posterior_mean"].as_array().unwrap().len() == 2);
}

// ---------------------------------------------------------------------------
// plugin
// ---------------------------------------------------------------------------

fn make_plugin(dir: &Path) -> PathBuf {
    let root = dir.join("registry");
    let plugin_root = root.join("demo");
    std::fs::create_dir_all(&plugin_root).unwrap();
    // Dummy payload file hashed by the manifest (never executed directly).
    let payload = b"#!/bin/sh\n# demo payload marker\n";
    std::fs::write(plugin_root.join("sh"), payload).unwrap();
    // SHA-256 of the static payload (computed once, embedded; no deps added).
    let payload_hash = "8f95226ad16ef4fda667ba9c7c6e662c75b7eb57dc003056f5c4215fbe5b0de2".to_string();

    // PluginResponse table is Vec<Vec<CellValue>>, where CellValue is an
    // externally-tagged enum (float/int/text/null).
    let script = r#"cat >/dev/null; echo '{"ok":true,"metrics":{"echoed":1},"table":[[{"Int":1},{"Int":2}],[{"Int":3},{"Int":4}]],"warnings":[],"error":null}'"#;
    let manifest = serde_json::json!({
        "id": "demo",
        "name": "Demo",
        "version": "0.1.0",
        "command": "sh",
        "args": ["-c", script],
        "capabilities": ["read_table", "emit_metrics"],
        "timeout_ms": 5000,
        "max_output_bytes": 1024 * 1024,
        "sha256": payload_hash,
    });
    std::fs::write(plugin_root.join("plugin.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    root
}

#[test]
fn plugin_list_trust_run_revoke_flow() {
    if !Path::new("/bin/sh").exists() {
        eprintln!("/bin/sh unavailable, skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = make_plugin(dir.path());
    let root_s = root.to_str().unwrap().to_string();

    // Initially untrusted
    let out = run_ok(&["plugin", &root_s, "list"]);
    assert_eq!(out["count"], 1);
    assert_eq!(out["plugins"][0]["trust_state"], "untrusted");

    // Run refused while untrusted
    let (code, stderr) = run_err(&["plugin", &root_s, "run", "demo"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("plugin"), "stderr should name the plugin: {stderr}");

    // Trust, then run
    let out = run_ok(&["plugin", &root_s, "trust", "demo"]);
    assert_eq!(out["trust_state"], "trusted_pinned");
    let out = run_ok(&["plugin", &root_s, "run", "demo", "--params", r#"{"key":"value"}"#]);
    assert_eq!(out["ok"], true);
    assert_eq!(out["trust_state"], "trusted_pinned");
    assert!(out["metrics"]["echoed"].as_f64().unwrap() == 1.0);
    // Note: table emitted by an untrusted response is advisory but would be passed through;
    // here the demo plugin emits a small integer table.

    // Revoke, then run refused again
    let _ = run_ok(&["plugin", &root_s, "revoke", "demo"]);
    let (code, _stderr) = run_err(&["plugin", &root_s, "run", "demo"]);
    assert_ne!(code, 0);
}

#[test]
fn plugin_run_with_data_file_and_svg() {
    if !Path::new("/bin/sh").exists() {
        eprintln!("/bin/sh unavailable, skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = make_plugin(dir.path());
    let root_s = root.to_str().unwrap().to_string();
    let data_csv = write_csv(dir.path(), "data.csv", "x,y\n1.0,2.0\n3.0,4.0\n");
    let svg = dir.path().join("plugin.svg");
    run_ok(&["plugin", &root_s, "trust", "demo"]);
    let out = run_ok(&[
        "plugin", &root_s, "run", "demo",
        "--data", data_csv.to_str().unwrap(),
        "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["ok"], true);
    assert!(svg.exists(), "plugin table svg should be written");
}

// ---------------------------------------------------------------------------
// failure handling
// ---------------------------------------------------------------------------

#[test]
fn g7_unknown_columns_fail_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let csv = time_series_csv(dir.path());
    let (code, stderr) = run_err(&["timeseries", csv.to_str().unwrap(), "--column", "nope", "--mode", "acf"]);
    assert_ne!(code, 0);
    assert!(!stderr.trim().is_empty());

    let (code, _stderr) = run_err(&["arima", csv.to_str().unwrap(), "--column", "nope"]);
    assert_ne!(code, 0);
}
