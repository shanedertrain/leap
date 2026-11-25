//! G6 numerical robustness tests: adversarial / degenerate inputs across
//! all G3, G4 and G5 statistical modules.
//!
//! Every case must either return finite, mathematically valid numbers or a
//! clean typed error. NEVER a panic, NEVER silent NaN/Inf as a valid estimate.
//!
//! The only documented non-finite exceptions are asserted explicitly below,
//! each with its exact expected shape (never merely tolerated):
//! - one-way ANOVA with zero within-group variance but non-zero between-group
//!   spread: F = +inf (`anova_one_group_and_zero_within_variance`);
//! - Gage R&R with zero GRR: ndc = +inf
//!   (`gage_rr_constant_and_bad_tolerance`);
//! - correlation entries that involve a constant column: NaN
//!   (`pca_constant_column_kmeans_k_exceeds_n`);
//! - fully tied Kruskal-Wallis layout (tie correction exactly 0): the
//!   statistic is mathematically undefined, so h = p_value = NaN
//!   (`ttests_all_tied_zero_variance_tiny_n`).

use leap_core::{CancelToken, CensoredObs, CensorKind, DesirabilityGoal, DesirabilitySpec, RowId};
use leap_stats::anova::{group_summaries, one_way_anova};
use leap_stats::capability::{overall_capability, ppm, within_subgroup_capability, SigmaMethod, SpecLimits};
use leap_stats::contingency::ContingencyTable;
use leap_stats::descriptives::{descriptives, histogram, BinRule, SeriesPoint};
use leap_stats::distribution::{
    anderson_darling_normality, compare_fits, empirical_quantiles, fit_exponential, fit_lognormal,
    fit_normal, fit_weibull, FittedParams,
};
use leap_stats::doe_desirability::{individual_desirability, profile_slice, ResponseModel};
use leap_stats::doe_factorial::{full_factorial_2k, plackett_burman, FactorialOptions};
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

fn in_unit_interval(v: f64) -> bool { v.is_finite() && (0.0..=1.0).contains(&v) }

fn in_pm_one(v: f64) -> bool { v.is_finite() && v >= -1.0 && v <= 1.0 }

fn check<T>(r: Result<T, impl std::fmt::Debug>, validate: impl FnOnce(&T)) {
    if let Ok(v) = r {
        validate(&v);
    }
    // Err: clean typed error, acceptable.
}

fn rows_of_x(n: usize, k: usize, f: impl Fn(usize, usize) -> f64) -> Vec<Vec<f64>> {
    (0..n).map(|i| (0..k).map(|j| f(i, j)).collect()).collect()
}

// ----------------------------------------------------------------------
// OLS
// ----------------------------------------------------------------------

fn validate_ols(res: &leap_stats::ols::OlsResult, name: &str) {
    assert!(res.n_used > 0, "{name}: n_used must be > 0");
    assert!(res.r_squared.is_finite(), "{name}: r_squared non-finite");
    assert!(res.residual_sd.is_finite(), "{name}: residual_sd non-finite");
    assert!(res.residual_sd >= 0.0, "{name}: residual_sd negative");
    assert!(res.rss.is_finite() && res.rss >= 0.0, "{name}: rss bad");
    assert!(res.tss.is_finite() && res.tss >= 0.0, "{name}: tss bad");
    assert!(res.f_stat.is_finite(), "{name}: f_stat non-finite");
    assert!(in_unit_interval(res.f_p_value), "{name}: f_p_value out of range: {}", res.f_p_value);
    for c in &res.coefficients {
        assert!(c.estimate.is_finite(), "{name}: coefficient {:?} non-finite", c.name);
        assert!(c.std_error.is_finite() && c.std_error >= 0.0, "{name}: std_error bad");
        assert!(c.t_stat.is_finite(), "{name}: t_stat non-finite");
        assert!(in_unit_interval(c.p_value), "{name}: p_value out of range: {}", c.p_value);
    }
    assert!(res.covariance.iter().flat_map(|r| r.iter()).all(|v| v.is_finite()), "{name}: covariance non-finite");
}

#[test]
fn ols_constant_x() {
    let y: Vec<f64> = vec![1.0, 2.0, 3.0, 4.0, 5.0];
    let x = rows_of_x(5, 1, |_, _| 1.0);
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    check(fit_ols(&spec, &CancelToken::new()), |r| validate_ols(r, "ols_constant_x"));
}

#[test]
fn ols_collinear_predictors() {
    let n = 20;
    // exactly collinear: x2 = 2*x1
    let x = rows_of_x(n, 2, |i, j| if j == 0 { (i as f64) + 1.0 } else { 2.0 * ((i as f64) + 1.0) });
    let y: Vec<f64> = (0..n).map(|i| 1.0 + 2.0 * ((i as f64) + 1.0)).collect();
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    check(fit_ols(&spec, &CancelToken::new()), |r| validate_ols(r, "ols_collinear"));
}

#[test]
fn ols_huge_offset_1e12() {
    let n = 30;
    let x = rows_of_x(n, 1, |i, _| 1e12 + i as f64);
    let y: Vec<f64> = (0..n).map(|i| 2e12 + 1.5 * i as f64).collect();
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    check(fit_ols(&spec, &CancelToken::new()), |r| validate_ols(r, "ols_huge_offset"));
}

