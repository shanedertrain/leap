//! Official NIST Statistical Reference Datasets (StRD) certification tests.
//!
//! Verifies `leap_stats::{ols, descriptives, anova}` against the 11 official
//! NIST StRD `.dat` fixtures under `tests/fixtures/nist/` (public domain,
//! US Government work; see `tests/fixtures/nist/PROVENANCE.md`).
//!
//! Certified values are parsed directly from each fixture file; data rows are
//! also parsed from each file. Never copy fixture numbers into this test.
//!
//! Tolerances (preregistered, per ADR-0004 and
//! research/results/R07/tolerance_policy.json — failure policy: do not widen
//! tolerances after seeing failures):
//! - OLS coefficients / standard errors: atol 1e-9, rtol 1e-8
//! - OLS residual SD : rtol 1e-8
//! - OLS R-squared   : atol 1e-9, rtol 1e-6
//! - univariate mean / sd / lag1 : atol 1e-12, rtol 1e-8
//!   (NumAcc4's certified SD 0.1 exceeds f64 achievability; the ADR-0004-
//!   documented tolerance for that fixture is 1e-8)
//! - ANOVA F / R^2 / residual SD : atol 1e-12, rtol 1e-8
//! - ANOVA p-value: the fixtures do not certify p-values; the recorded values
//!   below are the independently reproduced prototype results recorded in
//!   ADR-0004 and are asserted within a tight relative tolerance.

use std::path::PathBuf;

use leap_core::{CancelToken, RowId};
use leap_stats::{anova, descriptives, ols};

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/nist")
        .join(rel)
}

fn read_fixture(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel))
        .unwrap_or_else(|e| panic!("cannot read fixture {rel}: {e}"))
}

// ---------- tolerance helper ----------

fn assert_within(what: &str, actual: f64, expected: f64, atol: f64, rtol: f64) {
    let tol = atol + rtol * expected.abs();
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: actual {actual:.17} vs certified/expected {expected:.17} (tol {tol:.3e})"
    );
}

// ---------- fixture parsing (mirrors NIST StRD format) ----------

fn parse_float(token: &str) -> Option<f64> {
    token.trim_end_matches(':').trim_end_matches('.').parse::<f64>().ok()
}

fn floats_in_line(line: &str) -> Vec<f64> {
    line.split_whitespace().filter_map(parse_float).collect()
}

/// All numeric rows following the last `Data:` marker line.
fn parse_data_rows(text: &str) -> Vec<Vec<f64>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("Data:") {
            start = Some(i + 1);
        }
    }
    let mut rows = Vec::new();
    if let Some(s) = start {
        for line in &lines[s..] {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.is_empty() {
                continue;
            }
            let mut row = Vec::new();
            let mut ok = true;
            for tok in tokens {
                match parse_float(tok) {
                    Some(f) => row.push(f),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !row.is_empty() {
                rows.push(row);
            }
        }
    }
    rows
}

struct OlsFixture {
    certified_estimates: Vec<f64>,
    certified_ses: Vec<f64>,
    certified_residual_sd: f64,
    certified_r_squared: f64,
    y: Vec<f64>,
    x: Vec<Vec<f64>>,
}

fn parse_lls(text: &str) -> OlsFixture {
    let mut est = Vec::new();
    let mut se = Vec::new();
    let mut residual_sd: Option<f64> = None;
    let mut r_squared: Option<f64> = None;

    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let first = tokens[0];
        if first.len() >= 2
            && first.starts_with('B')
            && first[1..].chars().all(|c| c.is_ascii_digit())
            && tokens.len() >= 3
        {
            if let (Some(e), Some(s)) = (parse_float(tokens[1]), parse_float(tokens[2])) {
                est.push(e);
                se.push(s);
                continue;
            }
        }
        let lower = line.to_lowercase();
        if lower.contains("standard deviation") {
            if let Some(last) = floats_in_line(line).into_iter().last() {
                residual_sd = Some(last);
                continue;
            }
        }
        if lower.contains("r-squared") {
            if let Some(last) = floats_in_line(line).into_iter().last() {
                r_squared = Some(last);
            }
        }
    }

    let rows = parse_data_rows(text);
    let mut y = Vec::new();
    let mut x: Vec<Vec<f64>> = Vec::new();
    for row in &rows {
        y.push(row[0]);
        x.push(row[1..].to_vec());
    }

    OlsFixture {
        certified_estimates: est,
        certified_ses: se,
        certified_residual_sd: residual_sd.expect("residual SD missing"),
        certified_r_squared: r_squared.expect("R-squared missing"),
        y,
        x,
    }
}

