//! Process capability analysis (GPL-3.0-or-later).
//!
//! Normal-theory capability indices (Cp, Cpu, Cpl, Cpk, Cpm, Pp, Ppu, Ppl,
//! Ppk) with both within-subgroup (R-bar/d2, S-bar/c4, MR-bar/1.128) and
//! overall (sample) sigma estimates; exact chi-square CIs for Cp/Pp;
//! Bissell-style approximate CIs for Cpk/Ppk; observed and expected PPM
//! below LSL / above USL; and non-normal (ISO 22514) percentile capability.
//!
//! Numerical conventions:
//! - `mean` is the grand mean of all observations (subgroups or raw data).
//! - Within-subgroup sigma: `Rbar / d2(n)`, `Sbar / c4(n)`, `MRbar / 1.128`
//!   (n = 2 only for MR). Equal-sized subgroups are required.
//! - Cpm (Taguchi): `Cp` adjusted for off-target mean, using the standard
//!   Taguchi form `Cp * sqrt(sigma^2 / (sigma^2 + (mean - target)^2))`.
//! - Exact CI for Cp/Pp: `Cp_hat * sqrt(chi^2(alpha/2, df)/df)` ..
//!   `Cp_hat * sqrt(chi^2(1 - alpha/2, df)/df)` with `df = k*(n-1)`
//!   (subgroup sigma) or `df = n - 1` (overall sigma).
//! - Bissell-style approximate CI for Cpk/Ppk (delta method on ln index):
//!   `X * exp(+- z(1-alpha/2) * sqrt(Var(ln X)))` where
//!   `Var(ln X) = Var(mean)/(spec_dist)^2 + Var(sigma)/sigma^2`,
//!   `Var(mean) = sigma^2/n_eff`, `Var(sigma) = sigma^2/(2*df)`.
//! - Expected PPM uses the normal model with fitted mean/sigma; observed
//!   PPM is the empirical fraction of observations outside specs.
//! - Non-normal capability: Ppk = min((USL - Q50)/(Q99865 - Q50),
//!   (Q50 - LSL)/(Q50 - Q00135)); one-sided uses the available term(s).
//!   Quantiles come from the empirical distribution or from MLE-fitted
//!   Weibull/Lognormal distributions (positive data only).

use leap_core::LeapError;
use statrs::distribution::{ChiSquared, ContinuousCDF, Empirical, LogNormal, Normal, Weibull};

/// Specification limits. One or both must be present.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpecLimits {
    pub lsl: Option<f64>,
    pub usl: Option<f64>,
}

impl SpecLimits {
    pub fn new(lsl: Option<f64>, usl: Option<f64>) -> Result<Self, LeapError> {
        if lsl.is_none() && usl.is_none() {
            return Err(LeapError::InvalidInput("at least one spec limit required".into()));
        }
        for s in [lsl, usl].into_iter().flatten() {
            if !s.is_finite() {
                return Err(LeapError::InvalidInput("spec limits must be finite".into()));
            }
        }
        if let (Some(l), Some(u)) = (lsl, usl) {
            if l >= u {
                return Err(LeapError::InvalidInput("LSL must be < USL".into()));
            }
        }
        Ok(Self { lsl, usl })
    }

    pub fn both(&self) -> bool {
        self.lsl.is_some() && self.usl.is_some()
    }
}

/// Method for estimating within-subgroup sigma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigmaMethod {
    /// Range-based: `Rbar / d2(n)`
    Range,
    /// Standard-deviation-based: `Sbar / c4(n)`
    StdDev,
    /// Moving-range-based: `MRbar / 1.128` (subgroups of size 2 only)
    MovingRange,
}

/// d2 factors for range-based sigma estimation (subgroup size 2..=25).
const D2: [f64; 24] = [
    1.128, 1.693, 2.059, 2.326, 2.534, 2.704, 2.847, 2.970, 3.078, 3.173, 3.258, 3.336, 3.407,
    3.469, 3.572, 3.729, 3.858, 3.976, 4.086, 4.189, 4.287, 4.381, 4.472, 4.555,
];

/// c4 factors for standard-deviation-based sigma estimation (n = 2..=25).
const C4: [f64; 24] = [
    0.7979, 0.8862, 0.9213, 0.9400, 0.9515, 0.9594, 0.9650, 0.9693, 0.9727, 0.9754, 0.9776, 0.9794,
    0.9810, 0.9823, 0.9835, 0.9845, 0.9854, 0.9862, 0.9869, 0.9876, 0.9882, 0.9887, 0.9893,
    0.9897,
];

