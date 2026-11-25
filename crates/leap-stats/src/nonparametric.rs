//! Nonparametric tests (GPL-3.0-or-later).
//!
//! - `mann_whitney_u`: Wilcoxon rank-sum test with tie-corrected variance and
//!   optional continuity correction.
//! - `wilcoxon_signed_rank`: signed-rank test on paired differences with
//!   zero-difference handling and tie-corrected normal approximation.
//! - `kruskal_wallis_h`: one-way layout rank test with tie-corrected H and
//!   chi-square p-value.
//! - `spearman_rho` / `kendall_tau_b`: rank correlations with normal-
//!   approximation p-values.
//!
//! Numerical conventions:
//! - Mid-ranks (average ranks) are used for ties everywhere.
//! - Normal approximations use the standard normal distribution (statrs);
//!   chi-square p-value uses the `ChiSquared` distribution (statrs).
//! - Two-sided p-values are `2 * Phi(-|z|)` (normal) or the right-tail
//!   survival function (chi-square).
//!
//! Edge cases:
//! - `spearman_rho`/`kendall_tau_b`: variance of zero (e.g. perfect
//!   agreement, `rho`/`tau` = +/-1 with no other spread) yields `p = 0` when
//!   the statistic is non-zero, else `p = 1`.
//! - `wilcoxon_signed_rank`: exact-zero differences are dropped before
//!   ranking; if all differences are zero an `InsufficientData` error is
//!   returned.

use statrs::distribution::{ChiSquared, ContinuousCDF, Normal};

use leap_core::LeapError;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Average (mid-)ranks, 1-based, for `values`. Ties receive the mean rank.
fn mid_ranks(values: &[f64]) -> Vec<f64> {
    let n = values.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| values[a].partial_cmp(&values[b]).unwrap());
    let mut ranks = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && values[order[j + 1]] == values[order[i]] {
            j += 1;
        }
        // Tied block order[i..=j]: mean rank of positions i..=j (0-based).
        let mean_rank = (i as f64 + j as f64 + 2.0) / 2.0; // 1-based mean of (i+1)..(j+1)
        for k in i..=j {
            ranks[order[k]] = mean_rank;
        }
        i = j + 1;
    }
    ranks
}

/// Sum of `t^3 - t` over tied groups of size `t` in `values`.
fn tie_correction_term(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = sorted.len();
    let mut total = 0.0;
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && sorted[j + 1] == sorted[i] {
            j += 1;
        }
        let t = (j - i + 1) as f64;
        if t > 1.0 {
            total += t.powi(3) - t;
        }
        i = j + 1;
    }
    total
}

fn validate_finite(data: &[f64], name: &str) -> Result<(), LeapError> {
    if data.is_empty() {
        return Err(LeapError::InvalidInput(format!("{name} must not be empty")));
    }
    if let Some(v) = data.iter().find(|v| !v.is_finite()) {
        return Err(LeapError::InvalidInput(format!(
            "{name} contains non-finite value {v}"
        )));
    }
    Ok(())
}

