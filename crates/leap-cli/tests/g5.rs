//! Offline integration tests for the G5 leap-cli Engineering Beta subcommands.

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

fn write_csv(dir: &Path, name: &str, contents: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, contents).unwrap();
    p
}

// ---------------------------------------------------------------------------
// doe
// ---------------------------------------------------------------------------

#[test]
fn doe_generate_full_factorial() {
    let out = run_ok(&["doe", "generate", "--type", "full", "--k", "3", "--center-points", "2", "--seed", "7"]);
    assert_eq!(out["kind"], "full");
    assert_eq!(out["n_runs"], 10);
    assert_eq!(out["factors"].as_array().unwrap().len(), 3);
    assert_eq!(out["runs"].as_array().unwrap().len(), 10);
}

#[test]
fn doe_generate_fractional_factorial() {
    let out = run_ok(&["doe", "generate", "--type", "fractional", "--k", "4", "--p", "1"]);
    assert_eq!(out["kind"], "fractional");
    assert_eq!(out["n_runs"], 8);
    assert_eq!(out["defining_relation"]["resolution"], 4);
}

#[test]
fn doe_generate_plackett_burman() {
    let out = run_ok(&["doe", "generate", "--type", "pb", "--runs", "12", "--factors", "4"]);
    assert_eq!(out["n_runs"], 12);
    assert_eq!(out["factors"].as_array().unwrap().len(), 4);
}

#[test]
fn doe_generate_ccd_and_bb() {
    let out = run_ok(&["doe", "generate", "--type", "ccd", "--k", "3", "--center-points", "4", "--seed", "1"]);
    assert_eq!(out["n_runs"], 2usize.pow(3) + 6 + 4);
    assert!(out["alpha"].as_f64().unwrap() > 1.0);
    let out = run_ok(&["doe", "generate", "--type", "bb", "--k", "3", "--center-points", "2", "--seed", "2"]);
    // 4 * C(3,2) = 12 + 2 center points.
    assert_eq!(out["n_runs"], 14);
}

#[test]
fn doe_generate_optimal_d() {
    let out = run_ok(&["doe", "generate", "--type", "optimal", "--k", "2", "--runs", "10", "--model", "main", "--criterion", "d"]);
    assert_eq!(out["n_runs"], 10);
    assert!(out["objective"].as_f64().unwrap().is_finite());
    assert_eq!(out["column_names"].as_array().unwrap().len(), 3); // intercept + 2 mains
}

#[test]
fn doe_generate_optimal_i_with_diagnostics() {
    let out = run_ok(&[
        "doe", "generate", "--type", "optimal", "--k", "2", "--runs", "10",
        "--model", "main", "--criterion", "i", "--delta", "1.0", "--sigma", "0.5",
    ]);
    let diag = &out["diagnostics"];
    assert!(diag["avg_prediction_variance"].as_f64().unwrap() > 0.0);
    assert!(diag["power"].as_f64().unwrap() >= 0.0);
}

#[test]
fn doe_generate_missing_k_fails() {
    let (code, stderr) = run_err(&["doe", "generate", "--type", "full"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--k") || stderr.contains("required"));
}

#[test]
fn doe_generate_svg_export() {
    let dir = tempfile::tempdir().unwrap();
    let svg = dir.path().join("design.svg");
    let out = run_ok(&[
        "doe", "generate", "--type", "full", "--k", "2", "--center-points", "2",
        "--seed", "1", "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["n_runs"], 6);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<svg"));
}

#[test]
fn doe_fit_rsm_quadratic() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "rsm.csv", "x1,x2,y\n\
        -1,-1,5.0\n-1,1,2.5\n1,-1,3.0\n1,1,6.5\n0,0,4.5\n0,0,4.2\n0,0,4.7\n\
        -1,0,3.5\n1,0,4.8\n0,-1,3.9\n0,1,4.4\n");
    let out = run_ok(&["doe", "fit", csv.to_str().unwrap(), "--y", "y", "--x", "x1,x2"]);
    assert_eq!(out["n_used"], 11);
    assert!(out["anova"]["r_squared"].as_f64().unwrap() > 0.9);
    assert!(matches!(
        out["canonical"]["classification"].as_str().unwrap(),
        "maximum" | "minimum" | "saddle_point" | "ridge"
    ));
}

// ---------------------------------------------------------------------------
// spc
// ---------------------------------------------------------------------------

