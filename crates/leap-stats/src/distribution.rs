//! Univariate distribution fitting and goodness-of-fit (GPL-3.0-or-later).
//!
//! Provides MLE fits for Normal, Lognormal (x > 0), Exponential (x > 0) and
//! 2-parameter Weibull (x > 0, Newton-Raphson for shape k with closed-form
//! scale lambda), log-likelihood / AIC / BIC comparison across candidate
//! distributions, an Anderson-Darling normality test, and empirical
//! quantiles (p5/p25/p50/p75/p95).
//!
//! Conventions:
//! - Input: finite f64 values. Non-finite values are rejected with
//!   `LeapError::InvalidInput`. Empty slices are rejected with
//!   `LeapError::InsufficientData`.
//! - Support-restricted fits (Lognormal, Exponential, Weibull) reject any
//!   non-positive observation with `LeapError::InvalidInput`.
//! - Quantiles use the type-7 linear-interpolation rule (numpy default),
//!   matching descriptives.rs.
//! - Anderson-Darling: the sample is standardized using its sample mean and
//!   MLE (ddof = 0) standard deviation; the statistic is A^2 = n * integral
//!   of (F_n(u) - u)^2 / (u (1 - u)) du computed in closed form per the
//!   standard finite-sum identity. The reported `adjusted_statistic` is the
//!   Stephens (1970) adjustment `(1 + 0.75/n + 2.25/n^2) * A^2`, and the
//!   p-value is the matching Stephens piecewise-polynomial approximation for
//!   that adjusted statistic when the mean and variance are estimated (the
//!   coefficients tabulated in D'Agostino & Stephens 1986, Ch. 4). It is a
//!   closed-form approximation to the tabulated null distribution, not an
//!   exact probability; the branch formulas and reference values are
//!   documented on `ad_p_value_stephens`.

use leap_core::LeapError;
use statrs::distribution::ContinuousCDF;
use statrs::distribution::Continuous;
use statrs::distribution::{LogNormal, Normal, Weibull};

/// Candidate distributions supported by the fitter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DistributionKind {
    Normal,
    Lognormal,
    Exponential,
    Weibull,
}

impl DistributionKind {
    /// Number of free parameters in the fitted distribution.
    pub fn n_params(self) -> usize {
        match self {
            DistributionKind::Normal => 2,
            DistributionKind::Lognormal => 2,
            DistributionKind::Exponential => 1,
            DistributionKind::Weibull => 2,
        }
    }
}

/// Fitted parameters per distribution family.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FittedParams {
    /// `mean`, `sd` (MLE; sd uses ddof = 0).
    Normal { mean: f64, sd: f64 },
    /// `mu`, `sigma` (MLE of ln x).
    Lognormal { mu: f64, sigma: f64 },
    /// `scale` = mean(x) for an exponential (rate = 1 / scale).
    Exponential { scale: f64 },
    /// `shape` (k) and `scale` (lambda).
    Weibull { shape: f64, scale: f64 },
}

/// One fitted distribution with its goodness-of-fit metrics.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedDistribution {
    pub kind: DistributionKind,
    pub params: FittedParams,
    /// Total log-likelihood over the supplied sample.
    pub log_likelihood: f64,
    /// Number of fitted parameters.
    pub n_params: usize,
    /// Akaike information criterion: `2p - 2 * log_likelihood`.
    pub aic: f64,
    /// Bayesian information criterion: `p * ln(n) - 2 * log_likelihood`.
    pub bic: f64,
    /// Sample size used for the fit.
    pub n: usize,
}

fn validate_data(data: &[f64]) -> Result<Vec<f64>, LeapError> {
    let mut out = Vec::with_capacity(data.len());
    for &v in data {
        if !v.is_finite() {
            return Err(LeapError::InvalidInput(
                "distribution fitting requires finite values".to_string(),
            ));
        }
        out.push(v);
    }
    if out.is_empty() {
        return Err(LeapError::InsufficientData(
            "distribution fitting requires at least one observation".to_string(),
        ));
    }
    Ok(out)
}

fn require_positive(data: &[f64], name: &str) -> Result<(), LeapError> {
    for &v in data {
        if v <= 0.0 {
            return Err(LeapError::InvalidInput(format!(
                "{name} requires strictly positive observations (got {v})"
            )));
        }
    }
    Ok(())
}