fn two_sided_normal_p(z: f64) -> f64 {
    if !z.is_finite() {
        return if z == f64::INFINITY || z == f64::NEG_INFINITY { 0.0 } else { 1.0 };
    }
    let normal = Normal::new(0.0, 1.0).expect("standard normal is valid");
    (2.0 * normal.cdf(-z.abs())).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// Mann-Whitney U
// ---------------------------------------------------------------------------

/// Result of the Mann-Whitney U (Wilcoxon rank-sum) test.
#[derive(Debug, Clone, PartialEq)]
pub struct MannWhitneyUResult {
    /// U statistic for the first sample.
    pub u: f64,
    /// Expected value of U (mean under H0).
    pub mean: f64,
    /// Tie-corrected standard deviation of U.
    pub sd: f64,
    /// Z statistic (with optional continuity correction applied).
    pub z: f64,
    /// Two-sided p-value.
    pub p_value: f64,
}

/// Mann-Whitney U test (Wilcoxon rank-sum) for two independent samples.
///
/// `continuity_correction` subtracts 0.5 from the absolute deviation
/// `|U - mean|` before dividing by the standard deviation.
///
/// Errors: `InvalidInput` on empty samples or non-finite values.
pub fn mann_whitney_u(
    x: &[f64],
    y: &[f64],
    continuity_correction: bool,
) -> Result<MannWhitneyUResult, LeapError> {
    validate_finite(x, "x")?;
    validate_finite(y, "y")?;
    let n1 = x.len();
    let n2 = y.len();
    let n = n1 + n2;

    let mut combined = Vec::with_capacity(n);
    combined.extend_from_slice(x);
    combined.extend_from_slice(y);
    let ranks = mid_ranks(&combined);
    let sum_ranks_x: f64 = ranks[..n1].iter().sum();

    let u = sum_ranks_x - (n1 * (n1 + 1)) as f64 / 2.0;
    let mean = n1 as f64 * n2 as f64 / 2.0;

    let tie_term = tie_correction_term(&combined);
    let variance = (n1 as f64 * n2 as f64 / 12.0)
        * ((n as f64 + 1.0) - tie_term / (n as f64 * (n as f64 - 1.0)));
    let sd = variance.max(0.0).sqrt();

    let mut dev = (u - mean).abs();
    if continuity_correction && dev > 0.5 {
        dev -= 0.5;
    }
    let z = if sd > 0.0 { dev / sd } else { 0.0 };
    let p_value = two_sided_normal_p(z);

    Ok(MannWhitneyUResult { u, mean, sd, z, p_value })
}

// ---------------------------------------------------------------------------
// Wilcoxon signed-rank
// ---------------------------------------------------------------------------

/// Result of the Wilcoxon signed-rank test.
#[derive(Debug, Clone, PartialEq)]
pub struct WilcoxonSignedRankResult {
    /// Signed sum of ranks for positive differences (W+).
    pub w_plus: f64,
    /// Number of non-zero differences analysed.
    pub n: usize,
    /// Expected value of W+ under H0.
    pub mean: f64,
    /// Tie-corrected standard deviation of W+.
    pub sd: f64,
    /// Z statistic.
    pub z: f64,
    /// Two-sided p-value.
    pub p_value: f64,
}

/// Wilcoxon signed-rank test for paired differences.
///
/// Exact-zero differences are dropped before ranking. `continuity_correction`
/// subtracts 0.5 from `|W+ - mean|`.
///
/// Errors: `InvalidInput` on empty input or non-finite values;
/// `InsufficientData` if every difference is zero.
pub fn wilcoxon_signed_rank(
    diffs: &[f64],
    continuity_correction: bool,
) -> Result<WilcoxonSignedRankResult, LeapError> {
    validate_finite(diffs, "diffs")?;
    let nz: Vec<f64> = diffs.iter().copied().filter(|&d| d != 0.0).collect();
    if nz.is_empty() {
        return Err(LeapError::InsufficientData(
            "all differences are exactly zero".into(),
        ));
    }
    let n = nz.len();
    let abs: Vec<f64> = nz.iter().map(|d| d.abs()).collect();
    let ranks = mid_ranks(&abs);
    let w_plus = nz
        .iter()
        .zip(ranks.iter())
        .filter(|(d, _)| **d > 0.0)
        .map(|(_, r)| *r)
        .sum::<f64>();

    let mean = n as f64 * (n as f64 + 1.0) / 4.0;
    let tie_term = tie_correction_term(&abs);
    let variance = n as f64 * (n as f64 + 1.0) * (2.0 * n as f64 + 1.0) / 24.0
        * (1.0 - if n > 1 {
            tie_term / (n as f64 * (n as f64 * n as f64 - 1.0))
        } else {
            0.0
        });
    let sd = variance.max(0.0).sqrt();

    let mut dev = (w_plus - mean).abs();
    if continuity_correction && dev > 0.5 {
        dev -= 0.5;
    }
    let z = if sd > 0.0 { dev / sd } else { 0.0 };
    let p_value = two_sided_normal_p(z);

    Ok(WilcoxonSignedRankResult { w_plus, n, mean, sd, z, p_value })
}

// ---------------------------------------------------------------------------
// Kruskal-Wallis H
// ---------------------------------------------------------------------------

/// Result of the Kruskal-Wallis H test.
#[derive(Debug, Clone, PartialEq)]
pub struct KruskalWallisResult {
    /// Tie-corrected H statistic.
    pub h: f64,
    /// Degrees of freedom (k - 1).
    pub df: usize,
    /// Chi-square p-value.
    pub p_value: f64,
}

/// Kruskal-Wallis H test over `groups`.
///
/// Edge cases: `InvalidInput` if fewer than 2 groups, empty group, or
/// non-finite values.
pub fn kruskal_wallis_h(groups: &[Vec<f64>]) -> Result<KruskalWallisResult, LeapError> {
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput(format!(
            "Kruskal-Wallis requires at least 2 groups, got {}",
            groups.len()
        )));
    }
    for (i, g) in groups.iter().enumerate() {
        validate_finite(g, &format!("group {i}"))?;
    }
    let k = groups.len();
    let total: Vec<f64> = groups.iter().flat_map(|g| g.iter().copied()).collect();
    let n_total = total.len();
    let ranks = mid_ranks(&total);

    let mut group_rank_sums = Vec::with_capacity(k);
    let mut offset = 0usize;
    for g in groups {
        let sum: f64 = ranks[offset..offset + g.len()].iter().sum();
        group_rank_sums.push(sum);
        offset += g.len();
    }

    let mut group_sq_term = 0.0;
    for (i, s) in group_rank_sums.iter().enumerate() {
        group_sq_term += s * s / groups[i].len() as f64;
    }
    let tie_term = tie_correction_term(&total);
    let h_raw = 12.0 / (n_total as f64 * (n_total as f64 + 1.0)) * group_sq_term
        - 3.0 * (n_total as f64 + 1.0);
    let correction = if n_total > 1 {
        1.0 - tie_term / (n_total as f64 * n_total as f64 * n_total as f64
            - n_total as f64)
    } else {
        1.0
    };
    let h = if correction > 0.0 { h_raw / correction } else { f64::NAN };

    let df = k - 1;
    let p_value = if h.is_finite() && h >= 0.0 {
        let dist = ChiSquared::new(df as f64).expect("df is positive");
        dist.sf(h).clamp(0.0, 1.0)
    } else {
        f64::NAN
    };

    Ok(KruskalWallisResult { h, df, p_value })
}