fn subgroup_csv_text() -> String {
    let mut s = String::from("x\n");
    for i in 0..18 {
        let v = 1.0 + 0.2 * (i % 3) as f64 + 0.05 * (i % 2) as f64;
        s.push_str(&format!("{v}\n"));
    }
    s
}

#[test]
fn spc_xbar_r() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", &subgroup_csv_text());
    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "xbar-r", "--column", "x", "--subgroup-size", "3"]);
    assert_eq!(out["mode"], "xbar-r");
    assert!(out["xbar_ucl"].as_f64().unwrap() > out["xbar_center"].as_f64().unwrap());
    assert!(out["r_ucl"].as_f64().unwrap() > out["r_lcl"].as_f64().unwrap());
}

#[test]
fn spc_xbar_s() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", &subgroup_csv_text());
    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "xbar-s", "--column", "x", "--subgroup-size", "3"]);
    assert!(out["s_ucl"].as_f64().unwrap() > out["s_lcl"].as_f64().unwrap());
}

#[test]
fn spc_i_mr() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", &subgroup_csv_text());
    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "i-mr", "--column", "x"]);
    assert!(out["i_ucl"].as_f64().unwrap() > out["i_lcl"].as_f64().unwrap());
    assert_eq!(out["moving_ranges"].as_array().unwrap().len(), 17);
}

#[test]
fn spc_p_np_c_u() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", "counts,ns,exposures\n5,100,50\n7,100,60\n6,90,80\n4,110,70\n8,95,55\n");
    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "p", "--counts", "counts", "--ns", "ns"]);
    assert_eq!(out["proportions"].as_array().unwrap().len(), 5);
    assert!(out["pbar"].as_f64().unwrap() > 0.0);

    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "np", "--counts", "counts", "--ns", "ns"]);
    assert!(out["values"].as_array().unwrap().len() == 5);

    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "c", "--counts", "counts"]);
    assert_eq!(out["counts"].as_array().unwrap().len(), 5);

    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "u", "--counts", "counts", "--exposures", "exposures"]);
    assert_eq!(out["rates"].as_array().unwrap().len(), 5);
}

#[test]
fn spc_nelson_rules_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", &subgroup_csv_text());
    let out = run_ok(&["spc", csv.to_str().unwrap(), "--mode", "xbar-r", "--column", "x", "--subgroup-size", "3", "--nelson"]);
    let rules = out["nelson_rules"].as_object().unwrap();
    assert!(rules.contains_key("violations"));
}

#[test]
fn spc_svg_export() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "data.csv", &subgroup_csv_text());
    let svg = dir.path().join("spc.svg");
    run_ok(&[
        "spc", csv.to_str().unwrap(), "--mode", "i-mr", "--column", "x", "--svg", svg.to_str().unwrap(),
    ]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<svg"));
}

// ---------------------------------------------------------------------------
// capability
// ---------------------------------------------------------------------------

fn capability_csv_text() -> String {
    let mut s = String::from("val\n");
    for i in 0..20 {
        let v = 10.0 + 0.15 * ((i * 37 % 7) as f64 - 3.0);
        s.push_str(&format!("{v}\n"));
    }
    s
}

#[test]
fn capability_overall() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "cap.csv", &capability_csv_text());
    let out = run_ok(&[
        "capability", csv.to_str().unwrap(), "--column", "val",
        "--lsl", "9.4", "--usl", "10.8", "--ppm",
    ]);
    assert_eq!(out["mode"], "overall");
    assert!(out["pp"].as_f64().unwrap() > 0.0);
    assert!(out["ppk"].as_f64().unwrap() > 0.0);
    assert!(out["ppm_estimate"]["observed_total"].as_f64().is_some());
}

#[test]
fn capability_within() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "cap.csv", &capability_csv_text());
    let out = run_ok(&[
        "capability", csv.to_str().unwrap(), "--column", "val", "--mode", "within",
        "--subgroup-size", "4", "--lsl", "9.4", "--usl", "10.8", "--method", "range",
    ]);
    assert_eq!(out["mode"], "within");
    assert!(out["cp"].as_f64().unwrap() > 0.0);
    assert!(out["cpk"].as_f64().unwrap() > 0.0);
}

#[test]
fn capability_non_normal_empirical() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "cap.csv", &capability_csv_text());
    let out = run_ok(&[
        "capability", csv.to_str().unwrap(), "--column", "val", "--mode", "non-normal",
        "--model", "empirical", "--lsl", "9.4", "--usl", "10.8",
    ]);
    assert_eq!(out["model"], "empirical");
    assert!(out["q50"].as_f64().unwrap().is_finite());
}

