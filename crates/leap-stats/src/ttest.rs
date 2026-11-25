//! Exact t-tests (GPL-3.0-or-later).
//!
//! Three tests computed via `statrs::distribution::StudentsT`:
//! - `one_sample_ttest`: tests mean against a hypothesized `mu0`.
//! - `two_sample_ttest`: tests difference of means, either pooled Student-t
//!   (equal variance) or Welch–Satterthwaite (unequal variance).
//! - `paired_ttest`: tests the mean of paired differences (missing pairs dropped).
//!
//! Conventions:
//! - Missing cells (`None`) are excluded from every statistic but counted as
//!   missing; non-null count = total - missing. Paired test requires equal-length
//!   slices; a pair is dropped when either side is missing.
//! - Sample variance uses ddof = 1; sample SD = sqrt(variance). Fewer than 2
//!   non-null observations is `LeapError::InsufficientData`.
//! - Cohen's d uses the relevant sample SD (pooled SD for two-sample, SD of
//!   differences for one-sample/paired). Hedges' g applies the small-sample
//!   correction factor J = 1 - 3 / (4*df - 1).
//! - Two-sided p-value = 2 * min(cdf(t), 1 - cdf(t)); Greater (H1: >/greater):
//!   p = 1 - cdf(t); Less: p = cdf(t).
//! - Confidence interval is on the difference-of-means (or mean-difference)
//!   scale. Two-sided: diff ± t(1 - alpha/2, df) * SE. One-sided: Greater gives
//!   a lower bound diff - t(1 - alpha, df) * SE (upper None); Less gives an
//!   upper bound diff + t(1 - alpha, df) * SE (lower None).

use leap_core::LeapError;
use statrs::distribution::{ContinuousCDF, StudentsT};

/// Alternative hypothesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alternative {
    /// Two-sided (default, two-tailed).
    TwoSided,
    /// H1: mean difference > 0 (e.g. mean_a > mean_b, mean > mu0).
    Greater,
    /// H1: mean difference < 0.
    Less,
}

/// Result of one of the three t-tests.
///
/// `mean_difference` is the estimated difference: mean - mu0 (one-sample),
/// mean_a - mean_b (two-sample), mean of paired differences (paired).
#[derive(Debug, Clone, PartialEq)]
pub struct TTestResult {
    pub mean_difference: f64,
    /// Standard error of the mean difference.
    pub se: f64,
    pub t: f64,
    /// Degrees of freedom (None if not computable, e.g. zero variance).
    pub df: Option<f64>,
    /// p-value under the stated alternative.
    pub p_value: f64,
    /// CI lower bound (None for One-sided/`Less` one-sided upper-bound-only).
    pub ci_low: Option<f64>,
    /// CI upper bound (None for `Greater` one-sided).
    pub ci_high: Option<f64>,
    /// Cohen's d.
    pub cohens_d: Option<f64>,
    /// Hedges' g (small-sample-corrected Cohen's d).
    pub hedges_g: Option<f64>,
    /// Number of non-null observations (paired: number of complete pairs).
    pub n: usize,
    /// Number of excluded/missing observations (paired: pairs dropped).
    pub n_missing: usize,
}

fn validate_inputs(data: &[Option<f64>], alpha: f64) -> Result<(), LeapError> {
    if !(0.0 < alpha && alpha < 1.0) {
        return Err(LeapError::InvalidInput(format!("alpha must be in (0, 1), got {alpha}")));
    }
    for v in data {
        if let Some(x) = v {
            if !x.is_finite() {
                return Err(LeapError::InvalidInput("values must be finite".into()));
            }
        }
    }
    Ok(())
}

fn non_null(data: &[Option<f64>]) -> Vec<f64> {
    data.iter().flatten().copied().filter(|x| x.is_finite()).collect()
}

fn mean_sd(values: &[f64]) -> (f64, f64) {
    let n = values.len();
    let mean = values.iter().sum::<f64>() / n as f64;
    let var = if n >= 2 {
        values.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n - 1) as f64
    } else {
        0.0
    };
    (mean, var.sqrt())
}

fn t_distribution(df: f64) -> Result<StudentsT, LeapError> {
    StudentsT::new(0.0, 1.0, df)
        .map_err(|e| LeapError::Numerical(format!("invalid t distribution df={df}: {e}")))
}

fn p_value(dist: &StudentsT, t: f64, alternative: Alternative) -> f64 {
    let cdf = dist.cdf(t);
    match alternative {
        Alternative::TwoSided => (2.0 * cdf.min(1.0 - cdf)).min(1.0),
        Alternative::Greater => (1.0 - cdf).max(0.0).min(1.0),
        Alternative::Less => cdf.max(0.0).min(1.0),
    }
}