// ---------------------------------------------------------------------------
// Spearman rho
// ---------------------------------------------------------------------------

/// Result of the Spearman rank-correlation test.
#[derive(Debug, Clone, PartialEq)]
pub struct SpearmanResult {
    /// Spearman's rho (with mid-ranks for ties).
    pub rho: f64,
    /// Z statistic.
    pub z: f64,
    /// Two-sided p-value.
    pub p_value: f64,
}

/// Spearman's rank correlation with normal-approximation p-value.
pub fn spearman_rho(x: &[f64], y: &[f64]) -> Result<SpearmanResult, LeapError> {
    validate_pair(x, y)?;
    let n = x.len();
    let rx = mid_ranks(x);
    let ry = mid_ranks(y);
    // Mid-rank Pearson correlation (the tie-corrected Spearman definition).
    let mean_x = rx.iter().sum::<f64>() / n as f64;
    let mean_y = ry.iter().sum::<f64>() / n as f64;
    let mut cov = 0.0;
    let mut var_x = 0.0;
    let mut var_y = 0.0;
    for (a, b) in rx.iter().zip(ry.iter()) {
        let da = a - mean_x;
        let db = b - mean_y;
        cov += da * db;
        var_x += da * da;
        var_y += db * db;
    }
    let rho = if var_x > 0.0 && var_y > 0.0 {
        cov / (var_x * var_y).sqrt()
    } else {
        0.0
    };
    let variance = if n > 1 { (1.0 - rho * rho).max(0.0) / (n as f64 - 1.0) } else { 0.0 };
    let (z, p_value) = if variance > 0.0 {
        let z = rho / variance.sqrt();
        (z, two_sided_normal_p(z))
    } else {
        let p = if rho == 0.0 { 1.0 } else { 0.0 };
        (0.0, p)
    };
    Ok(SpearmanResult { rho, z, p_value })
}