#[test]
fn capability_requires_a_spec_limit() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "cap.csv", &capability_csv_text());
    let (code, stderr) = run_err(&[
        "capability", csv.to_str().unwrap(), "--column", "val",
    ]);
    assert_ne!(code, 0);
    assert!(stderr.contains("spec") || stderr.contains("limit"));
}

// ---------------------------------------------------------------------------
// gage-rr
// ---------------------------------------------------------------------------

fn crossed_gage_csv_text() -> String {
    let mut s = String::from("part,operator,value\n");
    for part in ["P1", "P2", "P3"] {
        for op in ["A", "B"] {
            for rep in 0..3 {
                let seed = (part.as_bytes()[1] as u8 as i32) * 10 + (op.as_bytes()[0] as u8 as i32 - 'A' as i32) * 3 + rep;
                let v = 10.0 + 0.1 * (seed % 5) as f64;
                s.push_str(&format!("{part},{op},{v}\n"));
            }
        }
    }
    s
}

#[test]
fn gage_rr_crossed() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "gage.csv", &crossed_gage_csv_text());
    let out = run_ok(&[
        "gage-rr", csv.to_str().unwrap(), "--mode", "crossed",
        "--part", "part", "--operator", "operator", "--value", "value",
    ]);
    assert_eq!(out["crossed"], true);
    assert!(out["sigma_grr"].as_f64().unwrap() >= 0.0);
    assert!(out["rows"].as_array().unwrap().len() >= 4);
}

#[test]
fn gage_rr_nested() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "gage.csv", "part,operator,value\n\
        P1,A,10.1\nP1,A,10.3\nP1,A,10.2\nP2,A,12.2\nP2,A,12.0\nP2,A,12.1\n\
        P3,B,14.2\nP3,B,14.3\nP3,B,14.1\nP4,B,12.9\nP4,B,13.1\nP4,B,13.0\n");
    let out = run_ok(&[
        "gage-rr", csv.to_str().unwrap(), "--mode", "nested",
        "--part", "part", "--operator", "operator", "--value", "value",
    ]);
    assert_eq!(out["crossed"], false);
    assert!(out["sigma_grr"].as_f64().unwrap() >= 0.0);
}

// ---------------------------------------------------------------------------
// survival
// ---------------------------------------------------------------------------

fn survival_csv_text() -> String {
    let mut s = String::from("time,event,group\n");
    let groups = ["A", "B"];
    for (i, g) in groups.iter().cycle().enumerate().take(20) {
        let event = i % 3 != 2;
        let t = 1.0 + 0.6 * i as f64;
        s.push_str(&format!("{t},{},{g}\n", if event { 1 } else { 0 }));
    }
    s
}

#[test]
fn survival_kaplan_meier() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "surv.csv", &survival_csv_text());
    let out = run_ok(&["survival", csv.to_str().unwrap(), "--time", "time", "--event", "event"]);
    assert_eq!(out["test"], "kaplan-meier");
    let survival = out["survival"].as_array().unwrap();
    assert!(survival.iter().all(|v| v.as_f64().unwrap() <= 1.0 && v.as_f64().unwrap() >= 0.0));
    assert!(out["median"].is_object());
}

#[test]
fn survival_log_rank() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "surv.csv", &survival_csv_text());
    let out = run_ok(&[
        "survival", csv.to_str().unwrap(), "--time", "time", "--event", "event",
        "--test", "log-rank", "--group", "group",
    ]);
    assert_eq!(out["test"], "log-rank");
    assert_eq!(out["groups"].as_array().unwrap().len(), 2);
    assert!(out["chi2"].as_f64().unwrap() >= 0.0);
}

#[test]
fn survival_nelson_aalen_and_svg() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "surv.csv", &survival_csv_text());
    let svg = dir.path().join("surv.svg");
    let out = run_ok(&[
        "survival", csv.to_str().unwrap(), "--time", "time", "--event", "event",
        "--test", "nelson-aalen", "--svg", svg.to_str().unwrap(),
    ]);
    assert_eq!(out["test"], "nelson-aalen");
    assert!(out["hazard"].as_array().unwrap().len() > 0);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<svg"));
}

// ---------------------------------------------------------------------------
// lifetest
// ---------------------------------------------------------------------------

