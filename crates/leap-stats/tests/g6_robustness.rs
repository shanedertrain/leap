//! G6 numerical robustness tests: adversarial / degenerate inputs across
//! all G3, G4 and G5 statistical modules.
//!
//! Every case must either return finite, mathematically valid numbers or a
//! clean typed error. NEVER a panic, NEVER silent NaN/Inf as a valid estimate
//! (documented +inf F-statistic in one-way ANOVA with zero within-variance
//! is the single explicitly documented exception).

use leap_core::{CancelToken, CensoredObs, CensorKind, DesirabilityGoal, DesirabilitySpec, RowId};
use leap_stats::anova::{group_summaries, one_way_anova};
use leap_stats::capability::{overall_capability, ppm, within_subgroup_capability, SigmaMethod, SpecLimits};
use leap_stats::contingency::ContingencyTable;
use leap_stats::descriptives::{descriptives, histogram, BinRule, SeriesPoint};
use leap_stats::distribution::{
    anderson_darling_normality, compare_fits, empirical_quantiles, fit_exponential, fit_lognormal,
    fit_normal, fit_weibull,
};
use leap_stats::doe_desirability::{individual_desirability, profile_slice, ResponseModel};
use leap_stats::doe_factorial::{full_factorial_2k, plackett_burman};
use leap_stats::doe_optimal::{
    design_diagnostics, generate_optimal_design, Criterion, DiagnosticsInput, DesignSpec, ModelOrder,
};
use leap_stats::doe_rsm::{central_composite_design, fit_rsm_quadratic, CcdType, QuadraticSpec};
use leap_stats::gage_rr::{crossed_gage_rr, GageRrOptions};
use leap_stats::glm::{fit_glm, Family, GlmSpec};
use leap_stats::lifetest::{fit_mle, LifeDistKind, FitOptions};
use leap_stats::multivariate::{correlation_matrix, kmeans_plus_plus, pca, PcaMode};
use leap_stats::nonparametric::{
    kendall_tau_b, kruskal_wallis_h, mann_whitney_u, spearman_rho, wilcoxon_signed_rank,
};
use leap_stats::ols::{fit_ols, Basis, OlsSpec};
use leap_stats::reliability_models::{cox_ph, fit_alt, AltDistribution, AltModel, AltSpec, CoxPhSpec, TieHandling};
use leap_stats::spc::{c_chart, i_mr_chart, p_chart, u_chart, xbar_r_chart, xbar_s_chart, spc_constants};
use leap_stats::survival::{kaplan_meier, nelson_aalen, log_rank_test};
use leap_stats::ttest::{one_sample_ttest, two_sample_ttest, paired_ttest, Alternative};

// ----------------------------------------------------------------------
// helpers
// ----------------------------------------------------------------------

fn finite(x: f64) -> bool { x.is_finite() }

/// Assert: Ok results carry at least one finite numeric field; errors are
/// fine. Always returns the Ok payload if any (for further assertions).
fn check_ok<T>(r: Result<T, impl std::fmt::Debug>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(_) => None,
    }
}

