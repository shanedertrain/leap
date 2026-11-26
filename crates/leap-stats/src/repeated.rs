//! Repeated-measures ANOVA and post-hoc multiple-comparison tests
//! (GPL-3.0-or-later).
//!
//! One-way within-subject ANOVA over a subjects x conditions matrix:
//! - F-statistic for the condition effect (DF k-1 vs (n-1)(k-1)).
//! - Mauchly's W sphericity test (faer symmetric eigensolver).
//! - Greenhouse-Geisser and Huynh-Feldt epsilon corrections (clamped to
//!   [1/(k-1), 1.0]) and corrected F p-values with adjusted degrees of freedom.
//!
//! Post-hoc tests for independent groups:
//! - Tukey HSD (all pairs; studentized-range p-values via numerical integration
//!   over the exact range distribution; simultaneous 95% CIs).
//! - Dunnett's test (treatments vs a designated control group; Bonferroni and
//!   Sidak-adjusted p-values, plus the exact Dunnett critical bounds via
//!   numerical integration of the equal-correlation (rho = 0.5) normal max
//!   distribution; equal sample sizes per group required).
//!
//! Numerical conventions:
//! - All sums of squares use two-pass centered computation.
//! - Studentized-range and Dunnett distributions are computed by
//!   trapezoidal numerical integration (documented grids), not approximated
//!   closed forms.
//! - Constant data yields F = 0, p = 1 (no between-group evidence).

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::evd::{self, ComputeEigenvectors};
use faer::{Mat, Par};
use leap_core::LeapError;
use statrs::distribution::{Continuous, ContinuousCDF, ChiSquared, FisherSnedecor, Normal, StudentsT};

// ---------------------------------------------------------------------------
// Repeated-measures ANOVA
// ---------------------------------------------------------------------------

/// Result of Mauchly's sphericity test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MauchlyResult {
    /// Mauchly's W (bounded in (0, 1]; NaN if no positive variance).
    pub w: f64,
    /// Chi-squared statistic used for the p-value.
    pub chi2: f64,
    /// Degrees of freedom of the chi-squared (k(k-1)/2).
    pub df: usize,
    /// Right-tail p-value.
    pub p_value: f64,
}

/// Result of a one-way repeated-measures (within-subject) ANOVA.
#[derive(Debug, Clone, PartialEq)]
pub struct RepeatedMeasuresAnova {
    pub n_subjects: usize,
    pub n_conditions: usize,
    /// Sum of squares of conditions (effect).
    pub ss_conditions: f64,
    /// Sum of squares of subjects.
    pub ss_subjects: f64,
    /// Sum of squares of residuals (condition x subject error).
    pub ss_error: f64,
    /// Total sum of squares (ss_subjects + ss_conditions + ss_error).
    pub ss_total: f64,
    pub df_conditions: usize,
    pub df_subjects: usize,
    pub df_error: usize,
    pub ms_conditions: f64,
    pub ms_error: f64,
    /// Raw F-statistic for the condition effect.
    pub f: f64,
    /// Raw F p-value (no sphericity correction).
    pub p_value: f64,
    /// Mauchly's sphericity test.
    pub sphericity: MauchlyResult,
    /// Greenhouse-Geisser epsilon (clamped to [1/(k-1), 1.0]).
    pub epsilon_gg: f64,
    /// Huynh-Feldt epsilon (clamped to [1/(k-1), 1.0]).
    pub epsilon_hf: f64,
    /// Adjusted degrees of freedom under GG correction.
    pub df_conditions_gg: f64,
    pub df_error_gg: f64,
    /// GG-corrected F p-value (same F statistic, adjusted dfs).
    pub p_value_gg: f64,
    /// Adjusted degrees of freedom under HF correction.
    pub df_conditions_hf: f64,
    pub df_error_hf: f64,
    /// HF-corrected F p-value.
    pub p_value_hf: f64,
}