#[test]
fn lifetest_all_distributions_and_ranks() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "life.csv", "time,event\n\
        1.0,1\n2.0,1\n3.5,0\n4.0,1\n5.2,1\n6.0,0\n7.5,1\n8.1,1\n");
    let out = run_ok(&[
        "lifetest", csv.to_str().unwrap(), "--time", "time", "--event", "event",
        "--dist", "all", "--ranks", "10,50",
    ]);
    assert_eq!(out["fits"].as_array().unwrap().len(), 3);
    let kinds: Vec<&str> = out["fits"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, vec!["weibull", "lognormal", "exponential"]);
    for f in out["fits"].as_array().unwrap() {
        let ranks: Vec<u64> = f["life_quantiles"].as_array().unwrap().iter().map(|q| q["rank"].as_u64().unwrap()).collect();
        assert!(ranks.contains(&10) && ranks.contains(&50));
    }
}

#[test]
fn lifetest_weibull_single_dist() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "life.csv", "time,event\n1.0,1\n2.0,1\n3.5,0\n4.0,1\n5.2,1\n6.0,0\n7.5,1\n8.1,1\n");
    let out = run_ok(&[
        "lifetest", csv.to_str().unwrap(), "--time", "time", "--event", "event",
        "--dist", "weibull", "--ranks", "50",
    ]);
    assert_eq!(out["fits"].as_array().unwrap().len(), 1);
    assert_eq!(out["fits"][0]["kind"], "weibull");
}

// ---------------------------------------------------------------------------
// cox
// ---------------------------------------------------------------------------

#[test]
fn cox_ph_breslow_efron() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "cox.csv", "time,event,x1,x2\n\
        1.0,1,0.2,0.5\n2.0,1,0.5,0.1\n3.0,0,0.9,0.8\n4.0,1,1.2,0.3\n5.0,1,0.1,0.7\n\
        6.0,0,0.7,1.1\n7.0,1,1.5,0.4\n8.0,1,0.6,0.2\n9.0,0,1.3,0.9\n10.0,1,0.4,0.6\n");
    for ties in ["breslow", "efron"] {
        let out = run_ok(&[
            "cox", csv.to_str().unwrap(), "--time", "time", "--event", "event",
            "--x", "x1,x2", "--ties", ties,
        ]);
        assert_eq!(out["coefficients"].as_array().unwrap().len(), 2);
        assert!(out["concordance"].as_f64().unwrap() > 0.0);
        assert!(out["likelihood_ratio"].as_f64().unwrap() >= 0.0);
    }
}

// ---------------------------------------------------------------------------
// alt
// ---------------------------------------------------------------------------

#[test]
fn alt_arrhenius() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "alt.csv", "lifetime,event,temp\n\
        1.0,1,500\n2.0,1,500\n1.5,0,600\n2.5,1,600\n3.0,1,700\n4.0,1,700\n");
    let out = run_ok(&[
        "alt", csv.to_str().unwrap(), "--lifetime", "lifetime", "--event", "event",
        "--model", "Arrhenius", "--distribution", "weibull", "--temperature-k", "temp",
        "--test-condition", "600", "--use-condition", "500",
    ]);
    assert_eq!(out["model"], "Arrhenius");
    assert!(out["predicted_scale_at_use"].as_f64().unwrap() > 0.0);
    assert!(out["acceleration_factor"].as_f64().unwrap() > 0.0);
}

#[test]
fn alt_inverse_power_law() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "alt.csv", "lifetime,event,stress\n\
        1.0,1,10\n2.0,1,10\n1.5,0,20\n2.5,1,20\n3.0,1,30\n4.0,1,30\n");
    let out = run_ok(&[
        "alt", csv.to_str().unwrap(), "--lifetime", "lifetime", "--event", "event",
        "--model", "InversePowerLaw", "--distribution", "weibull", "--stress", "stress",
        "--test-condition", "20", "--use-condition", "10",
    ]);
    assert_eq!(out["model"], "InversePowerLaw");
    assert!(out["b10_at_use"].as_f64().unwrap() > 0.0);
    assert!(out["b50_at_use"].as_f64().unwrap() > 0.0);
}

#[test]
fn alt_requires_regression_column() {
    let dir = tempfile::tempdir().unwrap();
    let csv = write_csv(dir.path(), "alt.csv", "lifetime,event\n1.0,1\n2.0,1\n");
    let (code, stderr) = run_err(&[
        "alt", csv.to_str().unwrap(), "--lifetime", "lifetime", "--event", "event",
        "--model", "Arrhenius", "--test-condition", "600", "--use-condition", "500",
    ]);
    assert_ne!(code, 0);
    assert!(stderr.contains("temperature") || stderr.contains("Arrhenius"));
}