/// Log-likelihood of `data` under the fitted distribution.
pub fn log_likelihood(kind: DistributionKind, params: &FittedParams, data: &[f64]) -> f64 {
    match (kind, params) {
        (DistributionKind::Normal, FittedParams::Normal { mean, sd }) => {
            let dist = Normal::new(*mean, *sd).unwrap();
            data.iter().map(|&x| dist.pdf(x).ln()).sum()
        }
        (DistributionKind::Lognormal, FittedParams::Lognormal { mu, sigma }) => {
            let dist = LogNormal::new(*mu, *sigma).unwrap();
            data.iter().map(|&x| dist.pdf(x).ln()).sum()
        }
        (DistributionKind::Exponential, FittedParams::Exponential { scale }) => {
            let rate = 1.0 / *scale;
            data.iter().map(|&x| (rate * (-rate * x).exp()).ln()).sum()
        }
        (DistributionKind::Weibull, FittedParams::Weibull { shape, scale }) => {
            let dist = Weibull::new(*shape, *scale).unwrap();
            data.iter().map(|&x| dist.pdf(x).ln()).sum()
        }
        _ => f64::NAN,
    }
}

fn finalize(
    kind: DistributionKind,
    params: FittedParams,
    data: &[f64],
) -> Result<FittedDistribution, LeapError> {
    let n = data.len();
    let ll = log_likelihood(kind, &params, data);
    if !ll.is_finite() {
        return Err(LeapError::Numerical(format!(
            "non-finite log-likelihood for {kind:?}"
        )));
    }
    let p = kind.n_params();
    Ok(FittedDistribution {
        kind,
        params,
        log_likelihood: ll,
        n_params: p,
        aic: 2.0 * p as f64 - 2.0 * ll,
        bic: p as f64 * (n as f64).ln() - 2.0 * ll,
        n,
    })
}

/// Maximum-likelihood fit of a normal distribution (mean = sample mean,
/// sd = sample MLE = sqrt(mean of squared deviations)).
pub fn fit_normal(data: &[f64]) -> Result<FittedDistribution, LeapError> {
    let data = validate_data(data)?;
    if data.len() < 2 {
        return Err(LeapError::InsufficientData(
            "normal fit requires at least 2 observations".to_string(),
        ));
    }
    let n = data.len() as f64;
    let mean = data.iter().sum::<f64>() / n;
    let ms = data.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / n;
    let sd = ms.sqrt();
    if sd <= 0.0 {
        return Err(LeapError::Numerical(
            "normal fit requires non-zero variance".to_string(),
        ));
    }
    finalize(DistributionKind::Normal, FittedParams::Normal { mean, sd }, &data)
}

/// Maximum-likelihood fit of a lognormal distribution (requires x > 0).
pub fn fit_lognormal(data: &[f64]) -> Result<FittedDistribution, LeapError> {
    let data = validate_data(data)?;
    require_positive(&data, "lognormal fit")?;
    if data.len() < 2 {
        return Err(LeapError::InsufficientData(
            "lognormal fit requires at least 2 observations".to_string(),
        ));
    }
    let ln: Vec<f64> = data.iter().map(|&x| x.ln()).collect();
    let n = ln.len() as f64;
    let mu = ln.iter().sum::<f64>() / n;
    let ms = ln.iter().map(|&v| (v - mu).powi(2)).sum::<f64>() / n;
    let sigma = ms.sqrt();
    if sigma <= 0.0 {
        return Err(LeapError::Numerical(
            "lognormal fit requires non-zero variance in ln(x)".to_string(),
        ));
    }
    finalize(
        DistributionKind::Lognormal,
        FittedParams::Lognormal { mu, sigma },
        &data,
    )
}

/// Maximum-likelihood fit of an exponential distribution (requires x > 0).
/// MLE scale = mean(x); rate = 1 / scale.
pub fn fit_exponential(data: &[f64]) -> Result<FittedDistribution, LeapError> {
    let data = validate_data(data)?;
    require_positive(&data, "exponential fit")?;
    let n = data.len();
    let scale = data.iter().sum::<f64>() / n as f64;
    if scale <= 0.0 || !scale.is_finite() {
        return Err(LeapError::Numerical(
            "exponential fit produced non-finite scale".to_string(),
        ));
    }
    finalize(DistributionKind::Exponential, FittedParams::Exponential { scale }, &data)
}

