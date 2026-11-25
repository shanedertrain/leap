//! One-way ANOVA (GPL-3.0-or-later).
//!
//! Computes group summaries (counts/means/sample SDs) and a one-way ANOVA
//! table (between/within SS/df/MS, F-statistic, p-value, R^2, residual SD)
//! over groups of observations.
//!
//! Numerical conventions:
//! - All sums of squares use two-pass centered computation (first pass for
//!   means, second pass for squared deviations) for stability.
//! - Least-squares (ANOVA) df: k - 1 between, n - k within.
//! - Sample SD (ddof = 1) for group SDs and residual SD (sqrt of within MS).
//! - p-value is the right-tail survival function of the Fisher-Snedecor
//!   (F) distribution under H0: all group means equal.
//!
//! Edge cases:
//! - Constant data (zero total variance) yields F = 0, p = 1, R^2 = 0,
//!   residual SD = 0 (no evidence of between-group differences).
//! - Within-group variance of exactly zero but nonzero between-group spread
//!   yields F = +inf and p = 0.

use leap_core::{AnovaResult, LeapError};
use statrs::distribution::{ContinuousCDF, FisherSnedecor};

/// Per-group summary statistics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupSummary {
    /// Number of observations in the group.
    pub n: usize,
    /// Sample mean.
    pub mean: f64,
    /// Sample SD (ddof = 1); `f64::NAN` when `n < 2`.
    pub sd: f64,
}

/// Compute per-group counts/means/SDs.
pub fn group_summaries(groups: &[Vec<f64>]) -> Result<Vec<GroupSummary>, LeapError> {
    if groups.is_empty() {
        return Err(LeapError::InvalidInput("at least one group is required".into()));
    }
    let mut out = Vec::with_capacity(groups.len());
    for (i, g) in groups.iter().enumerate() {
        validate_group(i, g)?;
        let n = g.len();
        let mean = g.iter().sum::<f64>() / n as f64;
        let sd = if n >= 2 {
            let ss = g.iter().map(|&v| (v - mean).powi(2)).sum::<f64>();
            (ss / (n - 1) as f64).sqrt()
        } else {
            f64::NAN
        };
        out.push(GroupSummary { n, mean, sd });
    }
    Ok(out)
}

/// Run one-way ANOVA over `groups`.
///
/// Errors:
/// - `LeapError::InvalidInput` if fewer than 2 groups or any group is empty /
///   contains non-finite values.
/// - `LeapError::InsufficientData` if there are no within-group degrees of
///   freedom (n - k <= 0, i.e. every group has exactly one observation).
pub fn one_way_anova(groups: &[Vec<f64>]) -> Result<AnovaResult, LeapError> {
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput(format!(
            "one-way ANOVA requires at least 2 groups, got {}",
            groups.len()
        )));
    }
    for (i, g) in groups.iter().enumerate() {
        validate_group(i, g)?;
    }

    let k = groups.len();
    let n: usize = groups.iter().map(|g| g.len()).sum();
    let df_between = k as i64 - 1;
    let df_within = n as i64 - k as i64;
    if df_within <= 0 {
        return Err(LeapError::InsufficientData(format!(
            "no within-group degrees of freedom (n={n}, k={k})"
        )));
    }

    // First pass: grand mean.
    let grand = groups
        .iter()
        .flat_map(|g| g.iter())
        .sum::<f64>()
        / n as f64;

    // Second pass: group means, then centered SS.
    let mut group_means = Vec::with_capacity(k);
    let mut ss_between = 0.0;
    let mut ss_within = 0.0;
    for g in groups {
        let m = g.len() as f64;
        let gm = g.iter().sum::<f64>() / m;
        ss_between += m * (gm - grand).powi(2);
        for &v in g {
            ss_within += (v - gm).powi(2);
        }
        group_means.push(gm);
    }

    let total_ss: f64 = groups
        .iter()
        .flat_map(|g| g.iter())
        .map(|&v| (v - grand).powi(2))
        .sum();

    let ms_between = ss_between / df_between as f64;
    let ms_within = ss_within / df_within as f64;

    let (f_stat, p_value) = if ms_within == 0.0 {
        if ms_between == 0.0 {
            // Zero variance everywhere: no difference to detect.
            (0.0, 1.0)
        } else {
            // Zero within-group variance with between-group spread:
            // F is infinite, p is effectively zero.
            (f64::INFINITY, 0.0)
        }
    } else {
        let f = ms_between / ms_within;
        let dist = FisherSnedecor::new(df_between as f64, df_within as f64)
            .expect("degrees of freedom are positive");
        let p = dist.sf(f);
        (f, p)
    };

    let r_squared = if total_ss > 0.0 { ss_between / total_ss } else { 0.0 };
    let residual_sd = ms_within.max(0.0).sqrt();

    Ok(AnovaResult {
        k,
        groups: groups.to_vec(),
        df_between,
        df_within,
        ss_between,
        ss_within,
        ms_between,
        ms_within,
        f_stat,
        p_value,
        r_squared,
        residual_sd,
    })
}