// ---------------------------------------------------------------------------
// Kendall tau-b
// ---------------------------------------------------------------------------

/// Result of the Kendall rank-correlation test.
#[derive(Debug, Clone, PartialEq)]
pub struct KendallResult {
    /// Kendall's tau-b (tie-corrected).
    pub tau: f64,
    /// Z statistic.
    pub z: f64,
    /// Two-sided p-value.
    pub p_value: f64,
}

/// Kendall's tau-b with tie correction and normal-approximation p-value.
pub fn kendall_tau_b(x: &[f64], y: &[f64]) -> Result<KendallResult, LeapError> {
    validate_pair(x, y)?;
    let n = x.len();

    let mut concordant = 0i64;
    let mut discordant = 0i64;
    for i in 0..n {
        for j in (i + 1)..n {
            let dx = x[i] - x[j];
            let dy = y[i] - y[j];
            if dx == 0.0 || dy == 0.0 {
                continue;
            }
            if (dx > 0.0 && dy > 0.0) || (dx < 0.0 && dy < 0.0) {
                concordant += 1;
            } else {
                discordant += 1;
            }
        }
    }

    let n0 = (n * (n - 1)) / 2;
    let t_x = tie_pairs_unordered(x);
    let t_y = tie_pairs_unordered(y);
    let denom_sq = (n0 as f64 - t_x as f64) * (n0 as f64 - t_y as f64);
    let tau = if denom_sq > 0.0 {
        (concordant - discordant) as f64 / denom_sq.sqrt()
    } else {
        0.0
    };

    // Normal-approximation variance (tie-corrected):
    // Var = [2(2n+5) - sum t(t-1)_x - sum t(t-1)_y] / [18 n (2n - 1)]
    let variance = if n > 1 {
        let v = (2.0 * (2.0 * n as f64 + 5.0)
            - ordered_tie_pairs(x) as f64
            - ordered_tie_pairs(y) as f64)
            / (18.0 * n as f64 * (2.0 * n as f64 - 1.0));
        v.max(0.0)
    } else {
        0.0
    };

    let (z, p_value) = if variance > 0.0 {
        let z = tau / variance.sqrt();
        (z, two_sided_normal_p(z))
    } else {
        let p = if tau == 0.0 { 1.0 } else { 0.0 };
        (0.0, p)
    };
    Ok(KendallResult { tau, z, p_value })
}

/// Sum of t*(t-1) over tie groups in `values` (ordered tied pairs).
fn ordered_tie_pairs(values: &[f64]) -> i64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut total = 0i64;
    let n = sorted.len();
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && sorted[j + 1] == sorted[i] {
            j += 1;
        }
        let t = (j - i + 1) as i64;
        if t > 1 {
            total += t * (t - 1);
        }
        i = j + 1;
    }
    total
}

/// Sum of t*(t-1)/2 over tie groups in `values` (unordered tied pairs).
fn tie_pairs_unordered(values: &[f64]) -> i64 {
    ordered_tie_pairs(values) / 2
}