fn d2(n: usize) -> Result<f64, LeapError> {
    if n < 2 || n > 25 {
        return Err(LeapError::InvalidInput(format!(
            "subgroup size {n} out of supported range (2..=25)"
        )));
    }
    Ok(D2[n - 2])
}

fn c4(n: usize) -> Result<f64, LeapError> {
    if n < 2 || n > 25 {
        return Err(LeapError::InvalidInput(format!(
            "subgroup size {n} out of supported range (2..=25)"
        )));
    }
    Ok(C4[n - 2])
}

fn mean_sd(xs: &[f64]) -> (f64, f64) {
    let n = xs.len();
    let mean = xs.iter().sum::<f64>() / n as f64;
    let var = if n >= 2 {
        xs.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64
    } else {
        f64::NAN
    };
    (mean, var.sqrt())
}

/// Estimate within-subgroup sigma and return (sigma, k, n_subgroups, n_per_subgroup).
fn within_sigma(
    subgroups: &[Vec<f64>],
    method: SigmaMethod,
) -> Result<(f64, usize, usize, f64), LeapError> {
    if subgroups.is_empty() {
        return Err(LeapError::InvalidInput("at least one subgroup required".into()));
    }
    let n = subgroups[0].len();
    if n < 2 {
        return Err(LeapError::InvalidInput("subgroups must have size >= 2".into()));
    }
    for g in subgroups.iter() {
        if g.len() != n {
            return Err(LeapError::InvalidInput(
                "subgroups must all have the same size".into(),
            ));
        }
        for &x in g {
            if !x.is_finite() {
                return Err(LeapError::InvalidInput("non-finite value in subgroup".into()));
            }
        }
    }
    let k = subgroups.len();
    let sigma = match method {
        SigmaMethod::Range => {
            let rbar = subgroups
                .iter()
                .map(|g| {
                    let mx = g.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                    let mn = g.iter().cloned().fold(f64::INFINITY, f64::min);
                    mx - mn
                })
                .sum::<f64>()
                / k as f64;
            rbar / d2(n)?
        }
        SigmaMethod::StdDev => {
            let sbar = subgroups
                .iter()
                .map(|g| mean_sd(g).1)
                .sum::<f64>()
                / k as f64;
            sbar / c4(n)?
        }
        SigmaMethod::MovingRange => {
            if n != 2 {
                return Err(LeapError::InvalidInput(
                    "moving-range sigma requires subgroups of size 2".into(),
                ));
            }
            let mrbar = subgroups
                .iter()
                .map(|g| (g[1] - g[0]).abs())
                .sum::<f64>()
                / k as f64;
            mrbar / 1.128
        }
    };
    Ok((sigma, k, n, k as f64))
}

/// Outcome of within-subgroup (Cp-family) normal-theory capability calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalCapability {
    /// Grand mean of all observations.
    pub mean: f64,
    /// Estimated sigma used for the index.
    pub sigma: f64,
    /// Two-sided index Cp = (USL - LSL)/(6*sigma).
    pub cp: Option<f64>,
    /// Upper index Cpu = (USL - mean)/(3*sigma).
    pub cpu: Option<f64>,
    /// Lower index Cpl = (mean - LSL)/(3*sigma).
    pub cpl: Option<f64>,
    /// Cpk = min(available indices).
    pub cpk: Option<f64>,
    /// Taguchi Cpm (requires both specs and a target).
    pub cpm: Option<f64>,
    /// Exact chi-square CI for Cp (95%), if Cp is defined; `df = k*(n-1)`.
    pub cp_exact_ci: Option<(f64, f64)>,
    /// Bissell-style approximate CI for Cpk (95%), if Cpk is defined.
    pub cpk_approx_ci: Option<(f64, f64)>,
}

/// Outcome of overall (overall-sigma / Pp-family) normal-theory capability calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverallCapability {
    /// Grand mean of all observations.
    pub mean: f64,
    /// Estimated overall (sample) sigma used for the index.
    pub sigma: f64,
    /// Two-sided index Pp = (USL - LSL)/(6*sigma).
    pub pp: Option<f64>,
    /// Upper index Ppu = (USL - mean)/(3*sigma).
    pub ppu: Option<f64>,
    /// Lower index Ppl = (mean - LSL)/(3*sigma).
    pub ppl: Option<f64>,
    /// Ppk = min(available indices).
    pub ppk: Option<f64>,
    /// Taguchi Ppm (requires both specs and a target).
    pub ppm: Option<f64>,
    /// Exact chi-square CI for Pp (95%), if Pp is defined; `df = n - 1`.
    pub pp_exact_ci: Option<(f64, f64)>,
    /// Bissell-style approximate CI for Ppk (95%), if Ppk is defined.
    pub ppk_approx_ci: Option<(f64, f64)>,
}

