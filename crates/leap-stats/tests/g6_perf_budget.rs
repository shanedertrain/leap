//! G6 performance budget regression tests.
//!
//! Generous debug-build-safe ceilings: they never flake under CI load but
//! still catch accidental O(N^2) blowups. All inputs are generated
//! deterministically (LCG) — no clocks, no rand, no network.

use std::time::Instant;

use leap_core::{CancelToken, CensoredObs, CensorKind, RowId};
use leap_stats::descriptives::{descriptives, histogram, BinRule, SeriesPoint};
use leap_stats::diagnostics::{residual_diagnostics, DiagnosticsInput};
use leap_stats::ols::{fit_ols, Basis, OlsSpec};
use leap_stats::spc::{check_nelson_rules, xbar_r_chart};
use leap_stats::survival::{kaplan_meier, log_rank_test};

/// Deterministic splitmix-ish LCG for reproducible synthetic inputs.
struct Lcg(u64);

impl Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

#[test]
fn g6_descriptives_histogram_100k() {
    const N: usize = 100_000;
    let mut rng = Lcg(0x5EED);
    let points: Vec<SeriesPoint> = (0..N)
        .map(|i| {
            let v = 100.0 + 50.0 * rng.next_f64() + 10.0 * (i as f64 * 0.001).sin();
            SeriesPoint::value(RowId(i as u64), v)
        })
        .collect();

    let t0 = Instant::now();
    let d = descriptives(&points);
    let h = histogram(&points, BinRule::FreedmanDiaconis);
    let elapsed = t0.elapsed();

    assert_eq!(d.n_non_null, N);
    assert!(d.mean.is_some());
    assert!(d.sd.is_some());
    assert!(h.total_counted() == N);
    assert!(h.bins.len() >= 1);
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "descriptives+histogram took {:?} (ceiling 1.0 s)",
        elapsed
    );
}

#[test]
fn g6_qr_ols_diagnostics_10k_5pred() {
    const N: usize = 10_000;
    const P: usize = 5;
    let mut rng = Lcg(0x1234_5678);
    let mut y = Vec::with_capacity(N);
    let mut x: Vec<Vec<f64>> = Vec::with_capacity(N);
    for _ in 0..N {
        let row: Vec<f64> = (0..P).map(|_| rng.next_f64() * 2.0 - 1.0).collect();
        let resp = 0.5 + 0.8 * row[0] - 1.2 * row[1] + 0.4 * row[2] + 0.1 * row[3] - 0.3 * row[4]
            + 0.25 * (rng.next_f64() - 0.5);
        y.push(resp);
        x.push(row);
    }

    let token = CancelToken::new();
    let t0 = Instant::now();
    let spec = OlsSpec {
        y: &y,
        x: &x,
        selection: None,
        intercept: true,
        basis: Basis::Linear,
        x_names: None,
    };
    let res = fit_ols(&spec, &token).expect("fit_ols");
    assert_eq!(res.n_used, N);
    assert!(res.rank >= P);

    // Residual diagnostics on an intercepted design (matching the OLS model).
    let mut design: Vec<Vec<f64>> = Vec::with_capacity(N);
    for row in &x {
        let mut d = vec![1.0];
        d.extend_from_slice(row);
        design.push(d);
    }
    let row_ids: Vec<RowId> = (0..N).map(|i| RowId(i as u64)).collect();
    let diag_input = DiagnosticsInput { row_ids, y: y.clone(), design };
    let diag = residual_diagnostics(&diag_input).expect("residual_diagnostics");
    let elapsed = t0.elapsed();

    assert_eq!(diag.n_used, N);
    assert_eq!(diag.rows.len(), N);
    assert_eq!(diag.q_q.len(), N);
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "QR OLS + diagnostics took {:?} (ceiling 2.0 s)",
        elapsed
    );
}

#[test]
fn g6_spc_nelson_200_subgroups() {
    const G: usize = 200;
    const SUB: usize = 5;
    let mut rng = Lcg(0xBEEF);
    let subgroups: Vec<Vec<f64>> = (0..G)
        .map(|_| {
            let base = 10.0 + (rng.next_f64() - 0.5);
            (0..SUB).map(|_| base + (rng.next_f64() - 0.5) * 0.6).collect()
        })
        .collect();

    let t0 = Instant::now();
    let chart = xbar_r_chart(&subgroups).expect("xbar_r_chart");
    let means = chart.subgroup_means.clone();
    let sigma = chart.sigma_hat;
    let violations = check_nelson_rules(&means, chart.xbar_center, sigma);
    let elapsed = t0.elapsed();

    assert_eq!(chart.subgroup_means.len(), G);
    assert!(chart.sigma_hat > 0.0);
    let _ = violations; // rules 1..8 executed
    assert!(
        elapsed.as_secs_f64() < 0.5,
        "Xbar-R + Nelson 1..8 took {:?} (ceiling 0.5 s)",
        elapsed
    );
}

#[test]
fn g6_kaplan_meier_log_rank_5k() {
    const N: usize = 5_000;
    let mut rng = Lcg(0xCAFE);
    let obs: Vec<CensoredObs> = (0..N)
        .map(|i| {
            let t = 1.0 + (rng.next_f64() * 99.0).round();
            let right_censored = rng.next_f64() < 0.25;
            CensoredObs {
                time: t,
                censor: if right_censored { CensorKind::RightCensored } else { CensorKind::Uncensored },
                weight: 1.0,
                group: Some(if i % 2 == 0 { "A".to_string() } else { "B".to_string() }),
            }
        })
        .collect();

    let t0 = Instant::now();
    let km = kaplan_meier(&obs).expect("kaplan_meier");
    let lr = log_rank_test(&obs).expect("log_rank_test");
    let elapsed = t0.elapsed();

    assert!(!km.times.is_empty());
    assert_eq!(km.survival.len(), km.times.len());
    assert!(lr.chi2 >= 0.0);
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "Kaplan-Meier + Log-Rank took {:?} (ceiling 1.0 s)",
        elapsed
    );
}