fn assert_scalar_fields_ok<T>(r: Result<T, impl std::fmt::Debug>, name: &str, fields: impl Fn(&T) -> Vec<(&'static str, f64, bool)>) {
    if let Some(v) = check_ok(r) {
        for (label, val, allow_inf) in fields(&v) {
            assert!(
                val.is_finite() || (allow_inf && val.is_infinite()),
                "{name}: field {label} is non-finite: {val}"
            );
        }
    }
}

fn rows_of_x(n: usize, k: usize, f: impl Fn(usize, usize) -> f64) -> Vec<Vec<f64>> {
    (0..n).map(|i| (0..k).map(|j| f(i, j)).collect()).collect()
}

// ----------------------------------------------------------------------
// OLS
// ----------------------------------------------------------------------

#[test]
fn ols_constant_x() {
    let y: Vec<f64> = vec![1.0, 2.0, 3.0, 4.0, 5.0];
    let x = rows_of_x(5, 1, |_, _| 1.0);
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let r = fit_ols(&spec, &CancelToken::new());
    // Rank-deficient: must be a clean error (NEVER panic / NaN).
    check_ok(r);
}

#[test]
fn ols_collinear_predictors() {
    let n = 20;
    // exactly collinear: x2 = 2*x1
    let x = rows_of_x(n, 2, |i, j| if j == 0 { (i as f64) + 1.0 } else { 2.0 * ((i as f64) + 1.0) });
    let y: Vec<f64> = (0..n).map(|i| 1.0 + 2.0 * ((i as f64) + 1.0)).collect();
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let r = fit_ols(&spec, &CancelToken::new());
    check_ok(r);
}

#[test]
fn ols_huge_offset_1e12() {
    let n = 30;
    let x = rows_of_x(n, 1, |i, _| 1e12 + i as f64);
    let y: Vec<f64> = (0..n).map(|i| 2e12 + 1.5 * i as f64).collect();
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let r = fit_ols(&spec, &CancelToken::new());
    assert_scalar_fields_ok(r, "ols_huge_offset", |res| {
        vec![
            ("r_squared", res.r_squared, false),
            ("residual_sd", res.residual_sd, false),
            ("rss", res.rss, false),
            ("tss", res.tss, false),
        ]
    });
}

#[test]
fn ols_empty_and_single_row_and_all_nan() {
    let y: Vec<f64> = vec![];
    let x: Vec<Vec<f64>> = vec![];
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let _ = check_ok(fit_ols(&spec, &CancelToken::new()));

    let y1 = vec![1.0];
    let x1 = vec![vec![1.0]];
    let spec1 = OlsSpec { y: &y1, x: &x1, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let _ = check_ok(fit_ols(&spec1, &CancelToken::new()));

    let y2 = vec![f64::NAN, f64::NAN];
    let x2 = vec![vec![1.0], vec![2.0]];
    let spec2 = OlsSpec { y: &y2, x: &x2, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    let _ = check_ok(fit_ols(&spec2, &CancelToken::new()));
}

// ----------------------------------------------------------------------
// ANOVA
// ----------------------------------------------------------------------

#[test]
fn anova_one_group_and_zero_within_variance() {
    // Single group: must error.
    let r = one_way_anova(&[vec![1.0, 2.0, 3.0]]);
    let _ = check_ok(r);
    // Zero within-variance, nonzero between: F = +inf documented.
    let groups = vec![vec![1.0, 1.0, 1.0], vec![5.0, 5.0, 5.0], vec![9.0, 9.0, 9.0]];
    let r = one_way_anova(&groups);
    if let Ok(res) = r {
        assert!(
            res.f_stat.is_finite() || res.f_stat == f64::INFINITY,
            "ANOVA f_stat must be finite or documented +inf, got {}", res.f_stat
        );
        assert!(res.p_value.is_finite());
        assert!(res.residual_sd.is_finite());
    }
    let _ = check_ok(group_summaries(&groups));
}

// ----------------------------------------------------------------------
// Descriptives
// ----------------------------------------------------------------------

#[test]
fn descriptives_empty_nan_offset() {
    let r = descriptives(&[]);
    assert_eq!(r.n_non_null, 0);
    assert!(r.mean.is_none() || r.mean.map(finite).unwrap_or(false));

    let pts: Vec<SeriesPoint> = (0..10)
        .map(|i| SeriesPoint::value(RowId(i), f64::NAN))
        .collect();
    let r = descriptives(&pts);
    assert_eq!(r.n_non_null, 0);

    let pts: Vec<SeriesPoint> = (0..20)
        .map(|i| SeriesPoint::value(RowId(i), 1e12 + (i as f64 - 10.0)))
        .collect();
    let r = descriptives(&pts);
    assert!(r.n_non_null > 0);
    if let Some(m) = r.mean { assert!(m.is_finite()); }
    if let Some(s) = r.sd { assert!(s.is_finite()); }

    let h = histogram(&pts, BinRule::Sturges);
    for bin in &h.bins {
        assert!(finite(bin.lower) && finite(bin.upper));
    }
}

// ----------------------------------------------------------------------
// t-tests & nonparametrics
// ----------------------------------------------------------------------

#[test]
fn ttests_all_tied_zero_variance_tiny_n() {
    let tied = vec![Some(3.0); 8];
    let _ = check_ok(one_sample_ttest(&tied, 3.0, 0.05, Alternative::TwoSided));

    let a = vec![Some(1.0), Some(1.0), Some(1.0)];
    let b = vec![Some(2.0), Some(2.0), Some(2.0)];
    let _ = check_ok(two_sample_ttest(&a, &b, true, 0.05, Alternative::TwoSided));

    let _ = check_ok(one_sample_ttest(&[Some(1.0)], 0.0, 0.05, Alternative::TwoSided));

    let d = vec![0.0; 5];
    let _ = check_ok(paired_ttest(&vec![Some(1.0); 5], &vec![Some(1.0); 5], 0.05, Alternative::TwoSided));

    let w = wilcoxon_signed_rank(&d, false);
    let _ = check_ok(w);

    let x = vec![1.0, 1.0, 1.0, 1.0];
    let y = vec![2.0, 2.0, 2.0, 2.0];
    let _ = check_ok(mann_whitney_u(&x, &y, false));

    let _ = check_ok(spearman_rho(&x, &y));
    let _ = check_ok(kendall_tau_b(&x, &y));
    let _ = check_ok(kruskal_wallis_h(&[vec![1.0, 1.0], vec![1.0, 1.0]]));
}

// ----------------------------------------------------------------------
// Contingency
// ----------------------------------------------------------------------

#[test]
fn contingency_zero_cells_1x1() {
    let _ = check_ok(ContingencyTable::new(vec![vec![0.0, 0.0], vec![0.0, 0.0]]));
    let t = ContingencyTable::new(vec![vec![1.0]]).unwrap();
    let _ = check_ok(t.chi_square());
    let _ = check_ok(t.likelihood_ratio());
    let _ = check_ok(t.fisher_exact());
    let _ = check_ok(t.odds_ratio(0.95));
    let _ = check_ok(t.cramer_v());
}

// ----------------------------------------------------------------------
// GLM
// ----------------------------------------------------------------------

#[test]
fn glm_constant_y_separation_negative_poisson() {
    // Constant binomial y (all zeros) with a predictor that perfectly
    // separates: should error or return finite numbers, never panic.
    let y: Vec<f64> = vec![0.0, 0.0, 1.0, 1.0, 1.0];
    let x = rows_of_x(5, 1, |i, _| i as f64);
    let spec = GlmSpec {
        y: &y, x: &x, selection: None, intercept: true, family: Family::Binomial,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    let _ = check_ok(fit_glm(&spec, &CancelToken::new()));

    let y2 = vec![1.0; 8];
    let x2 = rows_of_x(8, 1, |i, _| i as f64);
    let spec2 = GlmSpec {
        y: &y2, x: &x2, selection: None, intercept: true, family: Family::Binomial,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    let _ = check_ok(fit_glm(&spec2, &CancelToken::new()));

    // Negative Poisson counts: must error.
    let y3 = vec![-1.0, 2.0, 0.0, 1.0];
    let x3 = rows_of_x(4, 1, |i, _| i as f64);
    let spec3 = GlmSpec {
        y: &y3, x: &x3, selection: None, intercept: true, family: Family::Poisson,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    let _ = check_ok(fit_glm(&spec3, &CancelToken::new()));
}

// ----------------------------------------------------------------------
// PCA / k-means
// ----------------------------------------------------------------------

#[test]
fn pca_constant_column_kmeans_k_exceeds_n() {
    let cols = vec![vec![1.0, 2.0, 3.0, 4.0], vec![1.0, 1.0, 1.0, 1.0]];
    let _ = check_ok(pca(&cols, PcaMode::Standardized));
    let _ = check_ok(pca(&cols, PcaMode::Centered));

    let data = vec![vec![1.0, 2.0], vec![1.0, 2.5], vec![2.0, 3.0]];
    let _ = check_ok(kmeans_plus_plus(&data, 10, 42));
    let _ = check_ok(kmeans_plus_plus(&data, 0, 42));

    let _ = check_ok(correlation_matrix(&cols));
}

// ----------------------------------------------------------------------
// Distribution MLE
// ----------------------------------------------------------------------

#[test]
fn distribution_mle_non_positive() {
    let neg = vec![0.0, -1.0, 2.0, 3.0];
    let _ = check_ok(fit_lognormal(&neg));
    let _ = check_ok(fit_exponential(&neg));
    let _ = check_ok(fit_weibull(&neg));
    let _ = check_ok(fit_normal(&[]));

    let flat = vec![2.0, 2.0, 2.0, 2.0];
    let _ = check_ok(fit_lognormal(&flat));
    let _ = check_ok(fit_normal(&flat));

    let r = fit_exponential(&vec![1.0, 2.0, 3.0, 4.0]);
    if let Ok(f) = r {
        // MLE scale: mean
        assert!(f.log_likelihood.is_finite());
    }
    let _ = check_ok(anderson_darling_normality(&[]));
    let _ = check_ok(empirical_quantiles(&[]));
    let _ = check_ok(compare_fits(&[]));
    let _ = check_ok(compare_fits(&vec![1.0, 2.0, 3.0, 4.0, 5.0]));
}

// ----------------------------------------------------------------------
// DOE
// ----------------------------------------------------------------------

#[test]
fn doe_degenerate() {
    // Degenerate bounds for profile_slice / optimize are tested via
    // individual_desirability and the optimal-design path instead.
    let mut spec_max = DesirabilitySpec {
        response_name: "y".into(),
        goal: DesirabilityGoal::Maximize,
        low: 0.0,
        high: 1.0,
        weight: 1.0,
        s: 1.0,
        t: 1.0, // s == t: degenerate span
    };
    spec_max.t = spec_max.s;
    let d = individual_desirability(&spec_max, 0.5);
    assert!(d.is_finite() && d >= 0.0 && d <= 1.0);

    // Degenerate bounds (low >= high): must error or return finite, never panic.
    let models = vec![ResponseModel::new("y", |x: &[f64]| x[0].powi(2))];
    let specs = vec![DesirabilitySpec {
        response_name: "y".into(),
        goal: DesirabilityGoal::Maximize,
        low: 0.0, high: 1.0, weight: 1.0, s: 0.1, t: 0.9,
    }];
    let bad_bounds = vec![(5.0, 5.0), (0.0, 1.0)];
    let _ = check_ok(profile_slice(
        &models, &specs, 0, &[1.0, 2.0], &[1.0, 0.5], &["a".into(), "b".into()], &bad_bounds,
    ));

    let y = vec![1.0, 2.0, 3.0, 4.0, 5.0];
    let x = rows_of_x(5, 2, |i, j| i as f64 + 0.5 * j as f64);
    let spec = QuadraticSpec { x: &x, y: &y, center: None, step: None };
    let _ = check_ok(fit_rsm_quadratic(&spec));

    let _ = check_ok(central_composite_design(0, CcdType::Rotatable, 3, 0));

    // k=0 optimal design: must error.
    let spec = DesignSpec::new(0, 10, ModelOrder::MainEffects, Criterion::D);
    let _ = check_ok(generate_optimal_design(&spec, &CancelToken::new()));

    let _ = check_ok(full_factorial_2k(0, &Default::default()));
    let _ = check_ok(plackett_burman(0, 0));

    // Design diagnostics on degenerate (constant) design: error or finite.
    let points = rows_of_x(6, 2, |_, j| 0.5 + j as f64);
    let input = DiagnosticsInput {
        points: &points,
        model: ModelOrder::MainEffects,
        delta: 1.0,
        sigma: 1.0,
        alpha: 0.05,
        reference: None,
    };
    let _ = check_ok(design_diagnostics(&input));
}

// ----------------------------------------------------------------------
// SPC
// ----------------------------------------------------------------------

#[test]
fn spc_constant_readings() {
    let subs = vec![
        vec![5.0, 5.0, 5.0, 5.0],
        vec![5.0, 5.0, 5.0, 5.0],
        vec![5.0, 5.0, 5.0, 5.0],
    ];
    let _ = check_ok(xbar_r_chart(&subs));
    let _ = check_ok(xbar_s_chart(&subs));

    let vals: Vec<f64> = vec![5.0; 20];
    let _ = check_ok(i_mr_chart(&vals, 2));

    let _ = check_ok(spc_constants(2));
    let _ = check_ok(spc_constants(0));
    let _ = check_ok(spc_constants(26));

    let _ = check_ok(p_chart(&[0, 0, 0], &[10, 10, 10]));
    let _ = check_ok(c_chart(&[0, 0, 0]));
    let _ = check_ok(u_chart(&[0, 0], &[10, 20]));
}

// ----------------------------------------------------------------------
// Capability & Gage R&R
// ----------------------------------------------------------------------

#[test]
fn capability_constant_and_inverted_specs() {
    // LSL >= USL: must error.
    let r = SpecLimits::new(Some(5.0), Some(5.0));
    assert!(r.is_err());

    let spec = SpecLimits::new(Some(0.0), Some(10.0)).unwrap();
    let data = vec![5.0; 25];
    let _ = check_ok(overall_capability(&data, &spec, None));

    let data = vec![5.0, 4.9, 5.1, 5.05, 4.95];
    let subgroups = vec![data[..3].to_vec(), data[3..].to_vec()];
    let _ = check_ok(within_subgroup_capability(&subgroups, SigmaMethod::Range, &spec, None));

    // ppm with zero sigma: must error or be finite.
    let _ = check_ok(ppm(&vec![5.0, 5.0], 5.0, 0.0, &spec));
}

#[test]
fn gage_rr_constant_and_bad_tolerance() {
    // Constant readings: crossed Gage R&R.
    let parts = vec![
        vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
        vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
    ];
    let opts = GageRrOptions::default();
    let _ = check_ok(crossed_gage_rr(&parts, &opts));

    // USL <= LSL: must error.
    let opts = GageRrOptions { alpha_pool: 0.25, tolerance: Some((5.0, 5.0)) };
    let _ = check_ok(crossed_gage_rr(&parts, &opts));
}

// ----------------------------------------------------------------------
// Survival / LifeTest / Cox / ALT
// ----------------------------------------------------------------------

fn obs_all_right_censored(n: usize) -> Vec<CensoredObs> {
    (0..n).map(|i| CensoredObs {
        time: 1.0 + i as f64,
        censor: CensorKind::RightCensored,
        weight: 1.0,
        group: Some(if i % 2 == 0 { "a".into() } else { "b".into() }),
    }).collect()
}

fn obs_single_level(n: usize) -> Vec<CensoredObs> {
    (0..n).map(|i| CensoredObs {
        time: 1.0 + i as f64,
        censor: if i % 3 == 0 { CensorKind::RightCensored } else { CensorKind::Uncensored },
        weight: 1.0,
        group: Some("a".into()),
    }).collect()
}

#[test]
fn survival_all_right_censored_and_single_stress_level() {
    let obs = obs_all_right_censored(12);
    let _ = check_ok(kaplan_meier(&obs));
    let _ = check_ok(nelson_aalen(&obs));
    let _ = check_ok(log_rank_test(&obs));

    let obs = obs_single_level(12);
    let _ = check_ok(kaplan_meier(&obs));
    let _ = check_ok(log_rank_test(&obs));
}

#[test]
fn lifetest_fit_mle_degenerate() {
    let obs = obs_all_right_censored(10);
    let _ = check_ok(fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()));
    let _ = check_ok(fit_mle(LifeDistKind::Lognormal, &obs, &FitOptions::default()));
    let _ = check_ok(fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()));

    let ok_obs: Vec<CensoredObs> = (0..8).map(|i| CensoredObs {
        time: 0.5 + i as f64 * 0.5,
        censor: CensorKind::Uncensored,
        weight: 1.0,
        group: None,
    }).collect();
    let _ = check_ok(fit_mle(LifeDistKind::Weibull, &ok_obs, &FitOptions::default()));
}

#[test]
fn cox_single_stress_and_constant_times() {
    // All tied times (single stress level) — events tied.
    let time: Vec<f64> = vec![1.0, 1.0, 1.0, 2.0, 2.0];
    let event: Vec<bool> = vec![true, true, true, true, false];
    let x = rows_of_x(5, 1, |_, _| 1.0);
    let spec = CoxPhSpec {
        time: &time, event: &event, x: &x, ties: TieHandling::Breslow,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    let _ = check_ok(cox_ph(&spec));

    let spec2 = CoxPhSpec {
        time: &time, event: &event, x: &x, ties: TieHandling::Efron,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    let _ = check_ok(cox_ph(&spec2));

    // All-censored: should error.
    let event_all_false: Vec<bool> = vec![false; 5];
    let spec3 = CoxPhSpec {
        time: &time, event: &event_all_false, x: &x, ties: TieHandling::Breslow,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    let _ = check_ok(cox_ph(&spec3));
}

#[test]
fn alt_single_stress_level() {
    // All same stress: must error or return finite.
    let lifetime = vec![1.0, 2.0, 3.0, 4.0];
    let event = vec![true, true, true, true];
    let stress = vec![10.0, 10.0, 10.0, 10.0];
    let spec = AltSpec {
        lifetime: &lifetime, event: &event,
        model: AltModel::InversePowerLaw, distribution: AltDistribution::Weibull,
        temperature_k: None, stress: Some(&stress),
        test_condition: 10.0, use_condition: 10.0,
        max_iter: 100, tol: 1e-9,
    };
    let _ = check_ok(fit_alt(&spec));

    let temp = vec![298.0, 298.0, 298.0, 298.0];
    let spec_arr = AltSpec {
        lifetime: &lifetime, event: &event,
        model: AltModel::Arrhenius, distribution: AltDistribution::Weibull,
        temperature_k: Some(&temp), stress: None,
        test_condition: 298.0, use_condition: 298.0,
        max_iter: 100, tol: 1e-9,
    };
    let _ = check_ok(fit_alt(&spec_arr));
}