fn indices(mean: f64, sigma: f64, spec: &SpecLimits, target: Option<f64>) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    if sigma <= 0.0 || !sigma.is_finite() {
        return (None, None, None, None, None);
    }
    let cp = if spec.both() {
        Some((spec.usl.unwrap() - spec.lsl.unwrap()) / (6.0 * sigma))
    } else {
        None
    };
    let cpu = spec.usl.map(|u| (u - mean) / (3.0 * sigma));
    let cpl = spec.lsl.map(|l| (mean - l) / (3.0 * sigma));
    let cpk = match (cpu, cpl) {
        (Some(u), Some(l)) => Some(u.min(l)),
        (Some(u), None) => Some(u),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    };
    let cpm = if spec.both() {
        if let Some(t) = target {
            let cp_val = cp.unwrap();
            let adj = (sigma * sigma) / (sigma * sigma + (mean - t) * (mean - t));
            Some(cp_val * adj.sqrt())
        } else {
            None
        }
    } else {
        None
    };
    (cp, cpu, cpl, cpk, cpm)
}

fn chi_square_ci_bounds(index: f64, df: f64, alpha: f64) -> (f64, f64) {
    let lo = ChiSquared::new(df).unwrap().inverse_cdf(alpha / 2.0);
    let hi = ChiSquared::new(df).unwrap().inverse_cdf(1.0 - alpha / 2.0);
    (index * (lo / df).sqrt(), index * (hi / df).sqrt())
}

fn bissell_approx_ci(
    index: f64,
    _mean: f64,
    sigma: f64,
    spec_dist: f64,
    n_eff: f64,
    df: f64,
    alpha: f64,
) -> Option<(f64, f64)> {
    if spec_dist <= 0.0 || index <= 0.0 || df < 1.0 {
        return None;
    }
    let z = Normal::new(0.0, 1.0)
        .unwrap()
        .inverse_cdf(1.0 - alpha / 2.0);
    let var_ln = (sigma * sigma / n_eff) / (spec_dist * spec_dist)
        + (sigma * sigma / (2.0 * df)) / (sigma * sigma);
    let half = z * var_ln.sqrt();
    Some((index * (-half).exp(), index * half.exp()))
}

struct CapabilityCore {
    two_sided: Option<f64>,
    upper: Option<f64>,
    lower: Option<f64>,
    min_index: Option<f64>,
    cpm: Option<f64>,
    exact_ci: Option<(f64, f64)>,
    approx_ci: Option<(f64, f64)>,
}

fn capability_core(
    mean: f64,
    sigma: f64,
    spec: &SpecLimits,
    target: Option<f64>,
    df: f64,
    n_eff: f64,
) -> CapabilityCore {
    let (two_sided, upper, lower, min_index, cpm) = indices(mean, sigma, spec, target);
    let alpha = 0.05;
    let exact_ci = two_sided.map(|c| chi_square_ci_bounds(c, df, alpha));
    let approx_ci = min_index.and_then(|k| {
        // spec_dist = distance from mean to the binding spec (the one used by min())
        let dist_usl = spec.usl.map(|u| (u - mean).abs());
        let dist_lsl = spec.lsl.map(|l| (mean - l).abs());
        let d = if let (Some(du), Some(dl)) = (dist_usl, dist_lsl) {
            du.min(dl)
        } else {
            dist_usl.or(dist_lsl).unwrap_or(0.0)
        };
        bissell_approx_ci(k, mean, sigma, d, n_eff, df, alpha)
    });
    CapabilityCore {
        two_sided,
        upper,
        lower,
        min_index,
        cpm,
        exact_ci,
        approx_ci,
    }
}

fn capability_common(
    mean: f64,
    sigma: f64,
    spec: &SpecLimits,
    target: Option<f64>,
    df: f64,
    n_eff: f64,
) -> NormalCapability {
    let core = capability_core(mean, sigma, spec, target, df, n_eff);
    NormalCapability {
        mean,
        sigma,
        cp: core.two_sided,
        cpu: core.upper,
        cpl: core.lower,
        cpk: core.min_index,
        cpm: core.cpm,
        cp_exact_ci: core.exact_ci,
        cpk_approx_ci: core.approx_ci,
    }
}

fn overall_common(
    mean: f64,
    sigma: f64,
    spec: &SpecLimits,
    target: Option<f64>,
    df: f64,
    n_eff: f64,
) -> OverallCapability {
    let core = capability_core(mean, sigma, spec, target, df, n_eff);
    OverallCapability {
        mean,
        sigma,
        pp: core.two_sided,
        ppu: core.upper,
        ppl: core.lower,
        ppk: core.min_index,
        ppm: core.cpm,
        pp_exact_ci: core.exact_ci,
        ppk_approx_ci: core.approx_ci,
    }
}