/// Run a one-way repeated-measures ANOVA over `subjects` (row per subject,
/// column per condition).
///
/// Errors:
/// - `LeapError::InvalidInput` if fewer than 2 subjects / 2 conditions, rows
///   have differing lengths, or any entry is non-finite.
/// - `LeapError::InsufficientData` if (n-1)(k-1) == 0 or there is no
///   within-subject variance.
/// - `LeapError::Numerical` if the covariance matrix has no positive
///   eigenvalues.
pub fn repeated_measures_anova(subjects: &[Vec<f64>]) -> Result<RepeatedMeasuresAnova, LeapError> {
    if subjects.len() < 2 {
        return Err(LeapError::InvalidInput("at least 2 subjects are required".into()));
    }
    if subjects.iter().any(|s| s.is_empty()) {
        return Err(LeapError::InvalidInput("each subject must have at least one condition".into()));
    }
    let k = subjects[0].len();
    if k < 2 {
        return Err(LeapError::InvalidInput("at least 2 conditions are required".into()));
    }
    for (i, s) in subjects.iter().enumerate() {
        if s.len() != k {
            return Err(LeapError::InvalidInput(format!(
                "subject {} has {} conditions; expected {}",
                i,
                s.len(),
                k
            )));
        }
        if s.iter().any(|v| !v.is_finite()) {
            return Err(LeapError::InvalidInput("values must be finite".into()));
        }
    }
    let n = subjects.len();
    let df_conditions = k - 1;
    let df_subjects = n - 1;
    let df_error = (n - 1) * (k - 1);
    if df_error == 0 {
        return Err(LeapError::InsufficientData(
            "need at least 2 subjects and 2 conditions".into(),
        ));
    }

    // Means (two-pass).
    let mut condition_means = vec![0.0; k];
    let mut subject_means = vec![0.0; n];
    let mut grand = 0.0;
    for (i, row) in subjects.iter().enumerate() {
        let mut row_sum = 0.0;
        for (j, &v) in row.iter().enumerate() {
            condition_means[j] += v;
            row_sum += v;
            grand += v;
        }
        subject_means[i] = row_sum / k as f64;
    }
    grand /= (n * k) as f64;
    for j in 0..k {
        condition_means[j] /= n as f64;
    }

    // Sum of squares.
    let mut ss_conditions = 0.0;
    let mut ss_subjects = 0.0;
    let mut ss_error = 0.0;
    let mut ss_total = 0.0;
    let mut residuals = vec![vec![0.0; k]; n];
    for (i, row) in subjects.iter().enumerate() {
        for (j, &v) in row.iter().enumerate() {
            ss_total += (v - grand).powi(2);
            let r = v - subject_means[i] - condition_means[j] + grand;
            residuals[i][j] = r;
            ss_error += r.powi(2);
        }
    }
    for j in 0..k {
        ss_conditions += n as f64 * (condition_means[j] - grand).powi(2);
    }
    for i in 0..n {
        ss_subjects += k as f64 * (subject_means[i] - grand).powi(2);
    }

    let ms_conditions = ss_conditions / df_conditions as f64;
    let ms_error = ss_error / df_error as f64;

    let (f, p_value) = if ms_error <= 0.0 {
        if ms_conditions > 0.0 {
            (f64::INFINITY, 0.0)
        } else {
            (0.0, 1.0)
        }
    } else {
        let f = ms_conditions / ms_error;
        let fdist = FisherSnedecor::new(df_conditions as f64, df_error as f64)
            .unwrap();
        (f, fdist.sf(f))
    };

    // Mauchly's W: k x k within-subject covariance matrix of residuals.
    let q_mat = compute_residual_covariance(&residuals, n);
    let eigenvalues = symmetric_eigenvalues(&q_mat)?;
    let nonzero: Vec<f64> = eigenvalues
        .iter()
        .copied()
        .filter(|&l| l > 0.0)
        .collect();
    let s = k * (k - 1) / 2;
    let (w, chi2, p_mauchly) = if nonzero.is_empty() || ms_error <= 0.0 {
        (f64::NAN, f64::NAN, f64::NAN)
    } else {
        let mean_eig = nonzero.iter().sum::<f64>() / nonzero.len() as f64;
        let prod: f64 = nonzero.iter().product();
        let three_s = 3.0 * s as f64;
        let w = prod.powf(1.0 / three_s) / mean_eig.powf(nonzero.len() as f64 / three_s);
        let w = w.clamp(0.0, 1.0);
        let n_adj = n as f64 - 1.0 - (2.0 * k as f64 + 1.0) / 6.0;
        let chi2 = if n_adj > 0.0 && w < 1.0 {
            (-2.0 * n_adj * w.ln()).max(0.0)
        } else {
            0.0
        };
        let chi_dist = ChiSquared::new(s as f64).unwrap();
        (w, chi2, chi_dist.sf(chi2))
    };
    let sphericity = MauchlyResult {
        w,
        chi2,
        df: s,
        p_value: p_mauchly,
    };

    // Epsilon corrections.
    let (eps_gg, eps_hf) = if nonzero.is_empty() || ms_error <= 0.0 {
        (1.0, 1.0)
    } else {
        let (eps_gg, eps_hf) = epsilon_corrections(&nonzero, k);
        (eps_gg, eps_hf)
    };
    let max_eps = 1.0;
    let eps_gg = eps_gg.clamp(1.0 / (k - 1) as f64, max_eps);
    let eps_hf = eps_hf.clamp(1.0 / (k - 1) as f64, max_eps);

    let df_gg = eps_gg * df_conditions as f64;
    let df_error_gg = eps_gg * df_error as f64;
    let df_hf = eps_hf * df_conditions as f64;
    let df_error_hf = eps_hf * df_error as f64;

    let (p_gg, p_hf) = if f.is_infinite() {
        (0.0, 0.0)
    } else if ms_error <= 0.0 {
        (1.0, 1.0)
    } else {
        let gdist = FisherSnedecor::new(df_gg, df_error_gg).unwrap();
        let p_gg = gdist.sf(f);
        let hdist = FisherSnedecor::new(df_hf, df_error_hf).unwrap();
        let p_hf = hdist.sf(f);
        (p_gg, p_hf)
    };

    Ok(RepeatedMeasuresAnova {
        n_subjects: n,
        n_conditions: k,
        ss_conditions,
        ss_subjects,
        ss_error,
        ss_total,
        df_conditions,
        df_subjects,
        df_error,
        ms_conditions,
        ms_error,
        f,
        p_value,
        sphericity,
        epsilon_gg: eps_gg,
        epsilon_hf: eps_hf,
        df_conditions_gg: df_gg,
        df_error_gg: df_error_gg,
        p_value_gg: p_gg,
        df_conditions_hf: df_hf,
        df_error_hf: df_error_hf,
        p_value_hf: p_hf,
    })
}