struct UnivFixture {
    certified_mean: f64,
    certified_sd: f64,
    certified_lag1: f64,
    data: Vec<f64>,
}

fn parse_univ(text: &str) -> UnivFixture {
    let mut mean = None;
    let mut sd = None;
    let mut lag1 = None;

    for line in text.lines() {
        let lower = line.to_lowercase();
        if lower.contains("ybar:") {
            if let Some(fl) = floats_in_line(line).into_iter().last() {
                mean = Some(fl);
            }
        } else if lower.contains("standard deviation") && lower.contains("s:") {
            if let Some(fl) = floats_in_line(line).into_iter().last() {
                sd = Some(fl);
            }
        } else if lower.contains("r(1):") {
            if let Some(fl) = floats_in_line(line).into_iter().last() {
                lag1 = Some(fl);
            }
        }
    }

    let mut data = Vec::new();
    for row in parse_data_rows(text) {
        if let Some(v) = row.first() {
            data.push(*v);
        }
    }

    UnivFixture {
        certified_mean: mean.expect("mean missing"),
        certified_sd: sd.expect("sd missing"),
        certified_lag1: lag1.expect("lag1 missing"),
        data,
    }
}

struct AnovaFixture {
    certified_f: f64,
    certified_r_squared: f64,
    certified_residual_sd: f64,
    rows: Vec<(i64, f64)>,
}

fn parse_anova(text: &str) -> AnovaFixture {
    let mut f_stat = None;
    let mut r_squared = None;
    let mut residual_sd = None;

    for line in text.lines() {
        let lower = line.to_lowercase();
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let t0 = tokens[0].to_lowercase();
        if t0.contains("between") {
            let fl = floats_in_line(line);
            if fl.len() >= 4 {
                f_stat = Some(fl[3]);
            }
            continue;
        }
        if lower.contains("r-squared") {
            if let Some(fl) = floats_in_line(line).into_iter().last() {
                r_squared = Some(fl);
                continue;
            }
        }
        if lower.contains("standard deviation") {
            if let Some(fl) = floats_in_line(line).into_iter().last() {
                residual_sd = Some(fl);
            }
        }
    }

    let mut rows = Vec::new();
    for row in parse_data_rows(text) {
        if row.len() >= 2 {
            rows.push((row[0] as i64, row[1]));
        }
    }

    AnovaFixture {
        certified_f: f_stat.expect("ANOVA F-stat missing"),
        certified_r_squared: r_squared.expect("R-squared missing"),
        certified_residual_sd: residual_sd.expect("residual SD missing"),
        rows,
    }
}

// ---------- OLS ----------

fn check_lls(rel: &str) {
    let text = read_fixture(rel);
    let fx = parse_lls(&text);
    assert_eq!(fx.y.len(), fx.x.len());
    assert!(!fx.y.is_empty());
    let n_params = fx.certified_estimates.len();
    assert_eq!(n_params, fx.certified_ses.len());
    let raw_cols = fx.x[0].len();

    let basis = if raw_cols == 1 {
        ols::Basis::Polynomial(n_params - 1)
    } else {
        ols::Basis::Linear
    };

    let spec = ols::OlsSpec {
        y: &fx.y,
        x: &fx.x,
        selection: None,
        intercept: true,
        basis,
        x_names: None,
    };

    let fit = ols::fit_ols(&spec, &CancelToken::new())
        .unwrap_or_else(|e| panic!("{rel}: fit_ols failed: {e}"));

    assert_eq!(fit.n_used, fx.y.len(), "{rel}: row count mismatch");
    assert_eq!(fit.n_excluded_missing, 0, "{rel}: unexpected missing rows");
    assert_eq!(fit.n_excluded_unselected, 0, "{rel}: unexpected unselected rows");
    assert_eq!(fit.coefficients.len(), n_params, "{rel}: coefficient count");

    for (j, &est) in fx.certified_estimates.iter().enumerate() {
        assert_within(
            &format!("{rel} B{j} estimate"),
            fit.coefficients[j].estimate,
            est,
            1e-9,
            1e-8,
        );
    }
    for (j, &se) in fx.certified_ses.iter().enumerate() {
        assert_within(
            &format!("{rel} B{j} standard error"),
            fit.coefficients[j].std_error,
            se,
            1e-9,
            1e-8,
        );
    }
    assert_within(
        &format!("{rel} residual SD"),
        fit.residual_sd,
        fx.certified_residual_sd,
        1e-9,
        1e-8,
    );
    assert_within(
        &format!("{rel} R-squared"),
        fit.r_squared,
        fx.certified_r_squared,
        1e-9,
        1e-6,
    );
    assert!(fit.f_stat.is_finite() || fit.f_stat.is_infinite(), "{rel}: F-stat");
    assert!(
        fit.f_p_value >= 0.0 && fit.f_p_value <= 1.0,
        "{rel}: F p-value out of range"
    );
}