/// Within-subgroup capability analysis.
///
/// Indices are labeled Cp/Cpu/Cpl/Cpk/Cpm; the exact CI for Cp uses
/// `df = k*(n-1)` (k subgroups of size n) and the Bissell CI for Cpk uses
/// `n_eff = total observations`.
///
/// Errors: `InvalidInput` for empty/unequal/non-finite subgroups, out-of-range
/// subgroup size for moving-range method, or zero sigma.
pub fn within_subgroup_capability(
    subgroups: &[Vec<f64>],
    method: SigmaMethod,
    spec: &SpecLimits,
    target: Option<f64>,
) -> Result<NormalCapability, LeapError> {
    let (sigma, k, n, _) = within_sigma(subgroups, method)?;
    let all: Vec<f64> = subgroups.iter().flatten().copied().collect();
    let mean = all.iter().sum::<f64>() / all.len() as f64;
    let df = (k * (n - 1)) as f64;
    let n_eff = all.len() as f64;
    Ok(capability_common(mean, sigma, spec, target, df, n_eff))
}

/// Overall capability analysis using sample sigma from raw data.
///
/// Indices are labeled Pp/Ppu/Ppl/Ppk/Ppm; the exact CI for Pp uses
/// `df = n - 1` and the Bissell CI for Ppk uses `n_eff = n`.
pub fn overall_capability(
    data: &[f64],
    spec: &SpecLimits,
    target: Option<f64>,
) -> Result<OverallCapability, LeapError> {
    if data.is_empty() {
        return Err(LeapError::InvalidInput("at least one data point required".into()));
    }
    for &x in data {
        if !x.is_finite() {
            return Err(LeapError::InvalidInput("non-finite value in data".into()));
        }
    }
    if data.len() < 2 {
        return Err(LeapError::InsufficientData("need >= 2 data points for sigma".into()));
    }
    let (mean, sd) = mean_sd(data);
    let df = (data.len() - 1) as f64;
    let n_eff = data.len() as f64;
    Ok(overall_common(mean, sd, spec, target, df, n_eff))
}

/// Expected and observed PPM outside specification limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PpmEstimate {
    /// Expected PPM below LSL (normal model).
    pub expected_below: Option<f64>,
    /// Expected PPM above USL (normal model).
    pub expected_above: Option<f64>,
    /// Expected total PPM.
    pub expected_total: Option<f64>,
    /// Observed PPM below LSL.
    pub observed_below: Option<f64>,
    /// Observed PPM above USL.
    pub observed_above: Option<f64>,
    /// Observed total PPM.
    pub observed_total: Option<f64>,
}

/// PPM below LSL / above USL for a dataset, expected under a normal model
/// (with `mean`/`sigma`) and observed empirically.
pub fn ppm(
    data: &[f64],
    mean: f64,
    sigma: f64,
    spec: &SpecLimits,
) -> Result<PpmEstimate, LeapError> {
    if data.is_empty() {
        return Err(LeapError::InvalidInput("at least one data point required".into()));
    }
    for &x in data {
        if !x.is_finite() {
            return Err(LeapError::InvalidInput("non-finite value in data".into()));
        }
    }
    let n = data.len() as f64;
    let normal = Normal::new(mean, sigma)
        .map_err(|e| LeapError::Numerical(format!("invalid normal model: {e}")))?;
    let expected_below = spec.lsl.map(|l| normal.cdf(l) * 1_000_000.0);
    let expected_above = spec.usl.map(|u| normal.sf(u) * 1_000_000.0);
    let observed_below = spec.lsl.map(|l| {
        data.iter().filter(|&&x| x < l).count() as f64 / n * 1_000_000.0
    });
    let observed_above = spec.usl.map(|u| {
        data.iter().filter(|&&x| x > u).count() as f64 / n * 1_000_000.0
    });
    let expected_total = if spec.both() {
        Some(expected_below.unwrap() + expected_above.unwrap())
    } else if spec.lsl.is_some() {
        expected_below
    } else {
        expected_above
    };
    let observed_total = if spec.both() {
        Some(observed_below.unwrap() + observed_above.unwrap())
    } else if spec.lsl.is_some() {
        observed_below
    } else {
        observed_above
    };
    Ok(PpmEstimate {
        expected_below,
        expected_above,
        expected_total,
        observed_below,
        observed_above,
        observed_total,
    })
}