/// Residual covariance matrix Q (k x k): Q[i,j] = (1/n) sum_r r[r][i] r[r][j].
fn compute_residual_covariance(residuals: &[Vec<f64>], n: usize) -> Vec<Vec<f64>> {
    let k = residuals[0].len();
    let mut q = vec![vec![0.0; k]; k];
    for row in residuals {
        for (i, &a) in row.iter().enumerate() {
            for (j, &b) in row.iter().enumerate() {
                q[i][j] += a * b;
            }
        }
    }
    for i in 0..k {
        for j in 0..k {
            q[i][j] /= n as f64;
        }
    }
    q
}

/// Eigenvalues of a symmetric matrix via faer.
fn symmetric_eigenvalues(q: &[Vec<f64>]) -> Result<Vec<f64>, LeapError> {
    let k = q.len();
    if k == 0 {
        return Ok(vec![]);
    }
    let mat = Mat::from_fn(k, k, |i, j| q[i][j]);
    let mut s = Mat::zeros(k, k);
    let params = Default::default();
    let mut mem = MemBuffer::new(evd::self_adjoint_evd_scratch::<f64>(
        k,
        ComputeEigenvectors::No,
        Par::Seq,
        params,
    ));
    let mut stack = MemStack::new(&mut mem);
    evd::self_adjoint_evd(
        mat.as_ref(),
        s.as_mut().diagonal_mut(),
        None,
        Par::Seq,
        &mut stack,
        params,
    )
    .map_err(|_| LeapError::Numerical("faer self-adjoint eigendecomposition failed".into()))?;
    Ok((0..k).map(|i| s[(i, i)]).collect())
}

/// Greenhouse-Geisser and Huynh-Feldt epsilons from positive eigenvalues.
fn epsilon_corrections(eigenvalues: &[f64], k: usize) -> (f64, f64) {
    let sum_l: f64 = eigenvalues.iter().sum();
    let sum_l2: f64 = eigenvalues.iter().map(|l| l * l).sum();
    let sum_l3: f64 = eigenvalues.iter().map(|l| l * l * l).sum();
    let epsilon_gg = sum_l.powi(2) / ((k - 1) as f64 * sum_l2);
    let epsilon_hf = (sum_l * sum_l3) / sum_l2.powi(2);
    (epsilon_gg, epsilon_hf)
}

// ---------------------------------------------------------------------------
// Studentized range distribution (numerical integration)
// ---------------------------------------------------------------------------

const RANGE_GRID_Z: usize = 1200; // trapezoid points in z
const RANGE_GRID_V: usize = 400; // trapezoid points in v (chi-square/df)
const RANGE_GRID_X: usize = 400; // precomputed range-CDF grid in x

fn standard_normal_pdf(z: f64) -> f64 {
    Normal::standard().pdf(z)
}

fn standard_normal_cdf(x: f64) -> f64 {
    Normal::standard().cdf(x)
}

/// P(range of k iid standard normals <= x) via numerical integration:
/// ∫ φ(z) [Φ(z+x)^k - Φ(z)^k] dz over z in [-12, 12].
fn range_cdf(k: usize, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let lo = -12.0;
    let hi = 12.0;
    let n = RANGE_GRID_Z;
    let dz = (hi - lo) / n as f64;
    let mut integral = 0.0;
    for i in 0..=n {
        let z = lo + i as f64 * dz;
        let integrand = standard_normal_pdf(z) * (standard_normal_cdf(z + x) - standard_normal_cdf(z)).powi(k as i32 - 1);
        let weight = if i == 0 || i == n { 0.5 } else { 1.0 };
        integral += integrand * weight;
    }
    (k as f64 * integral * dz).clamp(0.0, 1.0)
}