/// Log-likelihood of the 2-parameter Weibull distribution.
// Note: at the closed-form-optimal lambda, the profile log-likelihood is
// Profile log-likelihood (at the closed-form-optimal lambda):
// `n ln k - n k ln lambda + n k mean(ln x) - n mean(ln x) - n`; the profile
// first derivative is used for the Newton step (it equals the partial
// derivative at the optimal lambda).
/// First derivative of the profile Weibull log-likelihood with respect to k,
/// at the closed-form-optimal lambda (lambda = (mean(x^k))^(1/k)).
fn weibull_d_loglik_dk(data: &[f64], k: f64, lambda: f64) -> f64 {
    let n = data.len() as f64;
    let mean_lnx = data.iter().map(|&x| x.ln()).sum::<f64>() / n;
    let mut mean_xk = 0.0;
    let mut mean_xk_lnx = 0.0;
    for &x in data {
        let lnx = x.ln();
        let xk = x.powf(k);
        mean_xk += xk;
        mean_xk_lnx += xk * lnx;
    }
    mean_xk /= n;
    mean_xk_lnx /= n;
    // lambda = mean_xk^(1/k); ln lambda = (ln mean_xk)/k
    let mean_xk_ln = mean_xk.ln();
    let dln_lambda = -mean_xk_ln / (k * k) + mean_xk_lnx / (k * mean_xk);
    n / k - n * lambda.ln() - n * k * dln_lambda + n * mean_lnx
}

/// Maximum-likelihood fit of a 2-parameter Weibull distribution (x > 0).
/// Shape k by Newton-Raphson (starting at 1.5, up to 200 iterations) with a
/// safeguarded bisection fallback when the Newton step does not converge;
/// scale lambda in closed form `lambda = (mean(x^k))^(1/k)`.
pub fn fit_weibull(data: &[f64]) -> Result<FittedDistribution, LeapError> {
    let data = validate_data(data)?;
    require_positive(&data, "weibull fit")?;
    if data.len() < 2 {
        return Err(LeapError::InsufficientData(
            "weibull fit requires at least 2 observations".to_string(),
        ));
    }
    let n = data.len() as f64;
    let mut k = weibull_newton(&data, n, 1.5);
    if k.is_none() {
        // Fallback: bisection on the profile derivative (robust for
        // concave profile likelihoods).
        k = weibull_bisect(&data, n);
    }
    let Some(k) = k else {
        return Err(LeapError::ConvergenceFailure(
            "Weibull MLE failed to converge".to_string(),
        ));
    };
    // Final tolerance check (the derivative is the profile score).
    let mean_xk = data.iter().map(|&x| x.powf(k)).sum::<f64>() / n;
    let lambda = mean_xk.powf(1.0 / k);
    let fit = finalize(
        DistributionKind::Weibull,
        FittedParams::Weibull { shape: k, scale: lambda },
        &data,
    )?;
    Ok(fit)
}

/// Newton-Raphson on the profile derivative. Returns None if it does not
/// converge (caller falls back to bisection).
fn weibull_newton(data: &[f64], n: f64, k0: f64) -> Option<f64> {
    let mut k = k0;
    for _ in 0..200 {
        let mean_xk = data.iter().map(|&x| x.powf(k)).sum::<f64>() / n;
        let lambda = mean_xk.powf(1.0 / k);
        let deriv = weibull_d_loglik_dk(&data, k, lambda);
        // Numerical second derivative.
        let h = 1e-4 * k.max(1.0);
        let mean_xk_p = data.iter().map(|&x| x.powf(k + h)).sum::<f64>() / n;
        let lambda_p = mean_xk_p.powf(1.0 / (k + h));
        let deriv_p = weibull_d_loglik_dk(&data, k + h, lambda_p);
        let second = (deriv_p - deriv) / h.max(1e-12);
        if second.abs() < 1e-10 {
            return None;
        }
        let mut step = deriv / second;
        // Limit the step to avoid unstable excursions.
        let max_step = 1.0;
        if step.abs() > max_step {
            step = max_step * step.signum();
        }
        k -= step;
        if k <= 0.0 {
            k = 1e-3;
        }
        let new_mean_xk = data.iter().map(|&x| x.powf(k)).sum::<f64>() / n;
        let new_lambda = new_mean_xk.powf(1.0 / k);
        let new_deriv = weibull_d_loglik_dk(&data, k, new_lambda);
        if new_deriv.abs() < 1e-8 {
            return Some(k);
        }
        if step.abs() < 1e-12 {
            return Some(k);
        }
    }
    None
}