fn validate_pair(x: &[f64], y: &[f64]) -> Result<(), LeapError> {
    validate_finite(x, "x")?;
    validate_finite(y, "y")?;
    if x.len() != y.len() {
        return Err(LeapError::InvalidInput(format!(
            "x and y must have equal length, got {} and {}",
            x.len(),
            y.len()
        )));
    }
    if x.len() < 2 {
        return Err(LeapError::InsufficientData(
            "at least 2 paired observations are required".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- helpers ----------------------------------------------------------

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} not close to {b} (tol {tol})");
    }

    // -- Mann-Whitney -----------------------------------------------------

    #[test]
    fn mann_whitney_textbook_balanced() {
        let x = vec![1.0, 2.0, 3.0, 4.0];
        let y = vec![5.0, 6.0, 7.0, 8.0];
        let r = mann_whitney_u(&x, &y, false).unwrap();
        // x occupies ranks 1..4: U = 10 - 10 = 0
        assert_close(r.u, 0.0, 1e-12);
        assert_close(r.mean, 8.0, 1e-12);
        // sigma = sqrt(16/12 * 9) = sqrt(12)
        assert_close(r.sd, 12.0f64.sqrt(), 1e-12);
        assert_close(r.z, 8.0 / 12.0f64.sqrt(), 1e-12);
        assert!(r.p_value > 0.01 && r.p_value < 0.05);

        let rc = mann_whitney_u(&x, &y, true).unwrap();
        assert_close(rc.z, 7.5 / 12.0f64.sqrt(), 1e-12);
        assert!(rc.p_value > r.p_value); // continuity widens p
    }

    #[test]
    fn mann_whitney_tie_case() {
        let x = vec![1.0, 1.0, 2.0];
        let y = vec![3.0, 3.0, 4.0];
        let r = mann_whitney_u(&x, &y, false).unwrap();
        // ranks: 1s->1.5,1.5; 2->3; 3s->4.5,4.5; 4->6 ; sum x = 6.0
        assert_close(r.u, 0.0, 1e-12);
        // variance = 9/12 * (7 - 12/(6*5)) = 0.75 * 6.6 = 4.95
        assert_close(r.sd, 4.95f64.sqrt(), 1e-12);
        assert!(r.p_value > 0.0 && r.p_value < 0.3);
    }

    #[test]
    fn mann_whitney_errors() {
        assert!(mann_whitney_u(&[], &[1.0], false).is_err());
        assert!(mann_whitney_u(&[1.0, f64::NAN], &[2.0], false).is_err());
    }

    // -- Wilcoxon signed-rank ----------------------------------------------

    #[test]
    fn wilcoxon_drops_zeros_and_ranks() {
        let r = wilcoxon_signed_rank(&[1.0, 2.0, 3.0, 0.0, 4.0], false).unwrap();
        assert_eq!(r.n, 4);
        assert_close(r.w_plus, 10.0, 1e-12); // 1+2+3+4
        assert_close(r.mean, 5.0, 1e-12);
        let sigma = (4.0f64 * 5.0 * 9.0 / 24.0).sqrt();
        assert_close(r.sd, sigma, 1e-12);
        assert!(r.p_value > 0.0 && r.p_value < 0.15);
    }

    #[test]
    fn wilcoxon_tie_correction() {
        // |d| = [3, 2, 1, 2] with 2 twice (tie group t=2).
        let r = wilcoxon_signed_rank(&[3.0, 2.0, 1.0, -2.0], false).unwrap();
        // ranks: 1->1, two 2s->2.5 each, 3->4
        assert_close(r.w_plus, 4.0 + 2.5 + 1.0, 1e-12); // positive: 3->4, 2->2.5, 1->1
        // sigma^2 = 4*5*9/24 * (1 - 6/(64-4)) = 7.5 * 0.9 = 6.75
        assert_close(r.sd, 6.75f64.sqrt(), 1e-12);
    }

    #[test]
    fn wilcoxon_all_zeros_errors() {
        assert!(matches!(
            wilcoxon_signed_rank(&[0.0, 0.0], false),
            Err(LeapError::InsufficientData(_))
        ));
    }

    // -- Kruskal-Wallis -----------------------------------------------------

    #[test]
    fn kruskal_textbook_balanced() {
        let g = vec![vec![1.0, 2.0], vec![3.0, 4.0]];
        let r = kruskal_wallis_h(&g).unwrap();
        // rank sums 3 and 7; H = 0.6*29 - 15 = 2.4
        assert_close(r.h, 2.4, 1e-12);
        assert_eq!(r.df, 1);
        let dist = ChiSquared::new(1.0).unwrap();
        assert_close(r.p_value, dist.sf(2.4), 1e-12);
    }

    #[test]
    fn kruskal_tie_correction() {
        let g = vec![vec![1.0, 1.0, 2.0], vec![3.0, 4.0]];
        let r = kruskal_wallis_h(&g).unwrap();
        // rank sums 6 and 9; raw H = 0.4*52.5 - 18 = 3.0; correction 1 - 6/120 = 0.95
        assert_close(r.h, 3.0 / 0.95, 1e-12);
        assert!(r.p_value > 0.0 && r.p_value < 0.2);
    }

    #[test]
    fn kruskal_requires_two_groups() {
        assert!(kruskal_wallis_h(&[vec![1.0]]).is_err());
        assert!(kruskal_wallis_h(&[]).is_err());
    }

    // -- Spearman ------------------------------------------------------------

    #[test]
    fn spearman_known_value() {
        let x = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let y = vec![2.0, 4.0, 1.0, 3.0, 5.0];
        // ranks y = [2,4,1,3,5]; d = [-1,-2,2,1,0]; sum d^2 = 10
        let r = spearman_rho(&x, &y).unwrap();
        assert_close(r.rho, 0.5, 1e-12);
        assert!(r.p_value > 0.1 && r.p_value < 0.3);
    }

    #[test]
    fn spearman_perfect_positive_and_ties() {
        let r = spearman_rho(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]).unwrap();
        assert_close(r.rho, 1.0, 1e-12);
        assert_eq!(r.p_value, 0.0); // variance of zero -> p = 0 for non-zero rho

        let r = spearman_rho(&[1.0, 1.0, 2.0], &[1.0, 2.0, 2.0]).unwrap();
        // mid-rank Pearson: cov = 0.75/3 = 0.25; var_x = var_y = 0.5
        assert_close(r.rho, 0.5, 1e-12);
    }

    #[test]
    fn spearman_length_mismatch_errors() {
        assert!(spearman_rho(&[1.0, 2.0], &[1.0]).is_err());
        assert!(spearman_rho(&[1.0], &[1.0]).is_err());
    }

    // -- Kendall --------------------------------------------------------------

    #[test]
    fn kendall_known_value() {
        let x = vec![1.0, 2.0, 3.0];
        let y = vec![2.0, 1.0, 3.0];
        // pairs: (1,2) vs (2,1) discordant; (1,2) vs (3,3) concordant;
        // (2,1) vs (3,3) concordant. C=2, D=1 -> tau = 1/3.
        let r = kendall_tau_b(&x, &y).unwrap();
        assert_close(r.tau, 1.0 / 3.0, 1e-12);
        assert!(r.p_value > 0.1 && r.p_value < 0.5);
    }

    #[test]
    fn kendall_tie_case() {
        let x = vec![1.0, 1.0, 2.0];
        let y = vec![1.0, 2.0, 2.0];
        let r = kendall_tau_b(&x, &y).unwrap();
        // one concordant pair; n0 = 3; tie pairs: x: t=2 -> 2, y: t=2 -> 2
        // tau = 1 / sqrt((3-1)(3-1)) = 0.5
        assert_close(r.tau, 0.5, 1e-12);
    }

    #[test]
    fn kendall_perfect_and_errors() {
        let r = kendall_tau_b(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]).unwrap();
        assert_close(r.tau, 1.0, 1e-12);
        assert!(r.p_value < 0.01); // n=3: z ~ 3.5, two-sided p ~ 5e-4
        assert!(kendall_tau_b(&[1.0, 2.0], &[1.0]).is_err());
        assert!(kendall_tau_b(&[f64::NAN, 2.0], &[1.0, 2.0]).is_err());
    }
}