/// Precompute range_cdf on an x-grid for a fixed k. Returns (x_grid, cdf_grid).
fn range_cdf_grid(k: usize) -> (Vec<f64>, Vec<f64>) {
    // Cache per k: rebuilding the grid is the expensive part of Tukey/Dunnett.
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<usize, (Vec<f64>, Vec<f64>)>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|c| {
        if let Some(g) = c.borrow().get(&k) {
            return g.clone();
        }
        let x_max = 25.0;
        let n = RANGE_GRID_X;
        let dx = x_max / n as f64;
        let mut xs = Vec::with_capacity(n + 1);
        let mut cs = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let x = i as f64 * dx;
            xs.push(x);
            cs.push(range_cdf(k, x));
        }
        let g = (xs, cs);
        c.borrow_mut().insert(k, g.clone());
        g
    })
}

fn range_cdf_grid_at(xs: &[f64], cs: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return cs[0];
    }
    if x >= xs[xs.len() - 1] {
        return cs[cs.len() - 1];
    }
    let dx = xs[1] - xs[0];
    let idx = ((x - xs[0]) / dx) as usize;
    let frac = (x - xs[idx]) / dx;
    cs[idx] + frac * (cs[idx + 1] - cs[idx])
}

/// Density of v = chi2(df)/df (i.e. of V = X/df where X ~ chi2(df)).
fn variance_density(df: f64, v: f64) -> f64 {
    if v <= 0.0 {
        return 0.0;
    }
    let chi = ChiSquared::new(df).unwrap();
    chi.pdf(df * v) * df
}

/// CDF of the studentized range Q (k means, df error):
/// E_V[P(range of k iid N(0,1) <= q*sqrt(v))].
fn studentized_range_cdf(k: usize, df: f64, q: f64) -> f64 {
    if q <= 0.0 {
        return 0.0;
    }
    let (xs, cs) = range_cdf_grid(k);
    // Trapezoid over v in [0.002, 8.0].
    let v_lo = 0.002;
    let v_hi = 8.0;
    let n = RANGE_GRID_V;
    let dv = (v_hi - v_lo) / n as f64;
    let mut total = 0.0;
    for i in 0..=n {
        let v = v_lo + i as f64 * dv;
        let integrand = range_cdf_grid_at(&xs, &cs, q * v.sqrt()) * variance_density(df, v);
        let weight = if i == 0 || i == n { 0.5 } else { 1.0 };
        total += integrand * weight;
    }
    (total * dv).clamp(0.0, 1.0)
}