/// Distribution used for non-normal quantiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonNormalModel {
    /// Empirical quantiles of the data.
    Empirical,
    /// MLE-fitted two-parameter Weibull (data must be strictly positive).
    Weibull,
    /// MLE-fitted lognormal (data must be strictly positive).
    Lognormal,
}

/// Result of non-normal (ISO 22514) percentile capability analysis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NonNormalCapability {
    pub q00135: f64,
    pub q50: f64,
    pub q99865: f64,
    /// Ppk = min of available one-sided terms.
    pub ppk: Option<f64>,
    /// Up index part (USL) or None if no USL.
    pub upu: Option<f64>,
    /// Low index part (LSL) or None if no LSL.
    pub ppl: Option<f64>,
}

fn weibull_quantiles(shape: f64, scale: f64, ps: &[f64]) -> Vec<f64> {
    let w = Weibull::new(shape, scale).unwrap();
    ps.iter().map(|&p| w.inverse_cdf(p)).collect()
}

fn lognormal_quantiles(location: f64, scale: f64, ps: &[f64]) -> Vec<f64> {
    let ln = LogNormal::new(location, scale).unwrap();
    ps.iter().map(|&p| ln.inverse_cdf(p)).collect()
}

/// MLE fit of two-parameter Weibull. Returns (shape, scale).
fn fit_weibull(data: &[f64]) -> Result<(f64, f64), LeapError> {
    let n = data.len();
    let mut k = 1.0;
    for _ in 0..200 {
        let lam = (data.iter().map(|&x| x.powf(k)).sum::<f64>() / n as f64).powf(1.0 / k);
        // g(k) = n/k + sum(ln x_i - ln lam) - sum((x_i/lam)^k * ln(x_i/lam))
        let sum_ln_ratio: f64 = data.iter().map(|&x| x.ln() - lam.ln()).sum();
        let sum_term: f64 = data
            .iter()
            .map(|&x| (x / lam).powf(k) * (x.ln() - lam.ln()))
            .sum();
        let g = n as f64 / k + sum_ln_ratio - sum_term;
        if g.abs() < 1e-12 {
            return Ok((k, lam));
        }
        // numerical derivative
        let dk = 1e-6;
        let lam_plus = (data.iter().map(|&x| x.powf(k + dk)).sum::<f64>() / n as f64).powf(1.0 / (k + dk));
        let sum_ln_ratio_p: f64 = data.iter().map(|&x| x.ln() - lam_plus.ln()).sum();
        let sum_term_p: f64 = data
            .iter()
            .map(|&x| (x / lam_plus).powf(k + dk) * (x.ln() - lam_plus.ln()))
            .sum();
        let g_plus = n as f64 / (k + dk) + sum_ln_ratio_p - sum_term_p;
        let deriv = (g_plus - g) / dk;
        if deriv.abs() < 1e-14 {
            break;
        }
        let new_k = k - g / deriv;
        if new_k <= 0.0 {
            return Err(LeapError::ConvergenceFailure("weibull fit diverged".into()));
        }
        k = new_k;
    }
    let lam = (data.iter().map(|&x| x.powf(k)).sum::<f64>() / n as f64).powf(1.0 / k);
    Ok((k, lam))
}

/// MLE fit of two-parameter lognormal. Returns (location, scale).
fn fit_lognormal(data: &[f64]) -> Result<(f64, f64), LeapError> {
    let n = data.len() as f64;
    let mu = data.iter().map(|&x| x.ln()).sum::<f64>() / n;
    let var = data.iter().map(|&x| (x.ln() - mu).powi(2)).sum::<f64>() / n;
    Ok((mu, var.sqrt()))
}

/// Pure ISO-22514 index terms from fixed quantiles.
fn iso_terms(spec: &SpecLimits, q00135: f64, q50: f64, q99865: f64) -> (Option<f64>, Option<f64>, Option<f64>) {
    let upu = spec.usl.map(|u| (u - q50) / (q99865 - q50));
    let ppl = spec.lsl.map(|l| (q50 - l) / (q50 - q00135));
    let ppk = match (upu, ppl) {
        (Some(u), Some(l)) => Some(u.min(l)),
        (Some(u), None) => Some(u),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    };
    (upu, ppl, ppk)
}

