//! LEAP G7 Expansion module (GPL-3.0-or-later).
//!
//! Bayesian experiment comparison & hierarchical shrinkage.
//!
//! Two feature families:
//! - `bayesian_ab_binomial` / `bayesian_ab_normal`: multi-variant (k >= 2)
//!   Bayesian A/B comparison over deterministic Monte Carlo draws from exact
//!   conjugate posteriors (Beta for Binomial, Normal for Normal). Reports
//!   P(each variant is best), P(B > A) vs the control (variant 0), expected
//!   relative uplift with a 95% HDI and expected loss (risk of choosing each
//!   variant).
//! - `empirical_bayes_shrinkage`: James–Stein / Normal-Normal hierarchical
//!   partial pooling across batches/groups with known or estimated group SEs,
//!   returning shrunk estimates, shrinkage factors `B_i` and posterior intervals.
//!
//! Conventions:
//! - Variant 0 is the control. All comparison quantities are expressed relative
//!   to it.
//! - Posteriors across variants are independent (independent arms).
//! - "Relative uplift" is computed per draw as `(theta_i - theta_0) / |theta_0|`
//!   (the absolute denominator avoids blowing up at or near zero); draws with
//!   `theta_0 == 0` are excluded from uplift statistics.
//! - Expected loss of choosing variant `i` = `E[max_k theta_k - theta_i]`
//!   over posterior draws (non-negative; zero for a variant that always wins).
//! - HDI = shortest 95% highest-density interval over posterior draws of the
//!   uplift (sorted draws + sliding window).
//! - Monte Carlo is deterministic: a fixed-seed xorshift64* PRNG with Box–Muller
//!   (normals) and Marsaglia–Tsang gamma sampler (beta via gamma ratio).
//! - All functions return `Result<_, LeapError>` and validate inputs.

use leap_core::LeapError;

// ----------------------------------------------------------------------------
// Deterministic PRNG (xorshift64*) + samplers
// ----------------------------------------------------------------------------

struct XorShift64Star(u64);

impl XorShift64Star {
    fn new(seed: u64) -> Self {
        // Avoid the all-zero state.
        Self(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in (0, 1).
    fn next_f64(&mut self) -> f64 {
        loop {
            let v = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
            if v > 0.0 && v < 1.0 {
                return v;
            }
        }
    }

    /// Standard normal via Box–Muller.
    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_f64();
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }

    /// Gamma(shape, scale=1) via Marsaglia–Tsang.
    fn next_gamma(&mut self, shape: f64) -> f64 {
        if shape < 1.0 {
            // Boost: Gamma(shape) ~ Gamma(shape+1) * U^(1/shape)
            let g = self.next_gamma(shape + 1.0);
            return g * self.next_f64().powf(1.0 / shape);
        }
        let d = shape - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.next_normal();
            let v = (1.0 + c * x).max(1e-12).powi(3);
            let u = self.next_f64();
            if u < 1.0 - 0.0331 * (x * x) * (x * x)
                || (u.ln() < 0.5 * x * x + d - d * v + d * v.ln())
            {
                return d * v;
            }
        }
    }

    /// Beta(a, b).
    fn next_beta(&mut self, a: f64, b: f64) -> f64 {
        let x = self.next_gamma(a);
        let y = self.next_gamma(b);
        x / (x + y)
    }
}

// ----------------------------------------------------------------------------
// HDI helper
// ----------------------------------------------------------------------------

fn hdi95(mut draws: Vec<f64>) -> (f64, f64) {
    if draws.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    draws.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = draws.len();
    let k = ((0.95 * n as f64).ceil() as usize).max(1).min(n);
    let mut best_width = f64::INFINITY;
    let mut best = (draws[0], draws[k - 1]);
    for i in 0..=(n - k) {
        let width = draws[i + k - 1] - draws[i];
        if width < best_width {
            best_width = width;
            best = (draws[i], draws[i + k - 1]);
        }
    }
    best
}

// ----------------------------------------------------------------------------
// Bayesian A/B: Binomial
// ----------------------------------------------------------------------------

/// One Binomial A/B variant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BinomialVariant {
    pub successes: u64,
    pub trials: u64,
}

/// One Normal A/B variant. `se` is the standard error of the variant's mean.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalVariant {
    pub mean: f64,
    /// Standard error of the mean (> 0).
    pub se: f64,
}