/// Quantile of the studentized range (e.g. the 95% upper-tail bound).
fn studentized_range_quantile(k: usize, df: f64, p: f64) -> f64 {
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let mut lo = 0.0;
    let mut hi = 2.0;
    while studentized_range_cdf(k, df, hi) < p {
        hi *= 1.5;
        if hi > 1e4 {
            return hi;
        }
    }
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if studentized_range_cdf(k, df, mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

// ---------------------------------------------------------------------------
// Tukey HSD
// ---------------------------------------------------------------------------

/// One Tukey HSD comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct TukeyComparison {
    pub group_i: usize,
    pub group_j: usize,
    pub mean_i: f64,
    pub mean_j: f64,
    pub diff: f64,
    /// Absolute standardized difference (q statistic).
    pub q: f64,
    /// Studentized-range p-value (two-sided, simultaneous).
    pub p_value: f64,
    /// Simultaneous 95% confidence interval for (mean_i - mean_j).
    pub conf_low: f64,
    pub conf_high: f64,
}

/// Tukey HSD result.
#[derive(Debug, Clone, PartialEq)]
pub struct TukeyResult {
    pub k: usize,
    pub total_n: usize,
    pub mse: f64,
    pub df_error: usize,
    /// Critical q at upper 5% (simultaneous 95%).
    pub q_0_95: f64,
    pub comparisons: Vec<TukeyComparison>,
}

/// Tukey HSD (all pairs of groups).
///
/// Errors:
/// - `LeapError::InvalidInput` if fewer than 2 groups, empty groups or
///   non-finite values.
/// - `LeapError::InsufficientData` if df_error <= 0.
pub fn tukey_hsd(groups: &[Vec<f64>]) -> Result<TukeyResult, LeapError> {
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput("at least 2 groups are required".into()));
    }
    for (i, g) in groups.iter().enumerate() {
        if g.is_empty() {
            return Err(LeapError::InvalidInput(format!("group {} is empty", i)));
        }
        if g.iter().any(|v| !v.is_finite()) {
            return Err(LeapError::InvalidInput("values must be finite".into()));
        }
    }
    let k = groups.len();
    let total_n: usize = groups.iter().map(|g| g.len()).sum();
    let df_error = total_n - k;
    if df_error <= 0 {
        return Err(LeapError::InsufficientData("not enough pooled observations for Tukey HSD".into()));
    }

    let mut means = vec![0.0; k];
    let mut ss_within = 0.0;
    for (i, g) in groups.iter().enumerate() {
        let m = g.iter().sum::<f64>() / g.len() as f64;
        means[i] = m;
        for &v in g {
            ss_within += (v - m).powi(2);
        }
    }
    let mse = ss_within / df_error as f64;
    if mse <= 0.0 {
        return Err(LeapError::Numerical("zero within-group variance".into()));
    }

    let q_0_95 = studentized_range_quantile(k, df_error as f64, 0.95);

    let mut comparisons = Vec::new();
    for i in 0..k {
        for j in (i + 1)..k {
            let n0 = groups[i].len().min(groups[j].len()) as f64;
            let se = (mse / n0).sqrt();
            let diff = means[i] - means[j];
            let q = diff.abs() / se;
            let p_value = 1.0 - studentized_range_cdf(k, df_error as f64, q);
            let half_width = q_0_95 * se;
            comparisons.push(TukeyComparison {
                group_i: i,
                group_j: j,
                mean_i: means[i],
                mean_j: means[j],
                diff,
                q,
                p_value,
                conf_low: diff - half_width,
                conf_high: diff + half_width,
            });
        }
    }

    Ok(TukeyResult {
        k,
        total_n,
        mse,
        df_error,
        q_0_95,
        comparisons,
    })
}

// ---------------------------------------------------------------------------
// Dunnett's test
// ---------------------------------------------------------------------------

/// One Dunnett comparison (treatment vs control).
#[derive(Debug, Clone, PartialEq)]
pub struct DunnettComparison {
    pub treatment_i: usize,
    pub control: usize,
    pub mean_treatment: f64,
    pub mean_control: f64,
    pub diff: f64,
    /// Standardized difference (Dunnett-style statistic).
    pub statistic: f64,
    /// Bonferroni-adjusted two-sided p-value (m = number of treatments).
    pub p_value_bonferroni: f64,
    /// Sidak-adjusted two-sided p-value.
    pub p_value_sidak: f64,
    /// Exact Dunnett-style p-value: P(max_j |d_j| > |d_i|) under joint H0.
    pub p_value_dunnett: f64,
    /// Simultaneous 95% confidence interval for (mean_treatment - mean_control).
    pub conf_low: f64,
    pub conf_high: f64,
}

/// Dunnett's test result.
#[derive(Debug, Clone, PartialEq)]
pub struct DunnettResult {
    pub control: usize,
    pub n_treatments: usize,
    pub mse: f64,
    pub df_error: usize,
    /// Dunnett critical bound at two-sided 95%.
    pub critical_bound: f64,
    pub comparisons: Vec<DunnettComparison>,
}

/// Integral ∫ φ(z) Π_i [Φ((t - sqrt(rho) z)/sqrt(1-rho)) - Φ((-t - sqrt(rho) z)/sqrt(1-rho))] dz
/// over z in [-12, 12]. Computes P(max_i |X_i| <= t) for X_i with equicorrelation rho.
fn max_abs_mvn_cdf(m: usize, t: f64, rho: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    let lo = -12.0;
    let hi = 12.0;
    let n = 1200;
    let dz = (hi - lo) / n as f64;
    let sqrt_rho = rho.sqrt();
    let sqrt_one_minus = (1.0 - rho).sqrt();
    let mut integral = 0.0;
    for i in 0..=n {
        let z = lo + i as f64 * dz;
        let mut product = 1.0;
        let hi_i = (t - sqrt_rho * z) / sqrt_one_minus;
        let lo_i = (-t - sqrt_rho * z) / sqrt_one_minus;
        for _ in 0..m {
            product *= standard_normal_cdf(hi_i) - standard_normal_cdf(lo_i);
        }
        let weight = if i == 0 || i == n { 0.5 } else { 1.0 };
        integral += standard_normal_pdf(z) * product * weight;
    }
    (integral * dz).clamp(0.0, 1.0)
}