fn quantile(dist: &StudentsT, p: f64) -> f64 {
    dist.inverse_cdf(p)
}

/// One-sample t-test: H0: mean == mu0.
///
/// Errors: `InsufficientData` when fewer than 2 non-null observations;
/// `InvalidInput` for non-finite values or alpha outside (0, 1).
pub fn one_sample_ttest(
    data: &[Option<f64>],
    mu0: f64,
    alpha: f64,
    alternative: Alternative,
) -> Result<TTestResult, LeapError> {
    validate_inputs(data, alpha)?;
    if !mu0.is_finite() {
        return Err(LeapError::InvalidInput("mu0 must be finite".into()));
    }
    let values = non_null(data);
    let n = values.len();
    let n_missing = data.len() - n;
    if n < 2 {
        return Err(LeapError::InsufficientData(format!(
            "one-sample t-test needs >= 2 non-null observations, got {n}"
        )));
    }
    let (mean, sd) = mean_sd(&values);
    let df = n as f64 - 1.0;
    let se = sd / (n as f64).sqrt();
    let diff = mean - mu0;
    if se == 0.0 {
        return Err(LeapError::InsufficientData("zero standard error".into()));
    }
    let t = diff / se;
    let dist = t_distribution(df)?;
    let p = p_value(&dist, t, alternative);
    let ci_half = match alternative {
        Alternative::TwoSided => Some(quantile(&dist, 1.0 - alpha / 2.0) * se),
        Alternative::Greater => Some(quantile(&dist, 1.0 - alpha) * se),
        Alternative::Less => Some(quantile(&dist, 1.0 - alpha) * se),
    };
    let (ci_low, ci_high) = match alternative {
        Alternative::TwoSided => (Some(diff - ci_half.unwrap()), Some(diff + ci_half.unwrap())),
        Alternative::Greater => (Some(diff - ci_half.unwrap()), None),
        Alternative::Less => (None, Some(diff + ci_half.unwrap())),
    };
    let cohens_d = diff / sd;
    let hedges_g = cohens_d * (1.0 - 3.0 / (4.0 * df - 1.0));
    Ok(TTestResult {
        mean_difference: diff,
        se,
        t,
        df: Some(df),
        p_value: p,
        ci_low,
        ci_high,
        cohens_d: Some(cohens_d),
        hedges_g: Some(hedges_g),
        n,
        n_missing,
    })
}

/// Two-sample t-test: H0: mean_a == mean_b.
///
/// `equal_var: true` → pooled Student-t (equal variances). Otherwise →
/// Welch–Satterthwaite df. Cohen's d uses the pooled SD in both cases.
///
/// Errors: `InsufficientData` when either sample has < 2 non-null observations;
/// `InvalidInput` for non-finite values or alpha outside (0, 1).
pub fn two_sample_ttest(
    a: &[Option<f64>],
    b: &[Option<f64>],
    equal_var: bool,
    alpha: f64,
    alternative: Alternative,
) -> Result<TTestResult, LeapError> {
    validate_inputs(a, alpha)?;
    validate_inputs(b, alpha)?;
    let va = non_null(a);
    let vb = non_null(b);
    let n1 = va.len();
    let n2 = vb.len();
    if n1 < 2 || n2 < 2 {
        return Err(LeapError::InsufficientData(format!(
            "two-sample t-test needs >= 2 non-null observations per sample, got {n1} and {n2}"
        )));
    }
    let (mean_a, sd_a) = mean_sd(&va);
    let (mean_b, sd_b) = mean_sd(&vb);
    let var_a = sd_a * sd_a;
    let var_b = sd_b * sd_b;
    let diff = mean_a - mean_b;

    let (df, se) = if equal_var {
        let pooled_var = (var_a * (n1 - 1) as f64 + var_b * (n2 - 1) as f64)
            / (n1 + n2 - 2) as f64;
        let df = (n1 + n2 - 2) as f64;
        let se = (pooled_var * (1.0 / n1 as f64 + 1.0 / n2 as f64)).sqrt();
        (df, se)
    } else {
        let se = (var_a / n1 as f64 + var_b / n2 as f64).sqrt();
        let df_num = (var_a / n1 as f64 + var_b / n2 as f64).powi(2);
        let df_den = if n1 >= 2 && var_a > 0.0 {
            (var_a / n1 as f64).powi(2) / (n1 - 1) as f64
        } else {
            0.0
        } + if n2 >= 2 && var_b > 0.0 {
            (var_b / n2 as f64).powi(2) / (n2 - 1) as f64
        } else {
            0.0
        };
        let df = if df_den > 0.0 { df_num / df_den } else { f64::NAN };
        (df, se)
    };

    if se == 0.0 {
        return Err(LeapError::InsufficientData("zero standard error".into()));
    }
    if !df.is_finite() || df <= 0.0 {
        return Err(LeapError::Numerical(format!(
            "non-positive Welch df ({df}) — check that variances are nonzero"
        )));
    }

    let t = diff / se;
    let dist = t_distribution(df)?;
    let p = p_value(&dist, t, alternative);
    let ci_half = match alternative {
        Alternative::TwoSided => Some(quantile(&dist, 1.0 - alpha / 2.0) * se),
        Alternative::Greater => Some(quantile(&dist, 1.0 - alpha) * se),
        Alternative::Less => Some(quantile(&dist, 1.0 - alpha) * se),
    };
    let (ci_low, ci_high) = match alternative {
        Alternative::TwoSided => (Some(diff - ci_half.unwrap()), Some(diff + ci_half.unwrap())),
        Alternative::Greater => (Some(diff - ci_half.unwrap()), None),
        Alternative::Less => (None, Some(diff + ci_half.unwrap())),
    };

    // Pooled SD for Cohen's d (both pooled and Welch branches).
    let pooled_sd = ((var_a * (n1 - 1) as f64 + var_b * (n2 - 1) as f64)
        / (n1 + n2 - 2) as f64)
    .sqrt();
    let cohens_d = if pooled_sd > 0.0 { Some(diff / pooled_sd) } else { None };
    let hedges_g = cohens_d
        .map(|d| d * (1.0 - 3.0 / (4.0 * df - 1.0)));
    Ok(TTestResult {
        mean_difference: diff,
        se,
        t,
        df: Some(df),
        p_value: p,
        ci_low,
        ci_high,
        cohens_d,
        hedges_g,
        n: n1 + n2,
        n_missing: (a.len() - n1) + (b.len() - n2),
    })
}