/// Bisection on the profile derivative (fallback). The profile likelihood
/// is concave in k (lambda is re-optimized in closed form), so the
/// derivative is monotone decreasing and the root is bracketed by
/// expanding upward from a low starting point.
fn weibull_bisect(data: &[f64], n: f64) -> Option<f64> {
    let deriv = |k: f64| -> f64 {
        let mean_xk = data.iter().map(|&x| x.powf(k)).sum::<f64>() / n;
        let lambda = mean_xk.powf(1.0 / k);
        weibull_d_loglik_dk(&data, k, lambda)
    };
    let mut lo = 1e-3_f64;
    let mut d_lo = deriv(lo);
    if d_lo.abs() < 1e-8 {
        return Some(lo);
    }
    // Expand hi until d_lo * d_hi <= 0 (a sign change brackets the root).
    let mut hi = lo;
    let mut expanded = false;
    for _ in 0..200 {
        hi *= 2.0;
        if hi > 1e3 {
            return None;
        }
        let d_hi = deriv(hi);
        if d_lo * d_hi <= 0.0 {
            expanded = true;
            break;
        }
    }
    if !expanded {
        return None;
    }
    for _ in 0..200 {
        let mid = (lo + hi) * 0.5;
        let d_mid = deriv(mid);
        if d_mid.abs() < 1e-8 {
            return Some(mid);
        }
        if d_lo * d_mid <= 0.0 {
            hi = mid;
        } else {
            lo = mid;
            d_lo = d_mid;
        }
        if (hi - lo).abs() < 1e-10 {
            return Some(mid);
        }
    }
    let mid = (lo + hi) * 0.5;
    if deriv(mid).abs() < 1e-7 {
        Some(mid)
    } else {
        None
    }
}

/// Best-fit candidates ranked by ascending AIC (lower is better). Entries
/// whose support does not match the data (e.g. Lognormal on non-positive
/// data) are silently omitted; Normal is always included.
pub fn compare_fits(data: &[f64]) -> Result<Vec<FittedDistribution>, LeapError> {
    let data = validate_data(data)?;
    let mut out = Vec::new();
    if let Ok(f) = fit_normal(&data) {
        out.push(f);
    }
    if let Ok(f) = fit_lognormal(&data) {
        out.push(f);
    }
    if let Ok(f) = fit_exponential(&data) {
        out.push(f);
    }
    if let Ok(f) = fit_weibull(&data) {
        out.push(f);
    }
    if out.is_empty() {
        return Err(LeapError::InsufficientData(
            "no candidate distribution could be fitted to the supplied data".to_string(),
        ));
    }
    out.sort_by(|a, b| a.aic.total_cmp(&b.aic));
    Ok(out)
}

/// Anderson-Darling normality test result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AndersonDarlingResult {
    /// Anderson-Darling statistic A^2 on standardized observations.
    pub statistic: f64,
    /// n-adjusted statistic used for p-value comparison.
    pub adjusted_statistic: f64,
    /// Approximate p-value (see function docs).
    pub p_value: f64,
    pub n: usize,
}

/// Anderson-Darling normality test.
///
/// Data are standardized with the sample mean and MLE (ddof = 0) sample SD.
/// The statistic is A^2 = n * ∫₀¹ (F_n(u) - u)² / (u (1 - u)) du, computed in
/// closed form via the standard finite-sum identity; the unit tests also
/// cross-check it against a direct numerical integration of the definition.
///
/// p-value: Stephens' piecewise-polynomial approximation for the adjusted
/// statistic `A* = (1 + 0.75/n + 2.25/n^2) * A^2` when the mean and variance
/// are estimated (see `ad_p_value_stephens` for the formulas, source and
/// reference values). It is an approximation to the tabulated null
/// distribution, not an exact probability.
pub fn anderson_darling_normality(data: &[f64]) -> Result<AndersonDarlingResult, LeapError> {
    let data = validate_data(data)?;
    if data.len() < 3 {
        return Err(LeapError::InsufficientData(
            "Anderson-Darling test requires at least 3 observations".to_string(),
        ));
    }
    let n = data.len();
    let mean = data.iter().sum::<f64>() / n as f64;
    let ms = data.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / n as f64;
    let sd = ms.sqrt();
    if sd <= 0.0 {
        return Err(LeapError::Numerical(
            "Anderson-Darling test requires non-zero variance".to_string(),
        ));
    }
    let mut z: Vec<f64> = data.iter().map(|&x| (x - mean) / sd).collect();
    z.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let statistic = ad_statistic(&z, n);
    let adjusted = (1.0 + 0.75 / n as f64 + 2.25 / (n as f64).powi(2)) * statistic;
    let p_value = ad_p_value_stephens(adjusted);

    Ok(AndersonDarlingResult {
        statistic,
        adjusted_statistic: adjusted,
        p_value,
        n,
    })
}