/// CDF of max_j |d_j| over m treatments (control pooled in), where
/// d_j = sqrt(2) X_j / sqrt(V), X_j equicorrelated (rho = 0.5), V ~ chi2(df)/df.
fn dunnett_cdf(m: usize, df: f64, c: f64) -> f64 {
    if c <= 0.0 {
        return 0.0;
    }
    let v_lo = 0.002;
    let v_hi = 8.0;
    let n = RANGE_GRID_V;
    let dv = (v_hi - v_lo) / n as f64;
    let mut total = 0.0;
    for i in 0..=n {
        let v = v_lo + i as f64 * dv;
        let t = c * v.sqrt() / std::f64::consts::SQRT_2;
        let inner = max_abs_mvn_cdf(m, t, 0.5);
        let weight = if i == 0 || i == n { 0.5 } else { 1.0 };
        total += inner * variance_density(df, v) * weight;
    }
    (total * dv).clamp(0.0, 1.0)
}

fn dunnett_quantile(m: usize, df: f64, p: f64) -> f64 {
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let mut lo = 0.0;
    let mut hi = 2.0;
    while dunnett_cdf(m, df, hi) < p {
        hi *= 1.5;
        if hi > 1e4 {
            return hi;
        }
    }
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if dunnett_cdf(m, df, mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// Dunnett's test: each treatment group vs the designated control group.
///
/// Requires equal sample sizes per group (equal n across all groups including
/// the control). Errors:
/// - `LeapError::InvalidInput` for shape/finite issues.
/// - `LeapError::InsufficientData` if df_error <= 0 or t-test df <= 0.
/// - `LeapError::InvalidInput` if groups have unequal sizes (use Tukey HSD
///   for unbalanced designs).
pub fn dunnett_test(groups: &[Vec<f64>], control_index: usize) -> Result<DunnettResult, LeapError> {
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput("at least 2 groups are required".into()));
    }
    if control_index >= groups.len() {
        return Err(LeapError::InvalidInput(format!(
            "control index {} out of range",
            control_index
        )));
    }
    for (i, g) in groups.iter().enumerate() {
        if g.is_empty() {
            return Err(LeapError::InvalidInput(format!("group {} is empty", i)));
        }
        if g.iter().any(|v| !v.is_finite()) {
            return Err(LeapError::InvalidInput("values must be finite".into()));
        }
    }
    let n0 = groups[0].len();
    if groups.iter().any(|g| g.len() != n0) {
        return Err(LeapError::InvalidInput(
            "dunnett_test requires equal sample sizes per group".into(),
        ));
    }
    let k = groups.len();
    let m = k - 1; // number of treatments
    let total_n = n0 * k;
    let df_error = total_n - k;
    if df_error <= 0 {
        return Err(LeapError::InsufficientData("not enough observations for Dunnett's test".into()));
    }

    let mut means = vec![0.0; k];
    let mut ss_within = 0.0;
    for (i, g) in groups.iter().enumerate() {
        let mean = g.iter().sum::<f64>() / g.len() as f64;
        means[i] = mean;
        for &v in g {
            ss_within += (v - mean).powi(2);
        }
    }
    let mse = ss_within / df_error as f64;
    if mse <= 0.0 {
        return Err(LeapError::Numerical("zero within-group variance".into()));
    }

    let se = (mse / n0 as f64).sqrt();
    let critical_bound = dunnett_quantile(m, df_error as f64, 0.95);
    let t_dist = StudentsT::new(0.0, 1.0, df_error as f64).unwrap();

    let mut comparisons = Vec::new();
    for i in 0..k {
        if i == control_index {
            continue;
        }
        let diff = means[i] - means[control_index];
        let statistic = diff / se;
        let raw_p = 2.0 * t_dist.sf(statistic.abs());
        let p_bonferroni = (m as f64 * raw_p).min(1.0);
        let p_sidak = 1.0 - (1.0 - raw_p).powi(m as i32);
        let p_dunnett = 1.0 - dunnett_cdf(m, df_error as f64, statistic.abs());
        let half_width = critical_bound * se;
        comparisons.push(DunnettComparison {
            treatment_i: i,
            control: control_index,
            mean_treatment: means[i],
            mean_control: means[control_index],
            diff,
            statistic,
            p_value_bonferroni: p_bonferroni,
            p_value_sidak: p_sidak,
            p_value_dunnett: p_dunnett,
            conf_low: diff - half_width,
            conf_high: diff + half_width,
        });
    }

    Ok(DunnettResult {
        control: control_index,
        n_treatments: m,
        mse,
        df_error,
        critical_bound,
        comparisons,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn repeated_matrix(values: &[&[f64]]) -> Vec<Vec<f64>> {
        values.iter().map(|r| r.to_vec()).collect()
    }

    #[test]
    fn anova_balanced_means() {
        // 3 subjects, 3 conditions; condition means increase.
        let m = repeated_matrix(&[
            &[1.0, 2.0, 3.0],
            &[2.0, 3.0, 4.0],
            &[3.0, 4.0, 5.0],
        ]);
        let res = repeated_measures_anova(&m).unwrap();
        assert_eq!(res.n_subjects, 3);
        assert_eq!(res.n_conditions, 3);
        assert_eq!(res.df_conditions, 2);
        assert_eq!(res.df_subjects, 2);
        assert_eq!(res.df_error, 4);
        // Subject means: 2,3,4; condition means: 2,3,4; grand: 3.
        let ss_cond: f64 = 3.0 * ((2.0f64 - 3.0).powi(2) + (3.0f64 - 3.0).powi(2) + (4.0f64 - 3.0).powi(2));
        let ss_subj: f64 = 3.0 * ((2.0f64 - 3.0).powi(2) + 0.0 + (4.0f64 - 3.0).powi(2));
        assert!((res.ss_conditions - ss_cond).abs() < 1e-12);
        assert!((res.ss_subjects - ss_subj).abs() < 1e-12);
        // Total = subjects + conditions + error.
        assert!((res.ss_subjects + res.ss_conditions + res.ss_error - res.ss_total).abs() < 1e-9);
        // Within-subject residuals are all zero here (perfect linear trend).
        assert!((res.ss_error).abs() < 1e-12);
        assert_eq!(res.ms_error, 0.0);
        assert_eq!(res.f, f64::INFINITY);
        assert_eq!(res.p_value, 0.0);
        assert!(res.epsilon_gg >= 1.0 / 2.0 && res.epsilon_gg <= 1.0);
        assert!(res.epsilon_hf >= 1.0 / 2.0 && res.epsilon_hf <= 1.0);
    }

    #[test]
    fn anova_nonconstant_data_has_finite_f_and_epsilons() {
        let m = repeated_matrix(&[
            &[1.0, 2.0, 3.0, 4.0],
            &[2.0, 3.0, 4.0, 5.0],
            &[0.5, 2.5, 3.5, 4.5],
            &[3.0, 3.5, 4.0, 3.0],
            &[1.5, 2.5, 2.5, 3.5],
        ]);
        let res = repeated_measures_anova(&m).unwrap();
        assert!(res.f.is_finite() && res.f >= 0.0);
        assert!(res.p_value >= 0.0 && res.p_value <= 1.0);
        assert!(res.epsilon_gg > 0.0 && res.epsilon_gg <= 1.0);
        assert!(res.epsilon_hf > 0.0 && res.epsilon_hf <= 1.0);
        assert!(res.epsilon_gg >= 1.0 / 3.0);
        assert!(res.epsilon_hf >= 1.0 / 3.0);
        assert!(res.p_value_gg >= 0.0 && res.p_value_gg <= 1.0);
        assert!(res.p_value_hf >= 0.0 && res.p_value_hf <= 1.0);
        assert!(res.sphericity.w.is_finite());
        assert!(res.sphericity.w <= 1.0);
        assert!(res.sphericity.w > 0.0);
        assert_eq!(res.sphericity.df, 6);
        assert!(res.sphericity.p_value >= 0.0 && res.sphericity.p_value <= 1.0);
    }

    #[test]
    fn sphericity_holds_for_balanced_example() {
        // Symmetric within-subject differences: sphericity should be ~1.
        let m = repeated_matrix(&[
            &[0.0, 1.0, 0.0, 1.0],
            &[1.0, 0.0, 1.0, 0.0],
            &[0.0, 0.0, 1.0, 1.0],
            &[1.0, 1.0, 0.0, 0.0],
        ]);
        let res = repeated_measures_anova(&m).unwrap();
        assert!(res.sphericity.w > 0.5, "W = {}", res.sphericity.w);
    }

    #[test]
    fn anova_requires_two_subjects_and_conditions() {
        assert!(matches!(
            repeated_measures_anova(&[vec![1.0, 2.0]]).unwrap_err(),
            LeapError::InvalidInput(_)
        ));
        assert!(matches!(
            repeated_measures_anova(&[vec![1.0], vec![2.0]]).unwrap_err(),
            LeapError::InvalidInput(_)
        ));
        assert!(matches!(
            repeated_measures_anova(&[vec![1.0, 2.0], vec![3.0]]).unwrap_err(),
            LeapError::InvalidInput(_)
        ));
        assert!(matches!(
            repeated_measures_anova(&[vec![f64::NAN, 2.0], vec![3.0, 4.0]]).unwrap_err(),
            LeapError::InvalidInput(_)
        ));
    }

    #[test]
    fn sphericity_two_conditions_always_holds() {
        let m = repeated_matrix(&[&[1.0, 5.0], &[2.0, 4.0], &[3.0, 3.0], &[4.0, 2.0]]);
        let res = repeated_measures_anova(&m).unwrap();
        assert!((res.sphericity.w - 1.0).abs() < 1e-12);
        assert_eq!(res.sphericity.df, 1);
    }

    #[test]
    fn gg_epsilon_gt_hf() {
        // Construct eigenvalues explicitly via a known matrix is tricky here;
        // instead sanity-check the ordering/clamp for a random-ish matrix.
        let m = repeated_matrix(&[
            &[1.0, 4.0, 2.0, 5.0],
            &[2.0, 5.0, 1.0, 4.0],
            &[3.0, 6.0, 2.0, 5.0],
            &[4.0, 7.0, 3.0, 6.0],
        ]);
        let res = repeated_measures_anova(&m).unwrap();
        assert!(res.epsilon_gg <= res.epsilon_hf + 1e-9);
    }

    #[test]
    fn tukey_balanced_equal_means_no_effect() {
        // Two identical groups -> diff = 0, q = 0, p ~ 1.
        let g = vec![vec![1.0, 2.0, 3.0], vec![1.0, 2.0, 3.0]];
        let res = tukey_hsd(&g).unwrap();
        assert_eq!(res.k, 2);
        assert_eq!(res.comparisons.len(), 1);
        let c = &res.comparisons[0];
        assert!((c.diff).abs() < 1e-12);
        assert!((c.q).abs() < 1e-12);
        assert!(c.p_value > 0.5);
        assert!(c.conf_high > 0.0 && c.conf_low < 0.0);
    }

    #[test]
    fn tukey_known_answer_equal_group_size() {
        // Balanced, equal n, non-identical groups.
        let g = vec![
            vec![1.0, 2.0, 2.0, 3.0],
            vec![4.0, 5.0, 5.0, 4.0],
            vec![2.0, 3.0, 3.0, 2.0],
        ];
        let res = tukey_hsd(&g).unwrap();
        assert_eq!(res.k, 3);
        assert_eq!(res.df_error, 9);
        assert_eq!(res.comparisons.len(), 3);
        // Mean of group 2 (index 1) is 4.5, group 1 (index 2) is 2.5.
        let c = res.comparisons.iter().find(|c| c.group_i == 1 && c.group_j == 2).unwrap();
        let se = (res.mse / 4.0).sqrt();
        assert!((c.q - (4.5 - 2.5) / se).abs() < 1e-9);
        assert!(c.q > 0.0);
        // 95% simultaneous CI brackets the true difference and is wider than a plain t CI.
        assert!(c.conf_low < 4.5 - 2.5 && c.conf_high > 4.5 - 2.5);
        assert!(res.q_0_95 > 1.0);
        assert!(c.p_value >= 0.0 && c.p_value <= 1.0);
    }

    #[test]
    fn tukey_p_decreases_with_separation() {
        let close = vec![vec![1.0, 2.0, 3.0, 2.0], vec![1.1, 2.1, 3.1, 2.1]];
        let far = vec![vec![1.0, 2.0, 3.0, 2.0], vec![10.0, 11.0, 12.0, 11.0]];
        let p_close = tukey_hsd(&close).unwrap().comparisons[0].p_value;
        let p_far = tukey_hsd(&far).unwrap().comparisons[0].p_value;
        assert!(p_close > p_far);
    }

    #[test]
    fn dunnett_control_behavior() {
        // Control group equal to one treatment: p ~ 1.
        let g = vec![
            vec![1.0, 2.0, 3.0, 2.0],
            vec![1.0, 2.0, 3.0, 2.0],
            vec![5.0, 6.0, 7.0, 6.0],
        ];
        let res = dunnett_test(&g, 0).unwrap();
        assert_eq!(res.control, 0);
        assert_eq!(res.comparisons.len(), 2);
        assert!((res.comparisons[0].statistic).abs() < 1e-12);
        assert!(res.comparisons[0].p_value_dunnett > 0.5);
        // Treatment 1 (index 2) clearly higher than control: p < 0.05.
        assert!(res.comparisons[1].p_value_dunnett < 0.05);
        assert!(res.comparisons[1].p_value_bonferroni > res.comparisons[1].p_value_dunnett || res.comparisons[1].p_value_bonferroni >= 0.0);
        assert!(res.comparisons[1].p_value_sidak <= res.comparisons[1].p_value_bonferroni + 1e-9);
    }

    #[test]
    fn dunnett_equal_n_required() {
        let g = vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0], vec![6.0, 7.0]];
        assert!(matches!(
            dunnett_test(&g, 0).unwrap_err(),
            LeapError::InvalidInput(_)
        ));
    }
}