/// Paired t-test: H0: mean(a - b) == 0.
///
/// Requires `a` and `b` of equal length. Pairs where either side is missing
/// are dropped (counted as missing).
///
/// Errors: `InsufficientData` when fewer than 2 complete pairs;
/// `InvalidInput` for non-finite values, alpha outside (0, 1), or mismatched
/// slice lengths.
pub fn paired_ttest(
    a: &[Option<f64>],
    b: &[Option<f64>],
    alpha: f64,
    alternative: Alternative,
) -> Result<TTestResult, LeapError> {
    validate_inputs(a, alpha)?;
    validate_inputs(b, alpha)?;
    if a.len() != b.len() {
        return Err(LeapError::InvalidInput(format!(
            "paired inputs must have equal length, got {} and {}",
            a.len(),
            b.len()
        )));
    }
    let mut diffs = Vec::with_capacity(a.len());
    let mut n_missing = 0usize;
    for (x, y) in a.iter().zip(b.iter()) {
        match (x, y) {
            (Some(x), Some(y)) => diffs.push(x - y),
            _ => n_missing += 1,
        }
    }
    let n = diffs.len();
    if n < 2 {
        return Err(LeapError::InsufficientData(format!(
            "paired t-test needs >= 2 complete pairs, got {n}"
        )));
    }
    let (mean, sd) = mean_sd(&diffs);
    let df = n as f64 - 1.0;
    let se = sd / (n as f64).sqrt();
    if se == 0.0 {
        return Err(LeapError::InsufficientData("zero standard error".into()));
    }
    let t = mean / se;
    let dist = t_distribution(df)?;
    let p = p_value(&dist, t, alternative);
    let ci_half = match alternative {
        Alternative::TwoSided => Some(quantile(&dist, 1.0 - alpha / 2.0) * se),
        Alternative::Greater => Some(quantile(&dist, 1.0 - alpha) * se),
        Alternative::Less => Some(quantile(&dist, 1.0 - alpha) * se),
    };
    let (ci_low, ci_high) = match alternative {
        Alternative::TwoSided => (Some(mean - ci_half.unwrap()), Some(mean + ci_half.unwrap())),
        Alternative::Greater => (Some(mean - ci_half.unwrap()), None),
        Alternative::Less => (None, Some(mean + ci_half.unwrap())),
    };
    let cohens_d = mean / sd;
    let hedges_g = cohens_d * (1.0 - 3.0 / (4.0 * df - 1.0));
    Ok(TTestResult {
        mean_difference: mean,
        se,
        t,
        df: Some(df),
        p_value: p,
        ci_low,
        ci_high,
        cohens_d: Some(cohens_d),
        hedges_g: Some(hedges_g),
        n,
        n_missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(v: &[f64]) -> Vec<Option<f64>> {
        v.iter().map(|&x| Some(x)).collect()
    }

    // ---------- one-sample ----------

    #[test]
    fn one_sample_reference() {
        // sum=40, mean=5.0, sd=sqrt(32/7), mu0=3.0
        let data = vals(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
        let res = one_sample_ttest(&data, 3.0, 0.05, Alternative::TwoSided).unwrap();
        assert_eq!(res.n, 8);
        assert_eq!(res.n_missing, 0);
        assert!((res.mean_difference - 2.0).abs() < 1e-15);
        let sd = (32.0f64 / 7.0).sqrt();
        let se = sd / 8.0f64.sqrt();
        assert!((res.se - se).abs() < 1e-12);
        assert!((res.t - 2.0 / se).abs() < 1e-12);
        assert_eq!(res.df, Some(7.0));
        // CI anchored on known t_{0.975,7} = 2.3646 (standard table value)
        let t_half = 2.3646;
        let lo = 2.0 - t_half * se;
        let hi = 2.0 + t_half * se;
        assert!((res.ci_low.unwrap() - lo).abs() < 1e-3);
        assert!((res.ci_high.unwrap() - hi).abs() < 1e-3);
        // p matches the same distribution for the same t
        let dist = StudentsT::new(0.0, 1.0, 7.0).unwrap();
        let expected_p = 2.0 * dist.cdf(res.t).min(1.0 - dist.cdf(res.t));
        assert!((res.p_value - expected_p).abs() < 1e-12);
        // Cohen's d = 2 / sd; Hedges' g = d * (1 - 3/(4*7-1))
        let d = 2.0 / sd;
        assert!((res.cohens_d.unwrap() - d).abs() < 1e-12);
        let g = d * (1.0 - 3.0 / (4.0 * 7.0 - 1.0));
        assert!((res.hedges_g.unwrap() - g).abs() < 1e-12);
    }

    #[test]
    fn one_sample_missing_and_one_sided() {
        let data = vec![Some(1.0), None, Some(2.0), Some(3.0), None, Some(2.5)];
        let res = one_sample_ttest(&data, 1.5, 0.05, Alternative::Greater).unwrap();
        assert_eq!(res.n, 4);
        assert_eq!(res.n_missing, 2);
        assert!(res.ci_low.is_some());
        assert!(res.ci_high.is_none());
        // One-sided p = 1 - cdf(t)
        let dist = StudentsT::new(0.0, 1.0, res.df.unwrap()).unwrap();
        let expected = 1.0 - dist.cdf(res.t);
        assert!((res.p_value - expected).abs() < 1e-12);
        assert!(res.p_value >= 0.0 && res.p_value <= 0.5);
    }

    #[test]
    fn one_sample_insufficient_data() {
        let data = vec![Some(1.0), None];
        assert!(one_sample_ttest(&data, 0.0, 0.05, Alternative::TwoSided).is_err());
    }

    // ---------- two-sample ----------

    #[test]
    fn two_sample_pooled_reference() {
        // group1 mean 5.0 sd sqrt(32/7); group2 mean 4.0 sd sqrt(2/6) (sum sq dev 2.0? check below)
        let a = vals(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]); // n1=8
        let b = vals(&[4.0, 4.0, 4.0, 4.0, 4.0, 3.0, 5.0]); // n2=7, mean=4.0
        let res = two_sample_ttest(&a, &b, true, 0.05, Alternative::TwoSided).unwrap();
        assert_eq!(res.n, 15);
        assert_eq!(res.n_missing, 0);
        let va = 32.0f64 / 7.0;
        // group2 dev from mean 4.0: 0,0,0,0,0,-1,1 -> sum sq = 2, var = 2/6
        let vb = 2.0f64 / 6.0;
        let pooled = (va * 7.0 + vb * 6.0) / 13.0;
        let se = (pooled * (1.0 / 8.0 + 1.0 / 7.0)).sqrt();
        let df = 13.0;
        let t = (5.0 - 4.0) / se;
        assert!((res.mean_difference - 1.0).abs() < 1e-12);
        assert!((res.se - se).abs() < 1e-12);
        assert!((res.t - t).abs() < 1e-12);
        assert_eq!(res.df, Some(df));
        // CI anchored on known t_{0.975,13} ≈ 2.1604
        let t_half = 2.1604;
        let lo = 1.0 - t_half * se;
        let hi = 1.0 + t_half * se;
        assert!((res.ci_low.unwrap() - lo).abs() < 5e-3);
        assert!((res.ci_high.unwrap() - hi).abs() < 5e-3);
        let pooled_sd = pooled.sqrt();
        let d = 1.0 / pooled_sd;
        assert!((res.cohens_d.unwrap() - d).abs() < 1e-12);
        let g = d * (1.0 - 3.0 / (4.0 * df - 1.0));
        assert!((res.hedges_g.unwrap() - g).abs() < 1e-12);
    }

    #[test]
    fn two_sample_welch_sd() {
        let a = vals(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
        let b = vals(&[4.0, 4.0, 4.0, 4.0, 4.0, 3.0, 5.0]);
        let res = two_sample_ttest(&a, &b, false, 0.05, Alternative::TwoSided).unwrap();
        let va = 32.0f64 / 7.0;
        let vb = 2.0f64 / 6.0;
        let se = (va / 8.0 + vb / 7.0).sqrt();
        assert!((res.se - se).abs() < 1e-12);
        // Welch df
        let num = (va / 8.0 + vb / 7.0).powi(2);
        let den = (va / 8.0).powi(2) / 7.0 + (vb / 7.0).powi(2) / 6.0;
        let df_expected = num / den;
        assert!((res.df.unwrap() - df_expected).abs() < 1e-12);
        assert!((res.t - 1.0 / se).abs() < 1e-12);
        assert!(res.df.unwrap() < 13.0); // Welch df < pooled df
    }

    #[test]
    fn two_sample_missing_dropped() {
        let a = vec![Some(1.0), Some(2.0), None, Some(3.0)];
        let b = vec![Some(2.0), Some(3.0), Some(4.0), None];
        let res = two_sample_ttest(&a, &b, true, 0.05, Alternative::TwoSided).unwrap();
        assert_eq!(res.n, 6);
        assert_eq!(res.n_missing, 2);
    }

    // ---------- paired ----------

    #[test]
    fn paired_reference() {
        // differences: 1,2,3,4,5 -> mean 3, sd sqrt(2.5)
        let a = vals(&[2.0, 4.0, 6.0, 8.0, 10.0]);
        let b = vals(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        let res = paired_ttest(&a, &b, 0.05, Alternative::TwoSided).unwrap();
        assert_eq!(res.n, 5);
        assert_eq!(res.n_missing, 0);
        let diffs = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let mean = 3.0;
        let ss: f64 = diffs.iter().map(|&d| (d - mean as f64).powi(2)).sum();
        let var = ss / 4.0;
        let sd = var.sqrt();
        let se = sd / 5.0f64.sqrt();
        let t = 3.0 / se;
        assert!((res.mean_difference - 3.0).abs() < 1e-12);
        assert!((res.se - se).abs() < 1e-12);
        assert!((res.t - t).abs() < 1e-12);
        assert_eq!(res.df, Some(4.0));
        // CI anchored on known t_{0.975,4} = 2.7764
        let t_half = 2.7764;
        let lo = 3.0 - t_half * se;
        let hi = 3.0 + t_half * se;
        assert!((res.ci_low.unwrap() - lo).abs() < 1e-3);
        assert!((res.ci_high.unwrap() - hi).abs() < 1e-3);
        let d = 3.0 / sd;
        assert!((res.cohens_d.unwrap() - d).abs() < 1e-12);
        let g = d * (1.0 - 3.0 / (4.0 * 4.0 - 1.0));
        assert!((res.hedges_g.unwrap() - g).abs() < 1e-12);
    }

    #[test]
    fn paired_drops_missing_pairs() {
        let a = vec![Some(2.0), None, Some(6.0), Some(8.0)];
        let b = vec![Some(1.0), Some(2.0), Some(6.0), None];
        let res = paired_ttest(&a, &b, 0.05, Alternative::TwoSided).unwrap();
        assert_eq!(res.n, 2); // (2,1) and (6,6)
        assert_eq!(res.n_missing, 2); // (None,b) and (a,None)
    }

    #[test]
    fn paired_mismatched_lengths() {
        let a = vals(&[1.0, 2.0]);
        let b = vals(&[1.0]);
        assert!(paired_ttest(&a, &b, 0.05, Alternative::TwoSided).is_err());
    }

    #[test]
    fn invalid_alpha() {
        let data = vals(&[1.0, 2.0, 3.0]);
        assert!(one_sample_ttest(&data, 0.0, 0.0, Alternative::TwoSided).is_err());
        assert!(one_sample_ttest(&data, 0.0, 1.5, Alternative::TwoSided).is_err());
    }
}