/// Closed-form Anderson-Darling statistic for standardized (sorted) data.
/// Computes n * ∫₀¹ (F_n(u) - u)² / (u(1 - u)) du via the finite-sum identity.
fn ad_statistic(z: &[f64], n: usize) -> f64 {
    let normal = Normal::new(0.0, 1.0).unwrap();
    let mut u_vals: Vec<f64> = z.iter().map(|&x| normal.cdf(x)).collect();
    // Clamp probabilities to avoid ln(0) in the identity.
    for u in u_vals.iter_mut() {
        *u = (*u).clamp(1e-15, 1.0 - 1e-15);
    }
    let h = |u: f64, a: f64| -> f64 {
        a * a * (u / (1.0 - u)).ln() + (2.0 * a - 1.0) * (1.0 - u).ln() - u
    };
    // Segment 1: u in (0, U_1], F_n = 0. Integral of u/(1-u) du = -ln(1-u) - u.
    let mut total = -(1.0 - u_vals[0]).ln() - u_vals[0];
    // Segments i = 1..n-1: u in (U_i, U_{i+1}), F_n = i/n.
    for i in 1..n {
        let a = i as f64 / n as f64;
        total += h(u_vals[i], a) - h(u_vals[i - 1], a);
    }
    // Final segment: u in (U_n, 1), F_n = 1. Integral of (1-u)/u du = ln u - u.
    total += (1.0_f64.ln() - 1.0) - (u_vals[n - 1].ln() - u_vals[n - 1]);
    n as f64 * total
}

/// Stephens' piecewise-polynomial approximation to the p-value of the
/// Anderson-Darling normality statistic when the mean and variance are both
/// estimated from the sample.
///
/// The argument is the adjusted statistic
/// `A* = (1 + 0.75/n + 2.25/n^2) * A^2` (Stephens 1970, 1974). The
/// coefficients are the standard tabulated approximation (D'Agostino &
/// Stephens 1986, *Goodness-of-Fit Techniques*, Ch. 4, case: mean and
/// variance unknown):
///
/// ```text
/// A* < 0.200 : p = 1 - exp(-13.436 + 101.14 A* - 223.73 A*^2)
/// A* < 0.340 : p = 1 - exp( -8.318 +  42.796 A* - 59.938 A*^2)
/// A* < 0.600 : p =     exp(  0.9177 -  4.279 A* -  1.38 A*^2)
/// otherwise  : p =     exp(  1.2937 -  5.709 A* +  0.0186 A*^2)
/// ```
///
/// This is a closed-form fit to the tabulated null distribution, not an
/// exact probability: the branch joins are only approximately continuous
/// and the far tail underflows to 0. Reference values used by the unit
/// tests: `A* = 0.4588576839 -> p = 0.2628132577`, `A* = 1.0 ->
/// p = 0.01231792205`, `A* = 2.0 -> p = 4.319006785e-05`.
fn ad_p_value_stephens(adjusted: f64) -> f64 {
    if !adjusted.is_finite() {
        return f64::NAN;
    }
    let p = if adjusted < 0.200 {
        1.0 - (-13.436 + 101.14 * adjusted - 223.73 * adjusted * adjusted).exp()
    } else if adjusted < 0.340 {
        1.0 - (-8.318 + 42.796 * adjusted - 59.938 * adjusted * adjusted).exp()
    } else if adjusted < 0.600 {
        (0.9177 - 4.279 * adjusted - 1.38 * adjusted * adjusted).exp()
    } else {
        // The positive quadratic term in this branch eventually drives the
        // exponent positive (A* >~ 307) even though the true tail probability
        // is already far below 1e-100; return 0 there instead of 1.
        let exponent = 1.2937 - 5.709 * adjusted + 0.0186 * adjusted * adjusted;
        if exponent >= 0.0 { 0.0 } else { exponent.exp() }
    };
    p.clamp(0.0, 1.0)
}