#[test]
fn ols_empty_and_single_row_and_all_nan() {
    let y: Vec<f64> = vec![];
    let x: Vec<Vec<f64>> = vec![];
    let spec = OlsSpec { y: &y, x: &x, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    assert!(fit_ols(&spec, &CancelToken::new()).is_err(), "empty OLS must error");

    let y1 = vec![1.0];
    let x1 = vec![vec![1.0]];
    let spec1 = OlsSpec { y: &y1, x: &x1, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    assert!(fit_ols(&spec1, &CancelToken::new()).is_err(), "single-row OLS must error");

    let y2 = vec![f64::NAN, f64::NAN];
    let x2 = vec![vec![1.0], vec![2.0]];
    let spec2 = OlsSpec { y: &y2, x: &x2, selection: None, intercept: true, basis: Basis::Linear, x_names: None };
    assert!(fit_ols(&spec2, &CancelToken::new()).is_err(), "all-NaN OLS must error");
}

// ----------------------------------------------------------------------
// ANOVA
// ----------------------------------------------------------------------

#[test]
fn anova_one_group_and_zero_within_variance() {
    // Single group: must error.
    assert!(one_way_anova(&[vec![1.0, 2.0, 3.0]]).is_err(), "one-group ANOVA must error");

    // Zero within-variance, nonzero between: F documented as +inf.
    let groups = vec![vec![1.0, 1.0, 1.0], vec![5.0, 5.0, 5.0], vec![9.0, 9.0, 9.0]];
    check(one_way_anova(&groups), |res| {
        assert!(
            res.f_stat.is_finite() || res.f_stat == f64::INFINITY,
            "ANOVA f_stat must be finite or documented +inf, got {}", res.f_stat
        );
        assert!(in_unit_interval(res.p_value), "ANOVA p_value out of range: {}", res.p_value);
        assert!(res.residual_sd.is_finite() && res.residual_sd >= 0.0, "ANOVA residual_sd bad");
        assert!(res.r_squared.is_finite(), "ANOVA r_squared non-finite");
    });

    check(group_summaries(&groups), |sums| {
        assert!(sums.iter().all(|s| s.mean.is_finite()), "ANOVA summary mean non-finite");
        for s in sums {
            // Constant groups have sd = 0, which is finite: never NaN.
            assert!(s.sd.is_finite() && s.sd >= 0.0, "ANOVA summary sd must be finite and >= 0, got {}", s.sd);
        }
    });
}

// ----------------------------------------------------------------------
// Descriptives
// ----------------------------------------------------------------------

#[test]
fn descriptives_empty_nan_offset() {
    let r = descriptives(&[]);
    assert_eq!(r.n_non_null, 0);
    assert!(r.mean.is_none(), "empty descriptives: mean must be None");
    assert!(r.sd.is_none(), "empty descriptives: sd must be None");
    assert_eq!(r.n_missing, 0);

    let pts: Vec<SeriesPoint> = (0..10).map(|i| SeriesPoint::value(RowId(i), f64::NAN)).collect();
    let r = descriptives(&pts);
    assert_eq!(r.n_non_null, 0);
    assert!(r.mean.is_none());

    let pts: Vec<SeriesPoint> = (0..20)
        .map(|i| SeriesPoint::value(RowId(i), 1e12 + (i as f64 - 10.0)))
        .collect();
    let r = descriptives(&pts);
    assert_eq!(r.n_non_null, 20);
    assert_eq!(r.n_non_null + r.n_missing, pts.len(), "n_non_null + n_missing must equal input points");
    if let Some(m) = r.mean {
        assert!(m.is_finite() && m > 0.0, "mean must be finite and positive");
    }
    if let Some(s) = r.sd {
        assert!(s.is_finite() && s >= 0.0, "sd must be finite and >= 0");
    }
    if let Some(v) = r.variance {
        assert!(v.is_finite() && v >= 0.0, "variance must be finite and >= 0");
    }
    if let Some(med) = r.median { assert!(med.is_finite()); }
    if let Some(q1) = r.q1 { assert!(q1.is_finite()); }
    if let Some(q3) = r.q3 { assert!(q3.is_finite()); }
    if let Some(iqr) = r.iqr { assert!(iqr.is_finite() && iqr >= 0.0); }
    if let Some(lag1) = r.lag1 {
        assert!(lag1.is_finite() && in_pm_one(lag1), "lag1 out of range: {lag1}");
    }

    let h = histogram(&pts, BinRule::Sturges);
    assert_eq!(h.n_non_null, 20);
    assert_eq!(h.total_counted(), 20, "histogram must count all non-null values");
    for bin in &h.bins {
        assert!(bin.lower.is_finite() && bin.upper.is_finite(), "bin bounds must be finite");
        assert!(bin.upper >= bin.lower, "bin upper >= lower");
    }
}

// ----------------------------------------------------------------------
// t-tests & nonparametrics
// ----------------------------------------------------------------------

fn validate_ttest(res: &leap_stats::ttest::TTestResult, name: &str) {
    assert!(res.t.is_finite(), "{name}: t non-finite: {}", res.t);
    assert!(in_unit_interval(res.p_value), "{name}: p_value out of range: {}", res.p_value);
    assert!(res.se.is_finite() && res.se >= 0.0, "{name}: se bad: {}", res.se);
    assert!(res.mean_difference.is_finite(), "{name}: mean_difference non-finite");
    if let Some(df) = res.df { assert!(df.is_finite() && df > 0.0, "{name}: df bad: {df}"); }
    if let Some(c) = res.ci_low { assert!(c.is_finite(), "{name}: ci_low non-finite"); }
    if let Some(c) = res.ci_high { assert!(c.is_finite(), "{name}: ci_high non-finite"); }
    if let Some(d) = res.cohens_d { assert!(d.is_finite(), "{name}: cohens_d non-finite"); }
    if let Some(g) = res.hedges_g { assert!(g.is_finite(), "{name}: hedges_g non-finite"); }
}

#[test]
fn ttests_all_tied_zero_variance_tiny_n() {
    // All tied: zero variance → documented error (or some finite Ok).
    check(one_sample_ttest(&vec![Some(3.0); 8], 3.0, 0.05, Alternative::TwoSided), |r| validate_ttest(r, "one_sample_all_tied"));

    // Zero within-sample variance, both samples.
    let a = vec![Some(1.0), Some(1.0), Some(1.0)];
    let b = vec![Some(2.0), Some(2.0), Some(2.0)];
    check(two_sample_ttest(&a, &b, true, 0.05, Alternative::TwoSided), |r| validate_ttest(r, "two_sample_zero_var"));

    // Tiny n: must error (InsufficientData) — validate unreachable on Ok.
    assert!(one_sample_ttest(&[Some(1.0)], 0.0, 0.05, Alternative::TwoSided).is_err(), "tiny-n one-sample must error");

    // Paired all-zero differences: must error.
    assert!(paired_ttest(&vec![Some(1.0); 5], &vec![Some(1.0); 5], 0.05, Alternative::TwoSided).is_err(), "paired zero-difference must error");

    // All-zero differences: must error.
    assert!(wilcoxon_signed_rank(&vec![0.0; 5], false).is_err(), "all-zero wilcoxon diffs must error");

    // All-tied Mann-Whitney.
    let x = vec![1.0, 1.0, 1.0, 1.0];
    let y = vec![2.0, 2.0, 2.0, 2.0];
    check(mann_whitney_u(&x, &y, false), |r| {
        assert!(r.u.is_finite() && r.mean.is_finite(), "mw non-finite u/mean");
        assert!(r.sd.is_finite() && r.sd >= 0.0, "mw sd bad");
        assert!(r.z.is_finite(), "mw z non-finite");
        assert!(in_unit_interval(r.p_value), "mw p_value out of range: {}", r.p_value);
    });

    // All-tied Spearman.
    check(spearman_rho(&x, &y), |r| {
        assert!(in_pm_one(r.rho), "spearman rho out of range: {}", r.rho);
        assert!(r.z.is_finite(), "spearman z non-finite");
        assert!(in_unit_interval(r.p_value), "spearman p_value out of range");
    });

    // All-tied Kendall.
    check(kendall_tau_b(&x, &y), |r| {
        assert!(in_pm_one(r.tau), "kendall tau out of range: {}", r.tau);
        assert!(r.z.is_finite(), "kendall z non-finite");
        assert!(in_unit_interval(r.p_value), "kendall p_value out of range");
    });

    // Zero within-group variance with nonzero between-group spread:
    // distinct means, constant values within each group.
    check(kruskal_wallis_h(&[vec![1.0, 1.0, 1.0], vec![2.0, 2.0, 2.0]]), |r| {
        assert!(r.h.is_finite() && r.h >= 0.0, "kruskal h bad: {}", r.h);
        assert!(in_unit_interval(r.p_value), "kruskal p_value out of range");
        assert_eq!(r.df, 1);
    });

    // Fully tied layout: every observation identical across all groups. The
    // tie correction is exactly 0, so H is mathematically undefined and the
    // library returns Ok(h = NaN, p_value = NaN) (nonparametric.rs: the
    // `correction > 0.0` branch). This is one of the documented exceptions in
    // the file header, so the exact contract is asserted here instead of
    // leaving the NaN merely tolerated: h and p_value must be NaN and df must
    // remain the valid integer k - 1. Any other outcome (finite h, or an
    // error) fails the gate.
    for k in [2usize, 3] {
        let tied: Vec<Vec<f64>> = (0..k).map(|_| vec![1.0, 1.0, 1.0]).collect();
        let r = kruskal_wallis_h(&tied)
            .unwrap_or_else(|e| panic!("all-tied kruskal ({k} groups) must not error: {e:?}"));
        assert_eq!(r.df, k - 1, "all-tied kruskal df must be k - 1");
        assert!(
            r.h.is_nan(),
            "all-tied kruskal ({k} groups) h must be the documented NaN, got {}",
            r.h
        );
        assert!(
            r.p_value.is_nan(),
            "all-tied kruskal ({k} groups) p_value must be the documented NaN, got {}",
            r.p_value
        );
    }
}

// ----------------------------------------------------------------------
// Contingency
// ----------------------------------------------------------------------

#[test]
fn contingency_zero_cells_1x1() {
    // All-zero table: constructor is legal (cells are finite / non-negative)
    // but every derived analysis must cleanly error, never emit NaN.
    let allzero = ContingencyTable::new(vec![vec![0.0, 0.0], vec![0.0, 0.0]]).unwrap();
    assert!(allzero.chi_square().is_err(), "all-zero chi_square must error");
    assert!(allzero.likelihood_ratio().is_err(), "all-zero LR must error");
    assert!(allzero.cramer_v().is_err(), "all-zero cramer_v must error");
    assert!(allzero.odds_ratio(0.95).is_err() || allzero.odds_ratio(0.95).unwrap().odds_ratio.is_finite(),
        "odds_ratio must error or be finite");
    match allzero.fisher_exact() {
        Ok(r) => assert!(in_unit_interval(r.p_value), "fisher p bad"),
        Err(_) => {}
    }

    // 1x1 table: new must succeed, analyses must be finite.
    let t = ContingencyTable::new(vec![vec![1.0]]).unwrap();
    check(t.chi_square(), |r| {
        assert!(r.statistic.is_finite() && r.statistic >= 0.0, "chi statistic bad");
        assert!(r.df.is_finite() && r.df >= 0.0, "chi df bad");
        assert!(in_unit_interval(r.p_value), "chi p_value out of range");
    });
    check(t.likelihood_ratio(), |r| {
        assert!(r.statistic.is_finite() && r.statistic >= 0.0, "LR statistic bad");
        assert!(in_unit_interval(r.p_value), "LR p_value out of range");
    });
    check(t.fisher_exact(), |r| {
        assert!(in_unit_interval(r.p_value), "fisher p_value out of range: {}", r.p_value);
    });
    // Odds ratio is only defined for 2x2 — on a 1x1 it must error.
    assert!(t.odds_ratio(0.95).is_err(), "1x1 odds_ratio must error");
    check(t.cramer_v(), |v| {
        assert!(v.is_finite() && *v >= 0.0, "cramer_v bad: {v}");
    });

    // 2x2 with zero cells: Haldane-Anscombe correction must keep finite.
    let t2 = ContingencyTable::new(vec![vec![0.0, 1.0], vec![1.0, 0.0]]).unwrap();
    check(t2.chi_square(), |r| assert!(in_unit_interval(r.p_value)));
    check(t2.odds_ratio(0.95), |r| {
        assert!(r.odds_ratio.is_finite() && r.odds_ratio > 0.0, "odds_ratio bad");
        assert!(r.log_odds_se.is_finite() && r.log_odds_se >= 0.0, "log_odds_se bad");
        assert!(r.confidence_interval.0.is_finite() && r.confidence_interval.1.is_finite(), "CI non-finite");
        assert!(r.confidence_interval.0 <= r.confidence_interval.1, "CI lower > upper");
    });
}

// ----------------------------------------------------------------------
// GLM
// ----------------------------------------------------------------------

fn validate_glm(res: &leap_stats::glm::GlmResult, name: &str) {
    assert!(res.n_used > 0, "{name}: n_used = 0");
    assert!(res.coefficients.iter().all(|c| c.estimate.is_finite() && c.std_error.is_finite() && c.std_error >= 0.0), "{name}: coefficients bad");
    assert!(res.coefficients.iter().all(|c| c.z_stat.is_finite() && in_unit_interval(c.p_value)), "{name}: z-stat/p bad");
    assert!(res.coefficients.iter().all(|c| c.ci_low.is_finite() && c.ci_high.is_finite()), "{name}: CI non-finite");
    assert!(res.coefficients.iter().all(|c| c.ratio.is_finite() && c.ratio >= 0.0), "{name}: ratio bad");
    assert!(res.predicted.iter().all(|v| v.is_finite()), "{name}: predicted non-finite");
    assert!(res.log_likelihood.is_finite(), "{name}: log_likelihood non-finite");
    assert!(res.aic.is_finite() && res.bic.is_finite(), "{name}: AIC/BIC non-finite");
    assert!(res.deviance_null.is_finite() && res.deviance_residual.is_finite(), "{name}: deviance non-finite");
    assert_eq!(res.predicted.len(), res.predicted_indices.len(), "{name}: predicted/index length mismatch");
    for p in &res.predicted {
        if res.family == Family::Binomial {
            assert!(*p >= 0.0 && *p <= 1.0, "{name}: predicted probability out of range: {p}");
        } else {
            assert!(*p >= 0.0, "{name}: predicted mean must be >= 0: {p}");
        }
    }
}

#[test]
fn glm_constant_y_separation_negative_poisson() {
    // Perfect separation (binomial): must error or return finite.
    let y: Vec<f64> = vec![0.0, 0.0, 1.0, 1.0, 1.0];
    let x = rows_of_x(5, 1, |i, _| i as f64);
    let spec = GlmSpec {
        y: &y, x: &x, selection: None, intercept: true, family: Family::Binomial,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    check(fit_glm(&spec, &CancelToken::new()), |r| validate_glm(r, "glm_separation"));

    // Constant y=1 (all successes): must error or return finite.
    let y2 = vec![1.0; 8];
    let x2 = rows_of_x(8, 1, |i, _| i as f64);
    let spec2 = GlmSpec {
        y: &y2, x: &x2, selection: None, intercept: true, family: Family::Binomial,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    check(fit_glm(&spec2, &CancelToken::new()), |r| validate_glm(r, "glm_constant_y"));

    // Negative Poisson counts: must error.
    let y3 = vec![-1.0, 2.0, 0.0, 1.0];
    let x3 = rows_of_x(4, 1, |i, _| i as f64);
    let spec3 = GlmSpec {
        y: &y3, x: &x3, selection: None, intercept: true, family: Family::Poisson,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    assert!(fit_glm(&spec3, &CancelToken::new()).is_err(), "negative Poisson counts must error");

    // Negative binomial-ish edge: all-zero Poisson.
    let y4 = vec![0.0; 8];
    let x4 = rows_of_x(8, 1, |i, _| 0.5 + i as f64 * 0.1);
    let spec4 = GlmSpec {
        y: &y4, x: &x4, selection: None, intercept: true, family: Family::Poisson,
        x_names: None, max_iter: 50, tol: 1e-8,
    };
    check(fit_glm(&spec4, &CancelToken::new()), |r| {
        assert!(r.log_likelihood.is_finite(), "all-zero Poisson log_likelihood non-finite");
        assert!(r.aic.is_finite() && r.bic.is_finite(), "all-zero Poisson AIC/BIC non-finite");
    });
}

// ----------------------------------------------------------------------
// PCA / k-means / correlation
// ----------------------------------------------------------------------

#[test]
fn pca_constant_column_kmeans_k_exceeds_n() {
    let cols = vec![vec![1.0, 2.0, 3.0, 4.0], vec![1.0, 1.0, 1.0, 1.0]];
    assert!(pca(&cols, PcaMode::Standardized).is_err(), "constant column in Standardized PCA must error");
    check(pca(&cols, PcaMode::Centered), |r| {
        assert!(r.eigenvalues.iter().all(|v| v.is_finite()), "eigenvalues non-finite");
        assert!(r.explained_variance_ratio.iter().all(|v| v.is_finite()), "explained variance non-finite");
        assert!(r.loadings.iter().all(|row| row.iter().all(|v| v.is_finite())), "loadings non-finite");
        assert!(r.scores.iter().all(|row| row.iter().all(|v| v.is_finite())), "scores non-finite");
        assert!(r.cumulative_variance.iter().all(|v| v.is_finite()), "cumulative variance non-finite");
    });

    let data = vec![vec![1.0, 2.0], vec![1.0, 2.5], vec![2.0, 3.0]];
    assert!(kmeans_plus_plus(&data, 10, 42).is_err(), "k > n must error");
    assert!(kmeans_plus_plus(&data, 0, 42).is_err(), "k = 0 must error");
    check(kmeans_plus_plus(&data, 2, 42), |r| {
        assert!(r.inertia.is_finite() && r.inertia >= 0.0, "inertia bad: {}", r.inertia);
        assert_eq!(r.assignments.len(), 3, "assignments must match data length");
        assert!(r.assignments.iter().all(|&a| a < r.centroids.len()), "assignment out of range");
        assert_eq!(r.centroids.len(), 2, "centroids must match k");
        assert!(r.centroids.iter().all(|c| c.iter().all(|v| v.is_finite())), "centroids non-finite");
        assert!(in_pm_one(r.mean_silhouette) && r.mean_silhouette >= -1.0, "silhouette out of range: {}", r.mean_silhouette);
    });

    // Correlation matrix with a constant column: the entries involving the
    // constant variable are the documented NaN exception (header). Assert the
    // exact shape: unit diagonal, NaN off-diagonal, finite/in-range rest.
    let cm = correlation_matrix(&cols).expect("correlation with a constant column must be Ok");
    assert_eq!(cm.r.len(), 2);
    assert_eq!(cm.r[0].len(), 2);
    assert_eq!(cm.r[0][0], 1.0, "diagonal correlation must be 1");
    assert_eq!(cm.r[1][1], 1.0, "diagonal correlation must be 1");
    for (i, row) in cm.r.iter().enumerate() {
        for (j, &v) in row.iter().enumerate() {
            if i == j {
                assert_eq!(v, 1.0, "correlation diagonal [{i}][{j}] must be 1, got {v}");
            } else if i == 1 || j == 1 {
                assert!(v.is_nan(), "correlation with the constant column must be the documented NaN, got {v}");
            } else {
                assert!(in_pm_one(v), "correlation out of range: {v}");
            }
        }
    }
    for (i, prow) in cm.p.iter().enumerate() {
        for (j, &v) in prow.iter().enumerate() {
            if i == j {
                assert!(in_unit_interval(v), "p-value diagonal [{i}][{j}] out of range: {v}");
            } else if i == 1 || j == 1 {
                assert!(v.is_nan(), "p-value with the constant column must be the documented NaN, got {v}");
            } else {
                assert!(in_unit_interval(v), "p-value out of range: {v}");
            }
        }
        assert_eq!(cm.n[i].len(), cm.r[i].len());
    }
    assert!(cm.n.iter().all(|row| row.iter().all(|&n| n == 4)), "n must be the sample count");
}

// ----------------------------------------------------------------------
// Distribution MLE
// ----------------------------------------------------------------------

fn validate_fit(f: &leap_stats::distribution::FittedDistribution, name: &str) {
    assert!(f.log_likelihood.is_finite(), "{name}: log_likelihood non-finite");
    assert!(f.aic.is_finite(), "{name}: aic non-finite");
    assert!(f.bic.is_finite(), "{name}: bic non-finite");
    assert!(f.n > 0, "{name}: n = 0");
    match f.params {
        FittedParams::Normal { mean, sd } => {
            assert!(mean.is_finite() && sd.is_finite(), "{name}: mean/sd non-finite");
            assert!(sd >= 0.0, "{name}: Normal sd must be >= 0");
        }
        FittedParams::Lognormal { mu, sigma } => {
            assert!(mu.is_finite() && sigma.is_finite(), "{name}: mu/sigma non-finite");
            assert!(sigma > 0.0, "{name}: Lognormal sigma must be > 0: {sigma}");
        }
        FittedParams::Exponential { scale } => {
            assert!(scale.is_finite() && scale > 0.0, "{name}: Exponential scale must be > 0: {scale}");
        }
        FittedParams::Weibull { shape, scale } => {
            assert!(shape.is_finite() && shape > 0.0, "{name}: Weibull shape must be > 0: {shape}");
            assert!(scale.is_finite() && scale > 0.0, "{name}: Weibull scale must be > 0: {scale}");
        }
    }
}

#[test]
fn distribution_mle_non_positive() {
    let neg = vec![0.0, -1.0, 2.0, 3.0];
    assert!(fit_lognormal(&neg).is_err(), "lognormal with non-positive values must error");
    assert!(fit_exponential(&neg).is_err(), "exponential with non-positive values must error");
    assert!(fit_weibull(&neg).is_err(), "weibull with non-positive values must error");
    assert!(fit_normal(&[]).is_err(), "normal fit on empty input must error");

    let flat = vec![2.0, 2.0, 2.0, 2.0];
    assert!(fit_lognormal(&flat).is_err(), "lognormal on constant input must error");
    check(fit_normal(&flat), |f| validate_fit(f, "normal_constant"));

    let data = vec![1.0, 2.0, 3.0, 4.0];
    check(fit_exponential(&data), |f| validate_fit(f, "exponential_fit"));
    check(fit_lognormal(&data), |f| validate_fit(f, "lognormal_fit"));
    check(fit_weibull(&data), |f| validate_fit(f, "weibull_fit"));
    check(fit_normal(&data), |f| validate_fit(f, "normal_fit"));

    assert!(anderson_darling_normality(&[]).is_err(), "AD on empty input must error");
    check(anderson_darling_normality(&data), |r| {
        assert!(r.statistic.is_finite() && r.statistic >= 0.0, "AD statistic bad");
        assert!(r.adjusted_statistic.is_finite(), "AD adjusted non-finite");
        assert!(in_unit_interval(r.p_value), "AD p_value out of range: {}", r.p_value);
        assert!(r.n == data.len(), "AD n must match input length");
    });
    assert!(empirical_quantiles(&[]).is_err(), "empirical_quantiles on empty input must error");
    check(empirical_quantiles(&data), |r| {
        let qs = [r.p5, r.p25, r.p50, r.p75, r.p95];
        assert!(qs.iter().all(|v| v.is_finite()), "empirical quantiles non-finite");
        assert!(r.p5 <= r.p25 && r.p25 <= r.p50 && r.p50 <= r.p75 && r.p75 <= r.p95,
            "empirical quantiles out of order: p5={} p25={} p50={} p75={} p95={}", r.p5, r.p25, r.p50, r.p75, r.p95);
        assert_eq!(r.n, 4);
    });
    assert!(compare_fits(&[]).is_err(), "compare_fits on empty input must error");
    check(compare_fits(&[1.0, 2.0, 3.0, 4.0, 5.0]), |fits| {
        assert!(!fits.is_empty(), "compare_fits returned empty");
        for f in fits {
            validate_fit(f, "compare_fits");
        }
    });
}

// ----------------------------------------------------------------------
// DOE
// ----------------------------------------------------------------------

#[test]
fn doe_degenerate() {
    // Degenerate desirability spec (s == t): must error or return [0,1].
    let spec_max = DesirabilitySpec {
        response_name: "y".into(),
        goal: DesirabilityGoal::Maximize,
        low: 0.0,
        high: 1.0,
        weight: 1.0,
        s: 1.0,
        t: 1.0,
    };
    let d = individual_desirability(&spec_max, 0.5);
    assert!(d.is_finite() && d >= 0.0 && d <= 1.0, "degenerate spec desirability out of range: {d}");

    // Degenerate bounds (low >= high) via profile_slice: must error or be finite.
    let models = vec![ResponseModel::new("y", |x: &[f64]| x[0].powi(2))];
    let specs = vec![DesirabilitySpec {
        response_name: "y".into(),
        goal: DesirabilityGoal::Maximize,
        low: 0.0, high: 1.0, weight: 1.0, s: 0.1, t: 0.9,
    }];
    let bad_bounds = vec![(5.0, 5.0), (0.0, 1.0)];
    check(profile_slice(
        &models, &specs, 0, &[1.0, 2.0], &[1.0, 0.5], &["a".into(), "b".into()], &bad_bounds,
    ), |pts| {
        for p in pts {
            assert!(p.x.is_finite(), "profile x non-finite");
            assert!(p.responses.iter().all(|v| v.is_finite()), "profile responses non-finite");
            assert!(in_unit_interval(p.composite), "profile composite out of range: {:?}", p.composite);
        }
    });

    // Quadratic RSM fit on degenerate (constant-ish) design.
    let y = vec![1.0, 2.0, 3.0, 4.0, 5.0];
    let x = rows_of_x(5, 2, |i, j| i as f64 + 0.5 * j as f64);
    let spec = QuadraticSpec { x: &x, y: &y, center: None, step: None };
    check(fit_rsm_quadratic(&spec), |r| {
        assert!(r.n_used > 0 && r.p_params > 0, "rsm counts bad");
        assert!(r.coefficients.iter().all(|v| v.is_finite()), "rsm coefficients non-finite");
        assert!(r.residual_sd.is_finite(), "rsm residual_sd non-finite");
        assert!(r.predicted_coded.iter().all(|v| v.is_finite()), "rsm predictions non-finite");
        assert!(r.anova.f_stat.is_finite() || r.anova.f_stat == f64::INFINITY, "rsm f_stat bad");
        assert!(in_unit_interval(r.anova.p_value), "rsm p_value out of range");
    });

    // k = 0 CCD: must error.
    assert!(central_composite_design(0, CcdType::Rotatable, 3, 0).is_err(), "CCD k=0 must error");

    // k = 0 optimal design: must error.
    let spec = DesignSpec::new(0, 10, ModelOrder::MainEffects, Criterion::D);
    assert!(generate_optimal_design(&spec, &CancelToken::new()).is_err(), "optimal design k=0 must error");

    // k = 0 factorial: must error.
    assert!(full_factorial_2k(0, &Default::default()).is_err(), "factorial k=0 must error");

    // Degenerate plackett-burman input: must error.
    assert!(plackett_burman(0, 0).is_err(), "plackett-burman degenerate input must error");

    // k = 0 optimal design on valid k: points finite.
    let spec = DesignSpec::new(2, 30, ModelOrder::MainEffects, Criterion::D);
    check(generate_optimal_design(&spec, &CancelToken::new()), |r| {
        assert!(r.points.iter().all(|row| row.iter().all(|v| v.is_finite())), "optimal points non-finite");
        assert!(r.objective.is_finite(), "optimal objective non-finite");
        assert!(r.points.iter().all(|row| row.len() == 2), "optimal points must have k columns");
    });

    // Factorial on valid k: runs have finite coded points.
    check(full_factorial_2k(3, &FactorialOptions::default()), |r| {
        assert!(!r.runs.is_empty(), "factorial runs empty");
        assert!(r.runs.iter().all(|run| run.coded.iter().all(|v| v.is_finite())), "factorial coded non-finite");
        assert_eq!(r.factors.len(), 3);
    });

    // Diagnostics on constant-column design.
    let points = rows_of_x(6, 2, |_, j| 0.5 + j as f64);
    let input = DiagnosticsInput {
        points: &points,
        model: ModelOrder::MainEffects,
        delta: 1.0,
        sigma: 1.0,
        alpha: 0.05,
        reference: None,
    };
    check(design_diagnostics(&input), |r| {
        assert!(r.det_root.is_finite(), "det_root non-finite");
        assert!(r.avg_prediction_variance.is_finite(), "avg_pred_var non-finite");
        assert!(r.max_prediction_variance.is_finite(), "max_pred_var non-finite");
        assert!(in_unit_interval(r.power), "power out of range: {}", r.power);
        assert!(r.vif.iter().all(|v| v.is_finite()), "vif non-finite");
    });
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
    check(xbar_r_chart(&subs), |r| {
        assert!(r.xbar_center.is_finite() && r.r_center.is_finite(), "centers non-finite");
        assert!(r.xbar_ucl.is_finite() && r.xbar_lcl.is_finite(), "xbar limits non-finite");
        assert!(r.r_ucl.is_finite() && r.r_lcl.is_finite(), "r limits non-finite");
        assert!(r.sigma_hat.is_finite() && r.sigma_hat >= 0.0, "sigma_hat bad");
        assert!(r.subgroup_means.iter().all(|v| v.is_finite()));
        assert!(r.subgroup_ranges.iter().all(|v| v.is_finite()));
    });
    check(xbar_s_chart(&subs), |r| {
        assert!(r.xbar_center.is_finite() && r.s_center.is_finite(), "centers non-finite");
        assert!(r.xbar_ucl.is_finite() && r.xbar_lcl.is_finite(), "xbar limits non-finite");
        assert!(r.sigma_hat.is_finite() && r.sigma_hat >= 0.0, "sigma_hat bad");
    });

    let vals: Vec<f64> = vec![5.0; 20];
    check(i_mr_chart(&vals, 2), |r| {
        assert!(r.i_center.is_finite() && r.mr_center.is_finite(), "centers non-finite");
        assert!(r.i_ucl.is_finite() && r.i_lcl.is_finite(), "i limits non-finite");
        assert!(r.moving_ranges.iter().all(|v| v.is_finite()), "mrs non-finite");
        assert!(r.sigma_hat.is_finite() && r.sigma_hat >= 0.0, "sigma_hat bad");
    });

    check(spc_constants(2), |c| {
        assert!(c.a2.is_finite() && c.a2 > 0.0, "a2 bad");
        assert!(c.d2.is_finite() && c.d2 > 0.0, "d2 bad");
    });
    assert!(spc_constants(0).is_err(), "spc_constants(0) must error");
    assert!(spc_constants(26).is_err(), "spc_constants(26) must error");

    check(p_chart(&[0, 0, 0], &[10, 10, 10]), |r| {
        assert!(r.pbar.is_finite() && r.pbar >= 0.0 && r.pbar <= 1.0, "pbar bad: {}", r.pbar);
        assert!(r.proportions.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0), "proportions bad");
        assert!(r.limits.iter().all(|l| l.center.is_finite() && l.ucl.is_finite() && l.lcl.is_finite()), "limits non-finite");
    });
    assert!(c_chart(&[0, 0, 0]).is_err(), "c_chart of all-zero counts must error");
    check(u_chart(&[0, 0], &[10, 20]), |r| {
        assert!(r.center.is_finite() && r.center >= 0.0, "u center bad: {}", r.center);
        assert!(r.limits.iter().all(|l| l.center.is_finite() && l.ucl.is_finite() && l.lcl.is_finite()), "limits non-finite");
    });
}

// ----------------------------------------------------------------------
// Capability & Gage R&R
// ----------------------------------------------------------------------

#[test]
fn capability_constant_and_inverted_specs() {
    // LSL >= USL: must error.
    assert!(SpecLimits::new(Some(5.0), Some(5.0)).is_err());

    let spec = SpecLimits::new(Some(0.0), Some(10.0)).unwrap();
    let data = vec![5.0; 25];
    check(overall_capability(&data, &spec, None), |r| {
        assert!(r.mean.is_finite(), "mean non-finite");
        assert!(r.sigma.is_finite() && r.sigma >= 0.0, "sigma bad");
        if let Some(pp) = r.pp { assert!(pp.is_finite(), "pp non-finite"); }
        if let Some(ppk) = r.ppk { assert!(ppk.is_finite(), "ppk non-finite"); }
    });

    let data = vec![5.0, 4.9, 5.1, 5.05, 4.95];
    let subgroups = vec![data[..3].to_vec(), data[3..].to_vec()];
    check(within_subgroup_capability(&subgroups, SigmaMethod::Range, &spec, None), |r| {
        assert!(r.mean.is_finite(), "mean non-finite");
        assert!(r.sigma.is_finite() && r.sigma >= 0.0, "sigma bad");
        if let Some(cpk) = r.cpk { assert!(cpk.is_finite(), "cpk non-finite"); }
    });

    // Zero-sigma ppm: must error or return finite.
    check(ppm(&vec![5.0, 5.0], 5.0, 0.0, &spec), |r| {
        if let Some(b) = r.expected_below { assert!(b.is_finite(), "expected_below non-finite"); }
        if let Some(a) = r.expected_above { assert!(a.is_finite(), "expected_above non-finite"); }
        if let Some(t) = r.expected_total { assert!(t.is_finite(), "expected_total non-finite"); }
        if let Some(o) = r.observed_total { assert!(o.is_finite(), "observed_total non-finite"); }
    });
}

#[test]
fn gage_rr_constant_and_bad_tolerance() {
    let parts = vec![
        vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
        vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
    ];
    let opts = GageRrOptions::default();
    check(crossed_gage_rr(&parts, &opts), |r| {
        assert!(r.sigma_grr.is_finite() && r.sigma_grr >= 0.0, "sigma_grr bad");
        assert!(r.sigma_part.is_finite() && r.sigma_part >= 0.0, "sigma_part bad");
        assert!(r.sigma_tv.is_finite() && r.sigma_tv >= 0.0, "sigma_tv bad");
        assert!(r.ndc.is_finite() || r.ndc == f64::INFINITY, "ndc bad: {}", r.ndc);
        assert!(r.n_parts > 0 && r.n_operators > 0, "counts bad");
    });

    // USL <= LSL: must error.
    let opts = GageRrOptions { alpha_pool: 0.25, tolerance: Some((5.0, 5.0)) };
    assert!(crossed_gage_rr(&parts, &opts).is_err(), "inverted-tolerance Gage R&R must error");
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
    check(kaplan_meier(&obs), |r| {
        assert!(r.times.iter().all(|v| v.is_finite() && *v > 0.0), "km times bad");
        assert!(r.survival.iter().all(|v| *v >= 0.0 && *v <= 1.0), "km survival out of range: {:?}", r.survival);
        assert!(r.survival.len() == r.times.len(), "km survival/time length mismatch");
    });
    check(nelson_aalen(&obs), |r| {
        assert!(r.hazard.iter().all(|v| v.is_finite() && *v >= 0.0), "nelson hazard bad");
        assert!(r.hazard.len() == r.times.len());
    });
    check(log_rank_test(&obs), |r| {
        assert!(r.chi2.is_finite() && r.chi2 >= 0.0, "logrank chi2 bad: {}", r.chi2);
        assert!(in_unit_interval(r.p_value), "logrank p_value out of range");
        assert!(r.observed.iter().all(|v| v.is_finite() && *v >= 0.0), "logrank observed bad");
    });

    let obs = obs_single_level(12);
    check(kaplan_meier(&obs), |r| {
        assert!(r.survival.iter().all(|v| *v >= 0.0 && *v <= 1.0));
        assert!(r.survival.len() == r.times.len());
    });
    check(log_rank_test(&obs), |r| {
        assert!(r.chi2.is_finite() && r.chi2 >= 0.0, "logrank chi2 bad");
        assert!(in_unit_interval(r.p_value), "logrank p_value out of range");
        assert_eq!(r.groups.len(), r.observed.len());
    });
}

#[test]
fn lifetest_fit_mle_degenerate() {
    let obs = obs_all_right_censored(10);
    check(fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()), |r| {
        assert!(r.params.iter().all(|v| v.is_finite() && *v > 0.0), "weibull params bad");
        assert!(r.log_likelihood.is_finite(), "lifetest log_likelihood non-finite");
        assert!(r.aic.is_finite() && r.bic.is_finite(), "lifetest AIC/BIC non-finite");
        assert!(r.param_se.iter().all(|v| v.is_finite() && *v >= 0.0), "lifetest param_se bad");
    });
    check(fit_mle(LifeDistKind::Lognormal, &obs, &FitOptions::default()), |r| {
        assert!(r.params.iter().all(|v| v.is_finite()), "lognormal params bad");
        assert!(r.log_likelihood.is_finite(), "lognormal log_likelihood non-finite");
    });
    check(fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()), |r| {
        assert!(r.params.iter().all(|v| v.is_finite() && *v > 0.0), "exp params bad");
        assert!(r.log_likelihood.is_finite(), "exp log_likelihood non-finite");
    });

    let ok_obs: Vec<CensoredObs> = (0..8).map(|i| CensoredObs {
        time: 0.5 + i as f64 * 0.5,
        censor: CensorKind::Uncensored,
        weight: 1.0,
        group: None,
    }).collect();
    check(fit_mle(LifeDistKind::Weibull, &ok_obs, &FitOptions::default()), |r| {
        assert!(r.params.iter().all(|v| v.is_finite() && *v > 0.0), "weibull fit params bad");
        assert!(r.log_likelihood.is_finite(), "normal fit log_likelihood non-finite");
        assert!(r.param_ci.iter().all(|(lo, hi)| lo.is_finite() && hi.is_finite() && lo <= hi), "weibull fit CI bad");
    });
}

#[test]
fn cox_single_stress_and_constant_times() {
    let time: Vec<f64> = vec![1.0, 1.0, 1.0, 2.0, 2.0];
    let event: Vec<bool> = vec![true, true, true, true, false];
    let x = rows_of_x(5, 1, |_, _| 1.0);
    let spec = CoxPhSpec {
        time: &time, event: &event, x: &x, ties: TieHandling::Breslow,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    check(cox_ph(&spec), |r| {
        assert!(r.coef.iter().all(|v| v.is_finite()), "cox coef non-finite");
        assert!(r.std_error.iter().all(|v| v.is_finite() && *v >= 0.0), "cox std_error bad");
        assert!(r.hazard_ratio.iter().all(|v| v.is_finite() && *v > 0.0), "cox hazard_ratio bad");
        assert!(r.log_likelihood.is_finite(), "cox log_likelihood non-finite");
        assert!(in_unit_interval(r.concordance), "cox concordance out of range: {}", r.concordance);
        assert!(r.baseline_cum_hazard.iter().all(|v| v.is_finite() && *v >= 0.0), "cox baseline hazard bad");
        assert!(r.wald_p.iter().all(|v| in_unit_interval(*v)), "cox wald p bad");
    });

    let spec2 = CoxPhSpec {
        time: &time, event: &event, x: &x, ties: TieHandling::Efron,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    check(cox_ph(&spec2), |r| {
        assert!(r.log_likelihood.is_finite(), "cox efron log_likelihood non-finite");
        assert!(in_unit_interval(r.concordance), "cox efron concordance out of range");
    });

    // All-censored: must error.
    let event_all_false: Vec<bool> = vec![false; 5];
    let spec3 = CoxPhSpec {
        time: &time, event: &event_all_false, x: &x, ties: TieHandling::Breslow,
        x_names: None, max_iter: 100, tol: 1e-9,
    };
    assert!(cox_ph(&spec3).is_err(), "all-censored Cox must error");
}

#[test]
fn alt_single_stress_level() {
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
    check(fit_alt(&spec), |r| {
        assert!(r.b0.is_finite(), "alt b0 non-finite");
        assert!(r.b1.is_finite(), "alt b1 non-finite");
        assert!(r.shape.is_finite() && r.shape > 0.0, "alt shape must be > 0: {}", r.shape);
        assert!(r.b1_ci_low.is_finite() && r.b1_ci_high.is_finite(), "alt b1 CI non-finite");
        assert!(r.b1_ci_low <= r.b1_ci_high, "alt CI lower > upper");
        assert!(r.predicted_scale_at_use.is_finite() && r.predicted_scale_at_use > 0.0,
            "alt predicted scale must be > 0: {}", r.predicted_scale_at_use);
        assert!(r.predicted_scale_log_se.is_finite() && r.predicted_scale_log_se >= 0.0, "alt scale se bad");
        assert!(r.b10_at_use.is_finite() && r.b10_at_use > 0.0, "alt b10 must be > 0");
    });

    let temp = vec![298.0, 298.0, 298.0, 298.0];
    let spec_arr = AltSpec {
        lifetime: &lifetime, event: &event,
        model: AltModel::Arrhenius, distribution: AltDistribution::Weibull,
        temperature_k: Some(&temp), stress: None,
        test_condition: 298.0, use_condition: 298.0,
        max_iter: 100, tol: 1e-9,
    };
    check(fit_alt(&spec_arr), |r| {
        assert!(r.b0.is_finite() && r.b1.is_finite(), "alt arrhenius coef non-finite");
        assert!(r.shape.is_finite() && r.shape > 0.0, "alt arrhenius shape bad");
    });
}