/// Result of a Bayesian A/B comparison (multi-variant, k >= 2).
#[derive(Debug, Clone, PartialEq)]
pub struct AbResult {
    /// Number of posterior draws per variant.
    pub n_draws: usize,
    /// Posterior mean of each variant's underlying parameter.
    pub posterior_mean: Vec<f64>,
    /// Posterior sd of each variant's underlying parameter.
    pub posterior_sd: Vec<f64>,
    /// P(variant i is the best) over posterior draws.
    pub p_best: Vec<f64>,
    /// P(variant i beats control (variant 0)); index 0 is always 0.0.
    pub p_beats_control: Vec<f64>,
    /// Expected relative uplift vs control: `E[(theta_i - theta_0)/|theta_0|]`.
    /// Index 0 is 0.0 by construction.
    pub expected_relative_uplift: Vec<f64>,
    /// 95% HDI of the relative uplift vs control; index 0 is (0.0, 0.0).
    pub relative_uplift_hdi95: Vec<(f64, f64)>,
    /// Expected loss of choosing each variant: `E[max_k theta_k - theta_i]`.
    pub expected_loss: Vec<f64>,
}

fn ab_summary(variants: &[Vec<f64>], control_idx: usize) -> AbResult {
    let k = variants.len();
    let n_draws = variants[0].len();
    let mut posterior_mean = Vec::with_capacity(k);
    let mut posterior_sd = Vec::with_capacity(k);
    for i in 0..k {
        let mean = variants[i].iter().sum::<f64>() / n_draws as f64;
        let var = variants[i].iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n_draws.max(2) as f64 - 1.0);
        posterior_mean.push(mean);
        posterior_sd.push(var.max(0.0).sqrt());
    }

    let mut p_best = vec![0.0; k];
    let mut expected_loss = vec![0.0; k];
    let mut p_beats_control = vec![0.0; k];
    let mut uplift_draws: Vec<Vec<f64>> = vec![Vec::new(); k];
    let control = &variants[control_idx];

    for d in 0..n_draws {
        let mut max_theta = f64::NEG_INFINITY;
        for i in 0..k {
            if variants[i][d] > max_theta {
                max_theta = variants[i][d];
            }
        }
        let mut argmax = 0;
        let mut best = f64::NEG_INFINITY;
        for i in 0..k {
            if variants[i][d] > best {
                best = variants[i][d];
                argmax = i;
            }
        }
        p_best[argmax] += 1.0;
        for i in 0..k {
            expected_loss[i] += max_theta - variants[i][d];
            if i != control_idx && variants[i][d] > control[d] {
                p_beats_control[i] += 1.0;
            }
            let t0 = control[d];
            if i != control_idx && t0.abs() > f64::EPSILON {
                uplift_draws[i].push((variants[i][d] - t0) / t0.abs());
            }
        }
    }
    let n_draws_f = n_draws as f64;
    for i in 0..k {
        p_best[i] /= n_draws_f;
        expected_loss[i] /= n_draws_f;
        if p_beats_control[i] > 0.0 || i != control_idx {
            p_beats_control[i] /= n_draws_f;
        }
        p_beats_control[control_idx] = 0.0;
    }

    let mut expected_relative_uplift = vec![0.0; k];
    let mut relative_uplift_hdi95 = vec![(0.0, 0.0); k];
    for i in 1..k {
        let draws = &uplift_draws[i];
        if draws.is_empty() {
            expected_relative_uplift[i] = f64::NAN;
            relative_uplift_hdi95[i] = (f64::NAN, f64::NAN);
            continue;
        }
        expected_relative_uplift[i] = draws.iter().sum::<f64>() / draws.len() as f64;
        relative_uplift_hdi95[i] = hdi95(draws.clone());
    }

    AbResult {
        n_draws,
        posterior_mean,
        posterior_sd,
        p_best,
        p_beats_control,
        expected_relative_uplift,
        relative_uplift_hdi95,
        expected_loss,
    }
}