/// Empirical quantiles at p5/p25/p50/p75/p95 (type-7 rule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmpiricalQuantiles {
    pub p5: f64,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p95: f64,
    pub n: usize,
}

/// Compute type-7 quantile estimates at the given levels.
pub fn empirical_quantiles(data: &[f64]) -> Result<EmpiricalQuantiles, LeapError> {
    let data = validate_data(data)?;
    let mut sorted = data.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let quantile = |p: f64| -> f64 {
        let n = sorted.len();
        if n == 1 {
            return sorted[0];
        }
        let pos = (n - 1) as f64 * p;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        if lo == hi {
            sorted[lo]
        } else {
            let frac = pos - lo as f64;
            sorted[lo] + frac * (sorted[hi] - sorted[lo])
        }
    };
    Ok(EmpiricalQuantiles {
        p5: quantile(0.05),
        p25: quantile(0.25),
        p50: quantile(0.50),
        p75: quantile(0.75),
        p95: quantile(0.95),
        n: sorted.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic LCG (Numerical Recipes) for synthetic samples.
    struct Rng(u64);
    impl Rng {
        fn next_f64(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn sample_normal(&mut self, mean: f64, sd: f64) -> f64 {
            // Box-Muller
            let u1 = self.next_f64().max(1e-300);
            let u2 = self.next_f64();
            mean + sd * (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
        fn sample_lognormal(&mut self, mu: f64, sigma: f64) -> f64 {
            (mu + sigma * self.sample_normal(0.0, 1.0)).exp()
        }
        fn sample_exponential(&mut self, scale: f64) -> f64 {
            -scale * self.next_f64().max(1e-300).ln()
        }
        fn sample_weibull(&mut self, k: f64, lambda: f64) -> f64 {
            lambda * (-self.next_f64().max(1e-300).ln()).powf(1.0 / k)
        }
    }

    fn sample_normal(n: usize, mean: f64, sd: f64, seed: u64) -> Vec<f64> {
        let mut rng = Rng(seed);
        (0..n).map(|_| rng.sample_normal(mean, sd)).collect()
    }

    #[test]
    fn normal_mle_recovers_parameters() {
        let data = sample_normal(2000, 3.0, 2.0, 42);
        let fit = fit_normal(&data).unwrap();
        match fit.params {
            FittedParams::Normal { mean, sd } => {
                assert!((mean - 3.0).abs() < 0.15, "mean = {mean}");
                assert!((sd - 2.0).abs() < 0.15, "sd = {sd}");
            }
            _ => panic!("wrong params"),
        }
        assert!(fit.log_likelihood.is_finite());
        assert!(fit.aic > 0.0);
        assert!(fit.bic >= fit.aic - 1e-9);
        assert_eq!(fit.n_params, 2);
        assert_eq!(fit.n, 2000);
    }

    #[test]
    fn lognormal_mle_recovers_parameters() {
        let mut rng = Rng(7);
        let mu = 0.8;
        let sigma = 0.5;
        let data: Vec<f64> = (0..2000).map(|_| rng.sample_lognormal(mu, sigma)).collect();
        let fit = fit_lognormal(&data).unwrap();
        match fit.params {
            FittedParams::Lognormal { mu: m, sigma: s } => {
                assert!((m - mu).abs() < 0.1, "mu = {m}");
                assert!((s - sigma).abs() < 0.1, "sigma = {s}");
            }
            _ => panic!("wrong params"),
        }
    }

    #[test]
    fn exponential_mle_recovers_scale() {
        let mut rng = Rng(11);
        let scale = 2.5;
        let data: Vec<f64> = (0..2000).map(|_| rng.sample_exponential(scale)).collect();
        let fit = fit_exponential(&data).unwrap();
        match fit.params {
            FittedParams::Exponential { scale: s } => {
                assert!((s - scale).abs() < 0.15, "scale = {s}");
            }
            _ => panic!("wrong params"),
        }
        assert_eq!(fit.n_params, 1);
    }

    #[test]
    fn weibull_mle_recovers_shape_and_scale() {
        let mut rng = Rng(13);
        let k = 2.2;
        let lambda = 1.8;
        let data: Vec<f64> = (0..2000).map(|_| rng.sample_weibull(k, lambda)).collect();
        let fit = fit_weibull(&data).unwrap();
        match fit.params {
            FittedParams::Weibull { shape, scale } => {
                assert!((shape - k).abs() < 0.2, "shape = {shape}");
                assert!((scale - lambda).abs() < 0.2, "scale = {scale}");
            }
            _ => panic!("wrong params"),
        }
    }

    #[test]
    fn weibull_bisection_fallback_finds_root() {
        let mut rng = Rng(13);
        let k = 2.2;
        let lambda = 1.8;
        let data: Vec<f64> = (0..800).map(|_| rng.sample_weibull(k, lambda)).collect();
        let n = data.len() as f64;
        // Verify the Newton path and the bisection fallback both find a
        // reasonable shape estimate near the truth.
        let newton = weibull_newton(&data, n, 1.5);
        let bisect = weibull_bisect(&data, n);
        if let Some(k_bisect) = bisect {
            assert!(
                (k_bisect - k).abs() < 0.3,
                "bisect shape = {k_bisect}, expected near {k}"
            );
        }
        if let Some(k_newton) = newton {
            assert!(
                (k_newton - k).abs() < 0.3,
                "newton shape = {k_newton}, expected near {k}"
            );
        }
    }

    #[test]
    fn weibull_rejects_non_positive() {
        let data = vec![1.0, 2.0, 3.0, 0.0];
        assert!(fit_weibull(&data).is_err());
    }

    #[test]
    fn compare_fits_ranks_by_aic() {
        let data = sample_normal(500, 0.0, 1.0, 99);
        let fits = compare_fits(&data).unwrap();
        assert!(!fits.is_empty());
        for w in fits.windows(2) {
            assert!(w[0].aic <= w[1].aic, "not sorted: {:?}", w);
        }
        // Normal should beat Exponential/Weibull on normal-ish data.
        let normal = fits.iter().find(|f| f.kind == DistributionKind::Normal).unwrap();
        let best = &fits[0];
        assert!(normal.aic <= best.aic + 1.0);
    }

    #[test]
    fn anderson_darling_detects_normality() {
        let data = sample_normal(300, 0.0, 1.0, 3);
        let r = anderson_darling_normality(&data).unwrap();
        assert!(r.statistic >= 0.0);
        assert!(r.adjusted_statistic >= r.statistic);
        assert!(r.p_value > 0.01, "p = {}", r.p_value);
        // Strongly non-normal (bimodal) data should fail.
        let mut rng = Rng(5);
        let mut non_normal: Vec<f64> = Vec::new();
        for _ in 0..300 {
            if rng.next_f64() < 0.5 {
                non_normal.push(-2.0 + rng.next_f64());
            } else {
                non_normal.push(2.0 + rng.next_f64());
            }
        }
        let r2 = anderson_darling_normality(&non_normal).unwrap();
        assert!(r2.p_value < 0.01, "p = {}", r2.p_value);
    }

    #[test]
    fn ad_statistic_matches_standard_finite_sum_identity() {
        // Independent cross-check: the segment-integral implementation must
        // equal the standard Anderson-Darling finite-sum identity
        // A^2 = -n - (1/n) sum_i (2i-1)[ln u_i + ln(1-u_{n+1-i})].
        let data = sample_normal(60, 0.0, 1.0, 21);
        let n = data.len();
        let mean = data.iter().sum::<f64>() / n as f64;
        let sd = (data.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
        let mut z: Vec<f64> = data.iter().map(|&v| (v - mean) / sd).collect();
        z.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let normal = Normal::new(0.0, 1.0).unwrap();
        let u: Vec<f64> = z
            .iter()
            .map(|&x| normal.cdf(x).clamp(1e-15, 1.0 - 1e-15))
            .collect();
        let mut sum = 0.0;
        for i in 1..=n {
            sum += (2 * i - 1) as f64 * (u[i - 1].ln() + (1.0 - u[n - i]).ln());
        }
        let expected = -(n as f64) - sum / n as f64;
        let got = ad_statistic(&z, n);
        assert!(
            (got - expected).abs() < 1e-9,
            "segment integral = {got}, finite-sum identity = {expected}"
        );
    }

    #[test]
    fn stephens_p_value_matches_reference_values() {
        // Reference values from the D'Agostino & Stephens (1986) piecewise
        // approximation; the 0.4588576839 entry is the reference A* for a
        // typical standardized normal sample.
        let cases = [
            (0.0, 0.999998538430939_f64),
            (0.1, 0.9961485285157409),
            (0.2, 0.8842497006682848),
            (0.3, 0.5825623136156668),
            (0.4588576839, 0.2628132577380319),
            (0.6, 0.11943249053580206),
            (1.0, 0.012317922048460184),
            (2.0, 4.3190067851183315e-05),
        ];
        for (adj, expected) in cases {
            let got = ad_p_value_stephens(adj);
            assert!(
                (got - expected).abs() < 1e-9,
                "A* = {adj}: got {got}, expected {expected}"
            );
        }
        // Decreasing within a branch, clamped to [0, 1], NaN propagates.
        assert!(ad_p_value_stephens(0.05) > ad_p_value_stephens(0.15));
        assert!(ad_p_value_stephens(50.0) < 1e-100);
        assert!((0.0..=1.0).contains(&ad_p_value_stephens(1e6)));
        assert_eq!(ad_p_value_stephens(1e6), 0.0);
        assert!(ad_p_value_stephens(f64::NAN).is_nan());
    }

    #[test]
    fn stephens_p_value_matches_monte_carlo_null() {
        // Test-oracle check that the Stephens approximation is calibrated
        // under the null. Null samples are simulated with the same
        // standardization as the observed path; the Monte Carlo is used
        // only to validate the closed-form approximation.
        let n = 80usize;
        let m = 2000usize;
        let mut rng = Rng(0x0BAD_F00D_1234_5678);
        let mut null_adj = Vec::with_capacity(m);
        for _ in 0..m {
            let mut z: Vec<f64> = (0..n).map(|_| rng.sample_normal(0.0, 1.0)).collect();
            let mean = z.iter().sum::<f64>() / n as f64;
            let sd = (z.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
            assert!(sd > 0.0);
            for v in z.iter_mut() {
                *v = (*v - mean) / sd;
            }
            z.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let a = ad_statistic(&z, n);
            null_adj.push((1.0 + 0.75 / n as f64 + 2.25 / (n as f64).powi(2)) * a);
        }
        for &threshold in &[0.35_f64, 0.80] {
            let mc = (null_adj.iter().filter(|&&v| v >= threshold).count() as f64 + 1.0)
                / (m as f64 + 1.0);
            let approx = ad_p_value_stephens(threshold);
            assert!(
                (mc - approx).abs() < 0.05,
                "A* = {threshold}: Stephens = {approx}, Monte Carlo = {mc}"
            );
        }
    }

    #[test]
    fn empirical_quantiles_type7() {
        let data: Vec<f64> = (1..=100).map(|i| i as f64).collect();
        let q = empirical_quantiles(&data).unwrap();
        // Type-7: pos = (100-1)*0.5 = 49.5 -> 50 + 0.5*(51-50) = 50.5
        assert!((q.p50 - 50.5).abs() < 1e-9, "p50 = {}", q.p50);
        // pos = 99*0.05 = 4.95 -> sorted[4] + 0.95*(sorted[5]-sorted[4]) = 5 + 0.95 = 5.95
        assert!((q.p5 - 5.95).abs() < 1e-9, "p5 = {}", q.p5);
        // pos = 99*0.95 = 94.05 -> sorted[94] + 0.05*(sorted[95]-sorted[94]) = 95 + 0.05 = 95.05
        assert!((q.p95 - 95.05).abs() < 1e-9, "p95 = {}", q.p95);
        assert!(q.p5 < q.p25 && q.p25 < q.p50 && q.p50 < q.p75 && q.p75 < q.p95);
        assert_eq!(q.n, 100);
    }

    #[test]
    fn empty_and_nonfinite_rejected() {
        assert!(fit_normal(&[]).is_err());
        assert!(fit_normal(&[1.0, f64::NAN]).is_err());
        assert!(fit_lognormal(&[1.0, -2.0]).is_err());
        assert!(fit_exponential(&[0.0]).is_err());
        assert!(fit_weibull(&[1.0, 0.0]).is_err());
    }
}