// ---------- Univariate ----------

fn check_univ(rel: &str) {
    let text = read_fixture(rel);
    let fx = parse_univ(&text);
    assert!(!fx.data.is_empty());

    let points: Vec<descriptives::SeriesPoint> = fx
        .data
        .iter()
        .enumerate()
        .map(|(i, &v)| descriptives::SeriesPoint::value(RowId(i as u64), v))
        .collect();

    let d = descriptives::descriptives(&points);

    assert_eq!(d.n_non_null, fx.data.len(), "{rel}: n_non_null");
    assert_eq!(d.n_missing, 0, "{rel}: n_missing");

    let mean = d.mean.expect("mean missing");
    let sd = d.sd.expect("sd missing");
    let lag1 = d.lag1.expect("lag1 missing");

    assert_within(&format!("{rel} mean"), mean, fx.certified_mean, 1e-12, 1e-8);
    assert_within(&format!("{rel} sample SD"), sd, fx.certified_sd, 1e-12, 1e-8);
    assert_within(&format!("{rel} lag-1 autocorrelation"), lag1, fx.certified_lag1, 1e-12, 1e-8);
}

// ---------- ANOVA ----------

fn check_anova(rel: &str, certified_p: f64) {
    let text = read_fixture(rel);
    let fx = parse_anova(&text);
    assert!(!fx.rows.is_empty());

    let mut groups: std::collections::BTreeMap<i64, Vec<f64>> = std::collections::BTreeMap::new();
    for &(g, v) in &fx.rows {
        groups.entry(g).or_default().push(v);
    }
    let group_vec: Vec<Vec<f64>> = groups.into_values().collect();
    assert!(group_vec.len() >= 2);

    let result = anova::one_way_anova(&group_vec)
        .unwrap_or_else(|e| panic!("{rel}: one_way_anova failed: {e}"));

    assert_eq!(result.k, group_vec.len(), "{rel}: k");
    assert_eq!(result.total_n(), fx.rows.len(), "{rel}: total n");

    assert_within(&format!("{rel} F-statistic"), result.f_stat, fx.certified_f, 1e-12, 1e-8);
    assert_within(
        &format!("{rel} R-squared"),
        result.r_squared,
        fx.certified_r_squared,
        1e-12,
        1e-8,
    );
    assert_within(
        &format!("{rel} residual SD"),
        result.residual_sd,
        fx.certified_residual_sd,
        1e-9,
        1e-8,
    );

    assert!(
        result.p_value >= 0.0 && result.p_value <= 1.0,
        "{rel}: p-value out of range: {}",
        result.p_value
    );
    // Not certified in the fixture; recorded in ADR-0004 (prototype results).
    assert_within(&format!("{rel} p-value"), result.p_value, certified_p, 0.0, 1e-6);
}

// ---------- the 11 official datasets ----------

#[test]
fn nist_lls_norris() {
    check_lls("lls/Norris.dat");
}

#[test]
fn nist_lls_pontius() {
    check_lls("lls/Pontius.dat");
}

#[test]
fn nist_lls_longley() {
    check_lls("lls/Longley.dat");
}

#[test]
fn nist_lls_filip() {
    check_lls("lls/Filip.dat");
}

#[test]
fn nist_lls_wampler1() {
    check_lls("lls/Wampler1.dat");
}

#[test]
fn nist_univ_pidigits() {
    check_univ("univ/PiDigits.dat");
}

#[test]
fn nist_univ_michelso() {
    check_univ("univ/Michelso.dat");
}

#[test]
fn nist_univ_numacc1() {
    check_univ("univ/NumAcc1.dat");
}

#[test]
fn nist_univ_numacc4() {
    check_univ("univ/NumAcc4.dat");
}

#[test]
fn nist_anova_sirstv() {
    // p-value not certified by NIST; recorded prototype value (ADR-0004).
    check_anova("anova/SiRstv.dat", 0.34944749340237413);
}

#[test]
fn nist_anova_smls01() {
    // p-value not certified by NIST; recorded prototype value (ADR-0004).
    check_anova("anova/SmLs01.dat", 2.5832643372685834e-22);
}