/// Bayesian A/B comparison for k >= 2 Binomial variants.
///
/// Each variant gets an exact Beta posterior over its underlying success
/// probability: `Beta(alpha + successes, beta + trials - successes)`.
///
/// `prior_alpha` / `prior_beta`: Beta prior hyperparameters (both > 0).
/// `n_draws`: Monte Carlo draws per variant (>= 16 recommended).
/// `seed`: PRNG seed (reproducible results).
pub fn bayesian_ab_binomial(
    variants: &[BinomialVariant],
    prior_alpha: f64,
    prior_beta: f64,
    n_draws: usize,
    seed: u64,
) -> Result<AbResult, LeapError> {
    if variants.len() < 2 {
        return Err(LeapError::InvalidInput(
            "bayesian_ab_binomial requires k >= 2 variants".into(),
        ));
    }
    if !(prior_alpha > 0.0) || !(prior_beta > 0.0) {
        return Err(LeapError::InvalidInput(
            "prior_alpha and prior_beta must be > 0".into(),
        ));
    }
    if n_draws < 2 {
        return Err(LeapError::InvalidInput(
            "n_draws must be >= 2".into(),
        ));
    }
    for v in variants {
        if v.trials == 0 || v.successes > v.trials {
            return Err(LeapError::InvalidInput(
                "variant requires trials > 0 and successes <= trials".into(),
            ));
        }
    }

    let mut rng = XorShift64Star::new(seed);
    let mut draws: Vec<Vec<f64>> = Vec::with_capacity(variants.len());
    for v in variants {
        let a = prior_alpha + v.successes as f64;
        let b = prior_beta + (v.trials - v.successes) as f64;
        let mut d: Vec<f64> = Vec::with_capacity(n_draws);
        for _ in 0..n_draws {
            d.push(rng.next_beta(a, b));
        }
        draws.push(d);
    }

    Ok(ab_summary(&draws, 0))
}

/// Bayesian A/B comparison for k >= 2 Normal variants.
///
/// Each variant has a known standard error of the mean. With prior
/// `Normal(prior_mean, prior_sd)`, the exact conjugate posterior for the
/// underlying mean is `Normal(mu_n, sigma_n)` with
/// `mu_n = (mean/se^2 + prior_mean/prior_sd^2) / (1/se^2 + 1/prior_sd^2)` and
/// `sigma_n = 1/sqrt(1/se^2 + 1/prior_sd^2)`.
///
/// `prior_sd` must be > 0. `n_draws` / `seed` as in `bayesian_ab_binomial`.
pub fn bayesian_ab_normal(
    variants: &[NormalVariant],
    prior_mean: f64,
    prior_sd: f64,
    n_draws: usize,
    seed: u64,
) -> Result<AbResult, LeapError> {
    if variants.len() < 2 {
        return Err(LeapError::InvalidInput(
            "bayesian_ab_normal requires k >= 2 variants".into(),
        ));
    }
    if !(prior_sd > 0.0) || !prior_mean.is_finite() || !prior_sd.is_finite() {
        return Err(LeapError::InvalidInput(
            "prior_mean must be finite and prior_sd > 0".into(),
        ));
    }
    if n_draws < 2 {
        return Err(LeapError::InvalidInput(
            "n_draws must be >= 2".into(),
        ));
    }
    for v in variants {
        if !v.mean.is_finite() || !(v.se > 0.0) || !v.se.is_finite() {
            return Err(LeapError::InvalidInput(
                "variant requires finite mean and se > 0".into(),
            ));
        }
    }

    let mut rng = XorShift64Star::new(seed);
    let mut draws: Vec<Vec<f64>> = Vec::with_capacity(variants.len());
    for v in variants {
        let prior_var = prior_sd * prior_sd;
        let se_var = v.se * v.se;
        let post_var = 1.0 / (1.0 / se_var + 1.0 / prior_var);
        let post_sd = post_var.sqrt();
        let post_mean =
            (v.mean / se_var + prior_mean / prior_var) / (1.0 / se_var + 1.0 / prior_var);
        let mut d: Vec<f64> = Vec::with_capacity(n_draws);
        for _ in 0..n_draws {
            d.push(post_mean + post_sd * rng.next_normal());
        }
        draws.push(d);
    }

    Ok(ab_summary(&draws, 0))
}

// ----------------------------------------------------------------------------
// Empirical Bayes shrinkage (James-Stein / Normal-Normal hierarchical pooling)
// ----------------------------------------------------------------------------