/// Non-normal (ISO 22514) percentile capability.
///
/// `data` must be strictly positive for Weibull/Lognormal fits;
/// Empirical requires >= 3 points.
pub fn non_normal_capability(
    data: &[f64],
    spec: &SpecLimits,
    model: NonNormalModel,
) -> Result<NonNormalCapability, LeapError> {
    if data.is_empty() {
        return Err(LeapError::InvalidInput("at least one data point required".into()));
    }
    for &x in data {
        if !x.is_finite() {
            return Err(LeapError::InvalidInput("non-finite value in data".into()));
        }
    }
    let ps = [0.00135, 0.5, 0.99865];
    let quantiles = match model {
        NonNormalModel::Empirical => {
            if data.len() < 3 {
                return Err(LeapError::InsufficientData(
                    "empirical quantiles need >= 3 data points".into(),
                ));
            }
            let mut ec = Empirical::new().unwrap();
            for &x in data {
                ec.add(x);
            }
            ps.iter().map(|&p| ec.inverse_cdf(p)).collect()
        }
        NonNormalModel::Weibull => {
            if data.iter().any(|&x| x <= 0.0) {
                return Err(LeapError::InvalidInput(
                    "weibull requires strictly positive data".into(),
                ));
            }
            let (k, lam) = fit_weibull(data)?;
            weibull_quantiles(k, lam, &ps)
        }
        NonNormalModel::Lognormal => {
            if data.iter().any(|&x| x <= 0.0) {
                return Err(LeapError::InvalidInput(
                    "lognormal requires strictly positive data".into(),
                ));
            }
            let (mu, sigma) = fit_lognormal(data)?;
            lognormal_quantiles(mu, sigma, &ps)
        }
    };
    let (q00135, q50, q99865) = (quantiles[0], quantiles[1], quantiles[2]);
    let (upu, ppl, ppk) = iso_terms(spec, q00135, q50, q99865);
    Ok(NonNormalCapability { q00135, q50, q99865, ppk, upu, ppl })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_both() -> SpecLimits {
        SpecLimits::new(Some(90.0), Some(110.0)).unwrap()
    }

    #[test]
    fn cp_simple_normal() {
        // mean=100, sigma=2 -> Cp=(110-90)/(12)=1.6667
        let data = vec![100.0; 10]; // zero variance; use manual call instead
        let _ = data;
        let nc = capability_common(100.0, 2.0, &spec_both(), Some(100.0), 9.0, 10.0);
        assert!((nc.cp.unwrap() - 20.0 / 12.0).abs() < 1e-12);
        assert!((nc.cpu.unwrap() - 10.0 / 6.0).abs() < 1e-12);
        assert!((nc.cpl.unwrap() - 10.0 / 6.0).abs() < 1e-12);
        assert!((nc.cpk.unwrap() - 10.0 / 6.0).abs() < 1e-12);
        assert!((nc.cpm.unwrap() - 20.0 / 12.0).abs() < 1e-12);
    }

    #[test]
    fn one_sided() {
        let spec = SpecLimits::new(Some(50.0), None).unwrap();
        let nc = capability_common(60.0, 2.0, &spec, None, 9.0, 10.0);
        assert!(nc.cp.is_none());
        assert!(nc.cpu.is_none());
        assert!((nc.cpl.unwrap() - 10.0 / 6.0).abs() < 1e-12);
        assert!((nc.cpk.unwrap() - 10.0 / 6.0).abs() < 1e-12);
        let spec2 = SpecLimits::new(None, Some(120.0)).unwrap();
        let nc2 = capability_common(60.0, 2.0, &spec2, None, 9.0, 10.0);
        assert!((nc2.cpu.unwrap() - 60.0 / 6.0).abs() < 1e-12);
        assert!(nc2.cpl.is_none());
    }

    #[test]
    fn overall_capability_matches_sample_sd() {
        let data = vec![10.0, 12.0, 11.0, 13.0, 12.0, 10.0, 11.0];
        let nc = overall_capability(&data, &spec_both(), None).unwrap();
        let (mean, sd) = mean_sd(&data);
        assert!((nc.mean - mean).abs() < 1e-12);
        assert!((nc.sigma - sd).abs() < 1e-12);
        assert!(nc.pp.is_some());
        assert!(nc.pp_exact_ci.is_some());
        let ci = nc.pp_exact_ci.unwrap();
        assert!(ci.0 < nc.pp.unwrap() && nc.pp.unwrap() < ci.1);
    }

    #[test]
    fn overall_pp_exact_values() {
        // data [1,2,3]: mean=2, sample sd=1, df=2, spec LSL=0 USL=8
        let data = vec![1.0, 2.0, 3.0];
        let spec = SpecLimits::new(Some(0.0), Some(8.0)).unwrap();
        let nc = overall_capability(&data, &spec, None).unwrap();
        assert!((nc.mean - 2.0).abs() < 1e-12);
        assert!((nc.sigma - 1.0).abs() < 1e-12);
        assert!((nc.pp.unwrap() - 8.0 / 6.0).abs() < 1e-12);
        assert!((nc.ppu.unwrap() - 2.0).abs() < 1e-12);
        assert!((nc.ppl.unwrap() - 2.0 / 3.0).abs() < 1e-12);
        assert!((nc.ppk.unwrap() - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn overall_pp_exact_ci_uses_df_n_minus_1() {
        // data [1,2,3]: df = 2; known chi-square quantiles (df=2):
        // chi2(0.025) = 0.050635615968579795, chi2(0.975) = 7.3777589082278725 (analytic: -2*ln(1-p) for df=2)
        let data = vec![1.0, 2.0, 3.0];
        let spec = SpecLimits::new(Some(0.0), Some(8.0)).unwrap();
        let nc = overall_capability(&data, &spec, None).unwrap();
        let pp = nc.pp.unwrap();
        let lower = pp * (0.050635615968579795_f64 / 2.0).sqrt();
        let upper = pp * (7.377758908227873_f64 / 2.0).sqrt();
        let (lo, hi) = nc.pp_exact_ci.unwrap();
        assert!((lo - lower).abs() < 1e-10);
        assert!((hi - upper).abs() < 1e-10);
    }

    #[test]
    fn cp_exact_ci_uses_df_k_times_n_minus_1() {
        // Two subgroups of size 4: df = 2*3 = 6
        let subgroups = vec![vec![10.0, 11.0, 12.0, 13.0], vec![10.5, 11.5, 12.5, 13.5]];
        let spec = SpecLimits::new(Some(0.0), Some(20.0)).unwrap();
        let nc = within_subgroup_capability(&subgroups, SigmaMethod::StdDev, &spec, None).unwrap();
        let cp = nc.cp.unwrap();
        // compute bounds directly via statrs
        let chi = ChiSquared::new(6.0).unwrap();
        let lower = cp * (chi.inverse_cdf(0.025) / 6.0).sqrt();
        let upper = cp * (chi.inverse_cdf(0.975) / 6.0).sqrt();
        let (lo, hi) = nc.cp_exact_ci.unwrap();
        assert!((lo - lower).abs() < 1e-12);
        assert!((hi - upper).abs() < 1e-12);
    }

    #[test]
    fn bissell_approx_ci_exact_bounds() {
        // mean=100, sigma=2, spec_dist=5 (mean 5 below USL=105), n_eff=10, df=9, alpha=0.05
        let (lower, upper) = bissell_approx_ci(1.5, 100.0, 2.0, 5.0, 10.0, 9.0, 0.05).unwrap();
        let z = 1.959_963_984_540_054_f64;
        let var_ln: f64 = (4.0 / 10.0) / 25.0 + 1.0 / 18.0;
        let half = z * var_ln.sqrt();
        assert!((lower - 1.5 * (-half).exp()).abs() < 1e-12);
        assert!((upper - 1.5 * half.exp()).abs() < 1e-12);
        // non-0.05 alpha is honoured (uses inverse normal CDF at 1 - alpha/2)
        let (l2, u2) = bissell_approx_ci(1.5, 100.0, 2.0, 5.0, 10.0, 9.0, 0.10).unwrap();
        let z2 = 1.644_853_626_951_472_2_f64; // Phi^{-1}(0.95)
        let half2 = z2 * var_ln.sqrt();
        assert!((l2 - 1.5 * (-half2).exp()).abs() < 1e-12);
        assert!((u2 - 1.5 * half2.exp()).abs() < 1e-12);
    }

    #[test]
    fn ppm_exact_expected_normal_values() {
        // mean=100, sigma=2, LSL=92, USL=108 -> z=-4 both sides
        let data = vec![100.0; 3];
        let spec = SpecLimits::new(Some(92.0), Some(108.0)).unwrap();
        let p = ppm(&data, 100.0, 2.0, &spec).unwrap();
        // Phi(-4) = 0.000031671...
        let expected = 0.000031671_f64 * 1_000_000.0;
        assert!((p.expected_below.unwrap() - expected).abs() < 0.01);
        assert!((p.expected_above.unwrap() - expected).abs() < 0.01);
        assert!((p.expected_total.unwrap() - 2.0 * expected).abs() < 0.05);
    }

    #[test]
    fn iso_terms_fixed_quantiles_exact() {
        let spec = SpecLimits::new(Some(95.0), Some(105.0)).unwrap();
        let (upu, ppl, ppk) = iso_terms(&spec, 90.0, 100.0, 110.0);
        assert!((upu.unwrap() - 0.5).abs() < 1e-12);
        assert!((ppl.unwrap() - 0.5).abs() < 1e-12);
        assert!((ppk.unwrap() - 0.5).abs() < 1e-12);
    }

    #[test]
    fn iso_terms_one_sided_exact() {
        let spec = SpecLimits::new(None, Some(105.0)).unwrap();
        let (upu, ppl, ppk) = iso_terms(&spec, 90.0, 100.0, 110.0);
        assert!((upu.unwrap() - 0.5).abs() < 1e-12);
        assert!(ppl.is_none());
        assert!((ppk.unwrap() - 0.5).abs() < 1e-12);
        let spec2 = SpecLimits::new(Some(95.0), None).unwrap();
        let (upu2, ppl2, ppk2) = iso_terms(&spec2, 90.0, 100.0, 110.0);
        assert!(upu2.is_none());
        assert!((ppl2.unwrap() - 0.5).abs() < 1e-12);
        assert!((ppk2.unwrap() - 0.5).abs() < 1e-12);
    }

#[test]
fn dbg_chi() {
    let chi = ChiSquared::new(2.0).unwrap();
    println!("lo={:.17} hi={:.17}", chi.inverse_cdf(0.025), chi.inverse_cdf(0.975));
    let data = vec![1.0, 2.0, 3.0];
    let spec = SpecLimits::new(Some(0.0), Some(8.0)).unwrap();
    let nc = overall_capability(&data, &spec, None).unwrap();
    println!("ci={:?} pp={}", nc.pp_exact_ci, nc.pp.unwrap());
}

    #[test]
    fn subgroup_sigma_range() {
        // subgroup size 4, Rbar = 2.0 -> sigma = 2/2.059
        let subgroups = vec![vec![10.0, 12.0, 11.0, 12.5], vec![10.0, 11.0, 10.5, 12.0]];
        let (sigma, _, _, _) = within_sigma(&subgroups, SigmaMethod::Range).unwrap();
        // Rbar = (2.5 + 2.0)/2 = 2.25
        assert!((sigma - 2.25 / 2.059).abs() < 1e-3);
    }

    #[test]
    fn subgroup_sigma_moving_range_two() {
        let subgroups = vec![vec![10.0, 11.0], vec![11.0, 9.0]];
        let (sigma, _, _, _) = within_sigma(&subgroups, SigmaMethod::MovingRange).unwrap();
        // MRbar = (1 + 2)/2 = 1.5
        assert!((sigma - 1.5 / 1.128).abs() < 1e-12);
    }

    #[test]
    fn subgroup_sigma_rejects_moving_range_size_3() {
        let subgroups = vec![vec![1.0, 2.0, 3.0]];
        assert!(within_sigma(&subgroups, SigmaMethod::MovingRange).is_err());
    }

    #[test]
    fn ppm_observed_expected_normal() {
        let data = vec![10.0, 10.1, 9.9, 10.05, 9.95];
        let mean = data.iter().sum::<f64>() / 5.0;
        let (_, sd) = mean_sd(&data);
        let spec = SpecLimits::new(Some(9.0), Some(11.0)).unwrap();
        let p = ppm(&data, mean, sd, &spec).unwrap();
        assert_eq!(p.observed_below.unwrap(), 0.0);
        assert!(p.expected_below.unwrap() > 0.0);
        assert!(p.expected_total.unwrap() > 0.0);
    }

    #[test]
    fn non_normal_empirical_symmetric_data() {
        // 19 points uniform on [1,19]; empirical quantiles
        let data: Vec<f64> = (1..=19).map(|x| x as f64).collect();
        let spec = SpecLimits::new(Some(2.0), Some(18.0)).unwrap();
        let nc = non_normal_capability(&data, &spec, NonNormalModel::Empirical).unwrap();
        assert!(nc.q50 < nc.q99865);
        assert!(nc.q00135 < nc.q50);
        assert!(nc.ppk.is_some());
    }

    #[test]
    fn non_normal_weibull_fit_positive() {
        let data = vec![1.0, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 5.5, 6.0, 7.0];
        let spec = SpecLimits::new(Some(0.5), Some(8.0)).unwrap();
        let nc = non_normal_capability(&data, &spec, NonNormalModel::Weibull).unwrap();
        assert!(nc.q99865 > nc.q50);
        assert!(nc.q50 > nc.q00135);
        assert!(nc.ppk.unwrap().is_finite());
    }

    #[test]
    fn non_normal_lognormal_fit_positive() {
        let data = vec![1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0];
        let spec = SpecLimits::new(Some(0.5), Some(7.0)).unwrap();
        let nc = non_normal_capability(&data, &spec, NonNormalModel::Lognormal).unwrap();
        assert!(nc.q99865 > nc.q50);
        assert!(nc.ppk.unwrap().is_finite());
    }
}