fn validate_group(i: usize, g: &[f64]) -> Result<(), LeapError> {
    if g.is_empty() {
        return Err(LeapError::InvalidInput(format!("group {i} is empty")));
    }
    if let Some(v) = g.iter().find(|v| !v.is_finite()) {
        return Err(LeapError::InvalidInput(format!(
            "group {i} contains non-finite value {v}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(values: &[&[f64]]) -> Vec<Vec<f64>> {
        values.iter().map(|v| v.to_vec()).collect()
    }

    #[test]
    fn balanced_groups() {
        // Two groups of 4: means 2.0 and 5.0.
        let g = groups(&[&[1.0, 2.0, 3.0, 4.0], &[4.0, 5.0, 6.0, 7.0]]);
        let res = one_way_anova(&g).unwrap();
        assert_eq!(res.k, 2);
        assert_eq!(res.df_between, 1);
        assert_eq!(res.df_within, 6);
        // Within SS: group1 + group2
        let w1: f64 = [1.0f64, 2.0, 3.0, 4.0].iter().map(|&v| (v - 2.5).powi(2)).sum();
        let w2: f64 = [4.0f64, 5.0, 6.0, 7.0].iter().map(|&v| (v - 5.5).powi(2)).sum();
        assert!((res.ss_within - (w1 + w2)).abs() < 1e-12);
        let grand = 4.0f64;
        let expected_b = 4.0 * (2.5 - grand).powi(2) + 4.0 * (5.5 - grand).powi(2);
        assert!((res.ss_between - expected_b).abs() < 1e-12);
        assert!((res.ms_between - res.ss_between).abs() < 1e-12);
        assert!((res.ms_within - res.ss_within / 6.0).abs() < 1e-12);
        assert!((res.f_stat - res.ms_between / res.ms_within).abs() < 1e-12);
        // p-value in [0, 1] and consistent with F.
        assert!(res.p_value >= 0.0 && res.p_value <= 1.0);
        assert!(res.r_squared > 0.0 && res.r_squared <= 1.0);
        assert!((res.residual_sd - res.ms_within.sqrt()).abs() < 1e-12);
        assert_eq!(res.total_n(), 8);
    }

    #[test]
    fn unbalanced_groups() {
        let g = groups(&[&[1.0, 2.0, 3.0], &[2.0, 3.0], &[10.0, 11.0, 12.0, 13.0, 14.0]]);
        let res = one_way_anova(&g).unwrap();
        assert_eq!(res.k, 3);
        assert_eq!(res.df_between, 2);
        assert_eq!(res.df_within, 7);
        assert!(res.ss_between > 0.0);
        assert!(res.ss_within > 0.0);
        assert!(res.ms_between > 0.0 && res.ms_within > 0.0);
        assert!((res.r_squared - res.ss_between / (res.ss_between + res.ss_within)).abs() < 1e-12);
        assert!((res.residual_sd - res.ms_within.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn constant_within_group() {
        // Within-group variance zero, between-group spread present:
        // F = +inf, p = 0.
        let g = groups(&[&[1.0, 1.0], &[5.0, 5.0, 5.0]]);
        let res = one_way_anova(&g).unwrap();
        assert_eq!(res.ss_within, 0.0);
        assert!(res.ss_between > 0.0);
        assert_eq!(res.f_stat, f64::INFINITY);
        assert_eq!(res.p_value, 0.0);
        assert!(res.r_squared > 0.0 && res.r_squared <= 1.0);
        assert_eq!(res.residual_sd, 0.0);
    }

    #[test]
    fn all_constant_zero_variance() {
        // Everything equal: F = 0, p = 1, R^2 = 0.
        let g = groups(&[&[3.0, 3.0], &[3.0, 3.0, 3.0]]);
        let res = one_way_anova(&g).unwrap();
        assert_eq!(res.f_stat, 0.0);
        assert_eq!(res.p_value, 1.0);
        assert_eq!(res.r_squared, 0.0);
        assert_eq!(res.residual_sd, 0.0);
    }

    #[test]
    fn fewer_than_two_groups_errors() {
        let err = one_way_anova(&[vec![1.0, 2.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        let err = one_way_anova(&[]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }

    #[test]
    fn empty_group_errors() {
        let err = one_way_anova(&[vec![1.0, 2.0], vec![], vec![3.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }

    #[test]
    fn non_finite_value_errors() {
        let err = one_way_anova(&[vec![1.0, f64::NAN], vec![2.0, 3.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        let err = one_way_anova(&[vec![1.0, f64::INFINITY], vec![2.0, 3.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }

    #[test]
    fn single_observation_per_group_errors() {
        let err = one_way_anova(&[vec![1.0], vec![2.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InsufficientData(_)));
    }

    #[test]
    fn group_summaries_counts_means_sds() {
        let g = groups(&[&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0], &[1.0, 1.0]]);
        let s = group_summaries(&g).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].n, 8);
        assert!((s[0].mean - 5.0).abs() < 1e-12);
        assert!((s[0].sd - 2.138).abs() < 0.01);
        assert_eq!(s[1].n, 2);
        assert_eq!(s[1].mean, 1.0);
        assert_eq!(s[1].sd, 0.0);
        // Single observation: mean defined, sd is NaN.
        let s = group_summaries(&groups(&[&[2.0]])).unwrap();
        assert_eq!(s[0].n, 1);
        assert_eq!(s[0].mean, 2.0);
        assert!(s[0].sd.is_nan());
    }

    #[test]
    fn anova_matches_hand_computed_balanced_mean_known_answer() {
        // Classic balanced example from textbooks.
        let g = groups(&[
            &[4.0, 5.0, 6.0],
            &[7.0, 8.0, 9.0],
        ]);
        let res = one_way_anova(&g).unwrap();
        // grand = 6.5; between SS = 3*(5-6.5)^2 + 3*(8-6.5)^2 = 6.75 + 6.75 = 13.5
        assert!((res.ss_between - 13.5).abs() < 1e-12);
        // within SS = 2*(1.0^2 + 0.0^2 + 1.0^2) = 4.0
        assert!((res.ss_within - 4.0).abs() < 1e-12);
        assert_eq!(res.df_between, 1);
        assert_eq!(res.df_within, 4);
        assert!((res.ms_between - 13.5).abs() < 1e-12);
        assert!((res.ms_within - 1.0).abs() < 1e-12);
        assert!((res.f_stat - 13.5).abs() < 1e-12);
        assert!((res.r_squared - 13.5 / 17.5).abs() < 1e-12);
        // p-value for F=18, df 1,4: small but nonzero.
        assert!(res.p_value > 0.0 && res.p_value < 0.05);
    }
}