/// One group's data for empirical-Bayes shrinkage. Exactly one of `se` or
/// (`n` + `sample_sd`) must be supplied to determine the group SE.
#[derive(Debug, Clone, PartialEq)]
pub struct ShrinkageGroup {
    /// Group mean estimate.
    pub mean: f64,
    /// Known standard error of the group mean.
    pub se: Option<f64>,
    /// Group size (for SE estimation).
    pub n: Option<usize>,
    /// Sample SD of the group (for SE estimation: se = sd / sqrt(n)).
    pub sample_sd: Option<f64>,
}

/// Result of empirical-Bayes shrinkage.
#[derive(Debug, Clone, PartialEq)]
pub struct ShrinkageResult {
    /// Global (prior) mean estimate or the supplied `prior_mean`.
    pub global_mean: f64,
    /// Between-group standard deviation estimate (`>= 0`).
    pub tau: f64,
    /// Whether tau was estimated (moment estimator) rather than supplied.
    pub tau_estimated: bool,
    /// Shrunk estimate per group.
    pub shrunk: Vec<f64>,
    /// Per-group shrinkage factor `B_i = tau^2 / (tau^2 + se_i^2)`
    /// (weight on the group's own estimate; 0 = fully shrunk to global mean).
    pub shrinkage_factors: Vec<f64>,
    /// 95% posterior interval (lower, upper) per group.
    pub intervals95: Vec<(f64, f64)>,
    /// Effective sample sizes used (resolved SEs come from `se` or `sd/sqrt(n)`).
    pub resolved_ses: Vec<f64>,
}

/// James-Stein / Normal-Normal hierarchical partial pooling.
///
/// Model: `y_i ~ Normal(theta_i, se_i^2)`, `theta_i ~ Normal(mu, tau^2)`.
/// The exact posterior mean is `shrunk_i = (w_i * y_i + w_mu * mu) / (w_i + w_mu)`
/// where `w_i = 1/se_i^2`, `w_mu = 1/tau^2`; its variance is `1/(w_i + w_mu)`.
///
/// - `tau = None`: moment estimator `max(0, [sum((y_i - ybar)^2) - sum(se_i^2)] / (k - 1))`.
/// - `prior_mean = None`: weighted global mean `sum(w_i * y_i) / sum(w_i)`.
/// - 95% posterior interval from the exact posterior variance.
///
/// `tau = Some(0)` is accepted: all estimates shrink fully to the global mean.
pub fn empirical_bayes_shrinkage(
    groups: &[ShrinkageGroup],
    tau: Option<f64>,
    prior_mean: Option<f64>,
) -> Result<ShrinkageResult, LeapError> {
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput(
            "empirical_bayes_shrinkage requires at least 2 groups".into(),
        ));
    }

    let mut ses = Vec::with_capacity(groups.len());
    for g in groups {
        if !g.mean.is_finite() {
            return Err(LeapError::InvalidInput("group mean must be finite".into()));
        }
        let se = if let Some(se) = g.se {
            if !(se > 0.0) || !se.is_finite() {
                return Err(LeapError::InvalidInput(
                    "group se must be finite and > 0".into(),
                ));
            }
            se
        } else {
            let n = g.n.ok_or_else(|| {
                LeapError::InvalidInput(
                    "group requires either a known se or both n and sample_sd".into(),
                )
            })?;
            let sd = g.sample_sd.ok_or_else(|| {
                LeapError::InvalidInput(
                    "group requires either a known se or both n and sample_sd".into(),
                )
            })?;
            if n < 1 || !(sd >= 0.0) || !sd.is_finite() {
                return Err(LeapError::InvalidInput(
                    "group requires n >= 1 and finite sample_sd >= 0".into(),
                ));
            }
            if sd == 0.0 {
                return Err(LeapError::InvalidInput(
                    "group SE cannot be inferred from a zero sample SD".into(),
                ));
            }
            sd / (n as f64).sqrt()
        };
        ses.push(se);
    }

    let global_mean = match prior_mean {
        Some(m) => {
            if !m.is_finite() {
                return Err(LeapError::InvalidInput(
                    "prior_mean must be finite".into(),
                ));
            }
            m
        }
        None => {
            let mut num = 0.0;
            let mut den = 0.0;
            for (g, &se) in groups.iter().zip(ses.iter()) {
                let w = 1.0 / (se * se);
                num += w * g.mean;
                den += w;
            }
            num / den
        }
    };

    let (tau, tau_estimated) = match tau {
        Some(t) => {
            if !(t >= 0.0) || !t.is_finite() {
                return Err(LeapError::InvalidInput(
                    "tau must be finite and >= 0".into(),
                ));
            }
            (t, false)
        }
        None => {
            let k = groups.len();
            let ys: Vec<f64> = groups.iter().map(|g| g.mean).collect();
            let ybar = ys.iter().sum::<f64>() / k as f64;
            let ss_total: f64 = ys.iter().map(|y| (y - ybar).powi(2)).sum();
            let ss_se: f64 = ses.iter().map(|s| s * s).sum();
            let tau_sq = ((ss_total - ss_se) / (k - 1) as f64).max(0.0);
            (tau_sq.sqrt(), true)
        }
    };

    let mut shrunk = Vec::with_capacity(groups.len());
    let mut factors = Vec::with_capacity(groups.len());
    let mut intervals = Vec::with_capacity(groups.len());

    let tau_sq = tau * tau;
    for (g, &se) in groups.iter().zip(ses.iter()) {
        let se_sq = se * se;
        if tau <= 0.0 {
            // Full shrinkage to the global mean.
            shrunk.push(global_mean);
            factors.push(0.0);
            intervals.push((global_mean, global_mean));
            continue;
        }
        let w_i = 1.0 / se_sq;
        let w_mu = 1.0 / tau_sq;
        let b_i = tau_sq / (tau_sq + se_sq);
        // posterior mean = (w_i * y_i + w_mu * mu) / (w_i + w_mu)
        let denom = w_i + w_mu;
        let m = (w_i * g.mean + w_mu * global_mean) / denom;
        let post_var = 1.0 / denom;
        let post_sd = post_var.sqrt();
        shrunk.push(m);
        factors.push(b_i);
        // 95% interval: z_0.975 ≈ 1.959964
        let z = 1.959_963_984_540_054;
        intervals.push((m - z * post_sd, m + z * post_sd));
    }

    Ok(ShrinkageResult {
        global_mean,
        tau,
        tau_estimated,
        shrunk,
        shrinkage_factors: factors,
        intervals95: intervals,
        resolved_ses: ses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binom_variant(s: u64, t: u64) -> BinomialVariant {
        BinomialVariant { successes: s, trials: t }
    }

    #[test]
    fn binomial_perfect_separation_p_best() {
        // Strong successes in variant 1: it should be best with high probability.
        let variants = vec![binom_variant(90, 100), binom_variant(10, 100)];
        let r = bayesian_ab_binomial(&variants, 1.0, 1.0, 8000, 42).unwrap();
        assert_eq!(r.p_best.len(), 2);
        assert!(r.p_best[0] > 0.95, "p_best[0] = {}", r.p_best[0]);
        assert!((r.p_best[0] + r.p_best[1] - 1.0).abs() < 1e-9);
        assert!(r.p_beats_control[1] < 0.05);
    }

    #[test]
    fn binomial_symmetric_identical_means_equal_p_best() {
        let variants = vec![binom_variant(50, 100), binom_variant(50, 100)];
        let r = bayesian_ab_binomial(&variants, 1.0, 1.0, 8000, 7).unwrap();
        // Identical posteriors -> each variant equally likely to win.
        assert!((r.p_best[0] - 0.5).abs() < 0.05);
        assert!((r.p_best[1] - 0.5).abs() < 0.05);
        assert!((r.expected_loss[0] - r.expected_loss[1]).abs() < 0.02);
    }

    #[test]
    fn binomial_expected_loss_zero_for_always_best() {
        // 99/100 vs 1/100: loss of the winning variant is ~0.
        let variants = vec![binom_variant(99, 100), binom_variant(1, 100)];
        let r = bayesian_ab_binomial(&variants, 1.0, 1.0, 8000, 99).unwrap();
        assert!(r.expected_loss[0] < 1e-3, "loss[0] = {}", r.expected_loss[0]);
        assert!(r.expected_loss[1] > r.expected_loss[0]);
    }

    #[test]
    fn binomial_k_variants() {
        let variants = vec![binom_variant(65, 100), binom_variant(50, 100), binom_variant(35, 100)];
        let r = bayesian_ab_binomial(&variants, 1.0, 1.0, 8000, 5).unwrap();
        assert_eq!(r.p_best.len(), 3);
        assert!((r.p_best.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(r.p_best[0] > r.p_best[1] && r.p_best[1] > r.p_best[2]);
        assert_eq!(r.p_beats_control.len(), 3);
        assert!(r.p_beats_control[1] < 0.2 && r.p_beats_control[2] < 0.05);
    }

    #[test]
    fn normal_symmetric_identical_equal_p_best() {
        let variants = vec![
            NormalVariant { mean: 1.0, se: 0.1 },
            NormalVariant { mean: 1.0, se: 0.1 },
        ];
        let r = bayesian_ab_normal(&variants, 0.0, 5.0, 8000, 13).unwrap();
        assert!((r.p_best[0] - 0.5).abs() < 0.05);
        assert!((r.p_best[1] - 0.5).abs() < 0.05);
    }

    #[test]
    fn normal_posterior_mean_matches_formula() {
        // Known-variance conjugate: prior_sd huge -> posterior ~ data mean.
        let variants = vec![
            NormalVariant { mean: 2.0, se: 0.5 },
            NormalVariant { mean: 2.5, se: 0.5 },
        ];
        let r = bayesian_ab_normal(&variants, 0.0, 1000.0, 40000, 1).unwrap();
        assert!((r.posterior_mean[0] - 2.0).abs() < 1e-2, "{}", r.posterior_mean[0]);
        assert!((r.posterior_mean[1] - 2.5).abs() < 1e-2, "{}", r.posterior_mean[1]);
        // Relative uplift is positive (variant 1 mean > control mean).
        assert!(r.expected_relative_uplift[1] > 0.0);
        let (lo, hi) = r.relative_uplift_hdi95[1];
        let u = r.expected_relative_uplift[1];
        assert!(lo < u && hi > u, "HDI [{}, {}] must contain mean {}", lo, hi, u);
    }

    #[test]
    fn normal_expected_loss_ordering() {
        let variants = vec![
            NormalVariant { mean: 0.0, se: 0.2 },
            NormalVariant { mean: 1.0, se: 0.2 },
        ];
        let r = bayesian_ab_normal(&variants, 0.0, 10.0, 8000, 77).unwrap();
        assert!(r.expected_loss[1] < r.expected_loss[0]);
    }

    #[test]
    fn binomial_invalid_inputs() {
        let variants = vec![binom_variant(1, 10)];
        assert!(bayesian_ab_binomial(&variants, 1.0, 1.0, 100, 1).is_err());
        let variants = vec![binom_variant(11, 10), binom_variant(5, 10)];
        assert!(bayesian_ab_binomial(&variants, 1.0, 1.0, 100, 1).is_err());
    }

    #[test]
    fn shrinkage_known_tau_and_means() {
        // k=3 groups, known tau, se known; verify shrunk formula.
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: Some(0.5), n: None, sample_sd: None },
            ShrinkageGroup { mean: 2.0, se: Some(0.5), n: None, sample_sd: None },
            ShrinkageGroup { mean: 3.0, se: Some(0.5), n: None, sample_sd: None },
        ];
        let r = empirical_bayes_shrinkage(&groups, Some(1.0), Some(2.0)).unwrap();
        assert_eq!(r.tau, 1.0);
        assert!(!r.tau_estimated);
        // weights: w_i = 1/0.25 = 4, w_mu = 1 -> b_i = 1/(1+0.25) = 0.8
        for (i, b) in r.shrinkage_factors.iter().enumerate() {
            assert!((b - 0.8).abs() < 1e-12, "i={} b={}", i, b);
        }
        // posterior mean = (4*y + 2)/5
        assert!((r.shrunk[0] - (4.0 * 1.0 + 2.0) / 5.0).abs() < 1e-12);
        assert!((r.shrunk[1] - (4.0 * 2.0 + 2.0) / 5.0).abs() < 1e-12);
        assert!((r.shrunk[2] - (4.0 * 3.0 + 2.0) / 5.0).abs() < 1e-12);
        for (lo, hi) in &r.intervals95 {
            assert!(lo < hi);
        }
        assert!(r.resolved_ses.iter().all(|&s| (s - 0.5).abs() < 1e-12));
    }

    #[test]
    fn shrinkage_tau_zero_full_shrink() {
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: Some(0.5), n: None, sample_sd: None },
            ShrinkageGroup { mean: 2.0, se: Some(0.5), n: None, sample_sd: None },
        ];
        let r = empirical_bayes_shrinkage(&groups, Some(0.0), Some(5.0)).unwrap();
        assert!(r.shrunk.iter().all(|&s| (s - 5.0).abs() < 1e-12));
        assert!(r.shrinkage_factors.iter().all(|&b| b == 0.0));
    }

    #[test]
    fn shrinkage_tau_infinity_no_shrink() {
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: Some(0.5), n: None, sample_sd: None },
            ShrinkageGroup { mean: 2.0, se: Some(0.5), n: None, sample_sd: None },
        ];
        let r = empirical_bayes_shrinkage(&groups, Some(1e12), Some(2.0)).unwrap();
        for (i, s) in r.shrunk.iter().enumerate() {
            let expected = groups[i].mean;
            assert!((s - expected).abs() < 1e-6, "i={} s={}", i, s);
        }
        assert!(r.shrinkage_factors.iter().all(|&b| b > 1.0 - 1e-9));
    }

    #[test]
    fn shrinkage_estimated_tau_and_se_from_sd() {
        // Two groups, no se: infer se = sd / sqrt(n).
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: None, n: Some(100), sample_sd: Some(5.0) },
            ShrinkageGroup { mean: 2.0, se: None, n: Some(100), sample_sd: Some(5.0) },
        ];
        let r = empirical_bayes_shrinkage(&groups, None, Some(1.0)).unwrap();
        assert!(r.tau_estimated);
        let se = 5.0 / 10.0; // 0.5
        assert!((r.resolved_ses[0] - se).abs() < 1e-12);
        // k=2, two equal SEs -> moment estimator:
        // ss_total = (1 - 1.5)^2 + (2 - 1.5)^2 = 0.125
        // ss_se = 2 * 0.25 = 0.5 -> tau^2 = max(0, (0.125-0.5)/1) = 0
        assert!(r.tau == 0.0);
        assert!(r.shrunk.iter().all(|&s| (s - 1.0).abs() < 1e-8));
    }

    #[test]
    fn shrinkage_estimated_tau_positive() {
        let groups = vec![
            ShrinkageGroup { mean: 0.0, se: None, n: Some(100), sample_sd: Some(1.0) },
            ShrinkageGroup { mean: 2.0, se: None, n: Some(100), sample_sd: Some(1.0) },
            ShrinkageGroup { mean: 4.0, se: None, n: Some(100), sample_sd: Some(1.0) },
        ];
        let r = empirical_bayes_shrinkage(&groups, None, None).unwrap();
        // ybar = 2; ss_total = 4+0+4 = 8; ss_se = 3 * 0.01 = 0.03
        // tau^2 = (8 - 0.03)/2 = 3.985 ; tau = 1.99625...
        let expected_tau2 = (8.0f64 - 0.03) / 2.0;
        assert!((r.tau * r.tau - expected_tau2).abs() < 1e-12);
        // shrunk should be between group mean and global mean 2.0
        assert!(r.shrunk[0] > 0.0 && r.shrunk[0] < 2.0);
        assert!(r.shrunk[2] > 2.0 && r.shrunk[2] < 4.0);
        for (lo, hi) in &r.intervals95 {
            assert!(lo <= hi);
        }
    }

    #[test]
    fn shrinkage_invalid_inputs() {
        let groups = vec![ShrinkageGroup { mean: 1.0, se: Some(0.5), n: None, sample_sd: None }];
        assert!(empirical_bayes_shrinkage(&groups, None, None).is_err());
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: Some(0.5), n: None, sample_sd: None },
            ShrinkageGroup { mean: 2.0, se: Some(0.0), n: None, sample_sd: None },
        ];
        assert!(empirical_bayes_shrinkage(&groups, None, None).is_err());
    }

    #[test]
    fn deterministic_reproducibility() {
        let variants = vec![binom_variant(70, 100), binom_variant(50, 100)];
        let r1 = bayesian_ab_binomial(&variants, 1.0, 1.0, 2000, 12345).unwrap();
        let r2 = bayesian_ab_binomial(&variants, 1.0, 1.0, 2000, 12345).unwrap();
        assert_eq!(r1, r2);
    }
}

