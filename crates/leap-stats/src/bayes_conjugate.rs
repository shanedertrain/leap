//! LEAP exact conjugate Bayesian inference module (GPL-3.0-or-later).
//!
//! Exact posterior inference for four conjugate families, built on `statrs`:
//!
//! * Beta-Binomial (proportion inference)
//! * Gamma-Poisson (rate inference)
//! * Normal-Normal (known sigma)
//! * Normal-Inverse-Gamma (unknown mean & variance -> Student-t marginal posterior for mu)
//!
//! For each family the scalar marginal posterior parameter ships with exact
//! posterior mean / median / mode, equal-tailed credible interval, shortest
//! Highest Density Interval (HDI, via unimodal minimization), analytical
//! Bayes Factor BF10 (Savage-Dickey density-ratio against a point null),
//! ROPE probability `P(theta in [lo, hi])`, and a posterior predictive
//! summary.

use statrs::distribution::{Beta, Continuous, ContinuousCDF, Gamma, Normal, StudentsT};
use statrs::statistics::{Distribution as DistStats, Mode};
use thiserror::Error;

/// Errors raised when family parameters are invalid.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ConjugateError {
    #[error("prior shape(s) must be positive")]
    InvalidShape,
    #[error("prior rate/scale must be positive")]
    InvalidRate,
    #[error("data must be non-negative and trials must be positive")]
    InvalidData,
    #[error("successes cannot exceed trials")]
    InvalidCounts,
    #[error("sigma must be positive")]
    InvalidSigma,
    #[error("n must be positive")]
    InvalidN,
    #[error("alpha must be in (0, 1)")]
    InvalidAlpha,
}

/// Equal-tailed and HDI bounds plus the underlying marginal-posterior statistics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScalarSummary {
    /// Posterior mean (None if it does not exist, e.g. heavy-tailed t).
    pub mean: Option<f64>,
    /// Posterior median.
    pub median: f64,
    /// Posterior mode (None if it does not exist, e.g. monotone beta).
    pub mode: Option<f64>,
    /// Equal-tailed credible interval at level `1 - alpha`.
    pub equal_tailed: (f64, f64),
    /// Shortest Highest Density Interval at level `1 - alpha`.
    pub hdi: (f64, f64),
    /// Level of the intervals above (e.g. `0.05` for 95%).
    pub alpha: f64,
}

/// Posterior predictive summary for a future observation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Predictive {
    /// Predictive mean (None if it does not exist).
    pub mean: Option<f64>,
    /// Predictive variance (None if it does not exist).
    pub variance: Option<f64>,
    /// Predictive mode (None if it does not exist).
    pub mode: Option<f64>,
}

/// Shortest Highest Density Interval for a unimodal continuous posterior.
///
/// Minimizes `width(b) = b - a(b)` over the upper endpoint `b`, where
/// `a(b)` solves `cdf(b) - cdf(a) = 1 - alpha`. Width is minimized with a
/// golden-section search over `b`; the bracket starts where `cdf(b) >= 1 - alpha`.
fn hdi_bounds<D: ContinuousCDF<f64, f64>>(dist: &D, alpha: f64) -> (f64, f64) {
    let mass = 1.0 - alpha;
    let lo = dist.inverse_cdf(mass.min(1.0 - 1e-12));
    let hi = dist.inverse_cdf(1.0 - 1e-8);
    if !(lo.is_finite() && hi.is_finite()) || hi <= lo {
        return (dist.inverse_cdf(alpha / 2.0), dist.inverse_cdf(1.0 - alpha / 2.0));
    }
    let objective = |b: f64| -> f64 {
        let p = dist.cdf(b) - mass;
        if p <= 1e-12 {
            return f64::INFINITY;
        }
        b - dist.inverse_cdf(p)
    };

    let gr = 0.3819660112501051; // 2 - phi, golden-section offset
    let mut a = lo;
    let mut b = hi;
    for _ in 0..200 {
        let width = b - a;
        if width < (hi - lo) * 1e-13 {
            break;
        }
        let c = b - gr * width;
        let d = a + gr * width;
        let fc = objective(c);
        let fd = objective(d);
        if fd > fc {
            a = d;
        } else {
            b = c;
        }
    }
    let mut best_b = a;
    let mut best_obj = objective(a);
    for cand in [b, (a + b) / 2.0] {
        let fo = objective(cand);
        if fo < best_obj {
            best_b = cand;
            best_obj = fo;
        }
    }
    let best_a = dist.inverse_cdf((dist.cdf(best_b) - mass).max(1e-12));
    if !(best_a.is_finite() && best_b.is_finite()) || best_b <= best_a {
        return (dist.inverse_cdf(alpha / 2.0), dist.inverse_cdf(1.0 - alpha / 2.0));
    }
    (best_a, best_b)
}

fn check_alpha(alpha: f64) -> Result<(), ConjugateError> {
    if !(0.0..1.0).contains(&alpha) {
        return Err(ConjugateError::InvalidAlpha);
    }
    Ok(())
}

/// Build the scalar posterior summary from a statrs distribution.
fn scalar_summary<D>(dist: &D, alpha: f64) -> ScalarSummary
where
    D: ContinuousCDF<f64, f64> + Continuous<f64, f64> + DistStats<f64> + Mode<Option<f64>> + Clone,
{
    let equal_tailed = (dist.inverse_cdf(alpha / 2.0), dist.inverse_cdf(1.0 - alpha / 2.0));
    let hdi = hdi_bounds(dist, alpha);
    ScalarSummary {
        mean: dist.mean(),
        median: dist.inverse_cdf(0.5),
        mode: dist.mode(),
        equal_tailed,
        hdi,
        alpha,
    }
}

/// Beta-Binomial family: `theta ~ Beta(alpha0, beta0)`, data `s` successes in
/// `n` trials. Posterior `Beta(alpha0 + s, beta0 + n - s)`.
pub struct BetaBinomial {
    prior_alpha: f64,
    prior_beta: f64,
    successes: u64,
    trials: u64,
}

impl BetaBinomial {
    pub fn new(prior_alpha: f64, prior_beta: f64, successes: u64, trials: u64) -> Result<Self, ConjugateError> {
        if !(prior_alpha > 0.0 && prior_beta > 0.0) {
            return Err(ConjugateError::InvalidShape);
        }
        if trials == 0 {
            return Err(ConjugateError::InvalidData);
        }
        if successes > trials {
            return Err(ConjugateError::InvalidCounts);
        }
        Ok(Self { prior_alpha, prior_beta, successes, trials })
    }

    pub fn posterior_alpha(&self) -> f64 {
        self.prior_alpha + self.successes as f64
    }

    pub fn posterior_beta(&self) -> f64 {
        self.prior_beta + (self.trials - self.successes) as f64
    }

    pub fn posterior(&self) -> Beta {
        Beta::new(self.posterior_alpha(), self.posterior_beta()).unwrap()
    }

    pub fn summary(&self, alpha: f64) -> Result<ScalarSummary, ConjugateError> {
        check_alpha(alpha)?;
        Ok(scalar_summary(&self.posterior(), alpha))
    }

    /// Savage-Dickey density-ratio Bayes factor BF10 for the point null
    /// `theta == theta0` against the free-proportion alternative.
    pub fn bayes_factor(&self, theta0: f64) -> Result<f64, ConjugateError> {
        if !(0.0..=1.0).contains(&theta0) {
            return Err(ConjugateError::InvalidData);
        }
        let prior = Beta::new(self.prior_alpha, self.prior_beta).unwrap();
        let posterior = self.posterior();
        Ok(posterior.pdf(theta0) / prior.pdf(theta0))
    }

    /// Posterior probability that `theta` lies in `[lo, hi]`.
    pub fn rope_probability(&self, lo: f64, hi: f64) -> Result<f64, ConjugateError> {
        if !(0.0..=1.0).contains(&lo) || !(0.0..=1.0).contains(&hi) || lo > hi {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        Ok(post.cdf(hi) - post.cdf(lo))
    }

    /// Posterior predictive summary for a future count over `future_trials`.
    pub fn predictive(&self, future_trials: u64) -> Result<Predictive, ConjugateError> {
        if future_trials == 0 {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        let m = future_trials as f64;
        let mean_theta = post.mean().unwrap();
        let alpha = self.posterior_alpha();
        let beta = self.posterior_beta();
        let s = alpha + beta;
        let mean_theta_sq = alpha * (alpha + 1.0) / (s * (s + 1.0));
        let var_theta = mean_theta_sq - mean_theta * mean_theta;
        let mean = m * mean_theta;
        let variance = m * (mean_theta - mean_theta_sq) + m * m * var_theta;
        Ok(Predictive { mean: Some(mean), variance: Some(variance), mode: None })
    }
}

/// Gamma-Poisson family: `lambda ~ Gamma(shape0, rate0)`, data `events`
/// events over exposure `t`. Posterior `Gamma(shape0 + events, rate0 + t)`.
pub struct GammaPoisson {
    prior_shape: f64,
    prior_rate: f64,
    events: f64,
    exposure: f64,
}

impl GammaPoisson {
    pub fn new(prior_shape: f64, prior_rate: f64, events: f64, exposure: f64) -> Result<Self, ConjugateError> {
        if !(prior_shape > 0.0) {
            return Err(ConjugateError::InvalidShape);
        }
        if !(prior_rate > 0.0) {
            return Err(ConjugateError::InvalidRate);
        }
        if events < 0.0 || exposure < 0.0 || events.is_nan() || exposure.is_nan() {
            return Err(ConjugateError::InvalidData);
        }
        Ok(Self { prior_shape, prior_rate, events, exposure })
    }

    pub fn posterior_shape(&self) -> f64 {
        self.prior_shape + self.events
    }

    pub fn posterior_rate(&self) -> f64 {
        self.prior_rate + self.exposure
    }

    pub fn posterior(&self) -> Gamma {
        Gamma::new(self.posterior_shape(), self.posterior_rate()).unwrap()
    }

    pub fn summary(&self, alpha: f64) -> Result<ScalarSummary, ConjugateError> {
        check_alpha(alpha)?;
        Ok(scalar_summary(&self.posterior(), alpha))
    }

    /// Savage-Dickey BF10 for the point null `lambda == lambda0`.
    pub fn bayes_factor(&self, lambda0: f64) -> Result<f64, ConjugateError> {
        if !(lambda0 > 0.0) {
            return Err(ConjugateError::InvalidData);
        }
        let prior = Gamma::new(self.prior_shape, self.prior_rate).unwrap();
        let posterior = self.posterior();
        Ok(posterior.pdf(lambda0) / prior.pdf(lambda0))
    }

    pub fn rope_probability(&self, lo: f64, hi: f64) -> Result<f64, ConjugateError> {
        if !(lo >= 0.0) || !(hi >= 0.0) || lo > hi {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        Ok(post.cdf(hi) - post.cdf(lo))
    }

    /// Posterior predictive summary for `future_exposure` units of exposure.
    pub fn predictive(&self, future_exposure: f64) -> Result<Predictive, ConjugateError> {
        if !(future_exposure > 0.0) {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        let mean_lam = post.mean().unwrap();
        let var_lam = post.variance().unwrap();
        let t = future_exposure;
        Ok(Predictive {
            mean: Some(t * mean_lam),
            variance: Some(t * mean_lam + t * t * var_lam),
            mode: None,
        })
    }
}

/// Normal-Normal family (known sigma): `mu ~ Normal(mu0, tau0^2)`, data are a
/// sample mean `x_bar` of `n` observations. Posterior Normal(mu_n, tau_n^2).
pub struct NormalNormal {
    mu0: f64,
    tau0: f64,
    sigma: f64,
    n: u64,
    x_bar: f64,
}

impl NormalNormal {
    pub fn new(mu0: f64, tau0: f64, sigma: f64, n: u64, x_bar: f64) -> Result<Self, ConjugateError> {
        if !(tau0 > 0.0) {
            return Err(ConjugateError::InvalidRate);
        }
        if !(sigma > 0.0) {
            return Err(ConjugateError::InvalidSigma);
        }
        if n == 0 {
            return Err(ConjugateError::InvalidN);
        }
        if !x_bar.is_finite() || !mu0.is_finite() {
            return Err(ConjugateError::InvalidData);
        }
        Ok(Self { mu0, tau0, sigma, n, x_bar })
    }

    pub fn posterior_variance(&self) -> f64 {
        let tau0_sq = self.tau0 * self.tau0;
        (1.0 / tau0_sq + self.n as f64 / (self.sigma * self.sigma)).recip()
    }

    pub fn posterior_mean(&self) -> f64 {
        let tau0_sq = self.tau0 * self.tau0;
        self.posterior_variance() * (self.mu0 / tau0_sq + self.n as f64 * self.x_bar / (self.sigma * self.sigma))
    }

    pub fn posterior(&self) -> Normal {
        Normal::new(self.posterior_mean(), self.posterior_variance().sqrt()).unwrap()
    }

    pub fn summary(&self, alpha: f64) -> Result<ScalarSummary, ConjugateError> {
        check_alpha(alpha)?;
        Ok(scalar_summary(&self.posterior(), alpha))
    }

    /// Savage-Dickey BF10 for the point null `mu == mu0_pt`.
    pub fn bayes_factor(&self, mu0_pt: f64) -> Result<f64, ConjugateError> {
        let prior = Normal::new(self.mu0, self.tau0).unwrap();
        let posterior = self.posterior();
        Ok(posterior.pdf(mu0_pt) / prior.pdf(mu0_pt))
    }

    pub fn rope_probability(&self, lo: f64, hi: f64) -> Result<f64, ConjugateError> {
        if lo > hi {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        Ok(post.cdf(hi) - post.cdf(lo))
    }

    /// Posterior predictive summary for a new observation (known sigma).
    pub fn predictive(&self) -> Predictive {
        let mu = self.posterior_mean();
        Predictive {
            mean: Some(mu),
            variance: Some(self.sigma * self.sigma + self.posterior_variance()),
            mode: Some(mu),
        }
    }
}

/// Normal-Inverse-Gamma family (unknown mean & variance):
/// `sigma^2 ~ InvGamma(a0, b0)`, `mu | sigma^2 ~ Normal(mu0, sigma^2 / kappa0)`.
///
/// Marginal posterior for mu is Student-t with degrees of freedom `2 * a_n`,
/// location `mu_n`, and scale `sqrt(b_n (kappa_n + 1) / (a_n kappa_n))`.
pub struct NormalInverseGamma {
    mu0: f64,
    kappa0: f64,
    alpha0: f64,
    beta0: f64,
    n: u64,
    x_bar: f64,
    sum_sq_dev: f64,
}

impl NormalInverseGamma {
    /// `sum_sq_dev` is `sum((x_i - x_bar)^2)` over the `n` observations.
    pub fn new(
        mu0: f64,
        kappa0: f64,
        alpha0: f64,
        beta0: f64,
        n: u64,
        x_bar: f64,
        sum_sq_dev: f64,
    ) -> Result<Self, ConjugateError> {
        if !(kappa0 > 0.0) {
            return Err(ConjugateError::InvalidRate);
        }
        if !(alpha0 > 0.0) || !(beta0 > 0.0) {
            return Err(ConjugateError::InvalidShape);
        }
        if n == 0 {
            return Err(ConjugateError::InvalidN);
        }
        if sum_sq_dev < 0.0 || !sum_sq_dev.is_finite() || !x_bar.is_finite() || !mu0.is_finite() {
            return Err(ConjugateError::InvalidData);
        }
        Ok(Self { mu0, kappa0, alpha0, beta0, n, x_bar, sum_sq_dev })
    }

    pub fn kappa_n(&self) -> f64 {
        self.kappa0 + self.n as f64
    }

    pub fn mu_n(&self) -> f64 {
        (self.kappa0 * self.mu0 + self.n as f64 * self.x_bar) / self.kappa_n()
    }

    pub fn alpha_n(&self) -> f64 {
        self.alpha0 + self.n as f64 / 2.0
    }

    pub fn beta_n(&self) -> f64 {
        let n = self.n as f64;
        self.beta0
            + 0.5 * self.sum_sq_dev
            + self.kappa0 * n * (self.x_bar - self.mu0).powi(2) / (2.0 * self.kappa_n())
    }

    /// Posterior degrees of freedom `2 * a_n`.
    pub fn nu(&self) -> f64 {
        2.0 * self.alpha_n()
    }

    /// Posterior t scale for mu.
    pub fn scale_mu_n(&self) -> f64 {
        (self.beta_n() * (self.kappa_n() + 1.0) / (self.alpha_n() * self.kappa_n())).sqrt()
    }

    /// Marginal posterior for mu (Student-t).
    pub fn posterior(&self) -> StudentsT {
        StudentsT::new(self.mu_n(), self.scale_mu_n(), self.nu()).unwrap()
    }

    /// Marginal prior for mu: Student-t with `2 * alpha0` dof, location mu0,
    /// scale `sqrt(beta0 (kappa0 + 1) / (alpha0 kappa0))`.
    pub fn prior_mu(&self) -> StudentsT {
        StudentsT::new(
            self.mu0,
            (self.beta0 * (self.kappa0 + 1.0) / (self.alpha0 * self.kappa0)).sqrt(),
            2.0 * self.alpha0,
        )
        .unwrap()
    }

    pub fn summary(&self, alpha: f64) -> Result<ScalarSummary, ConjugateError> {
        check_alpha(alpha)?;
        Ok(scalar_summary(&self.posterior(), alpha))
    }

    /// Savage-Dickey BF10 for the point null `mu == mu0_pt`.
    pub fn bayes_factor(&self, mu0_pt: f64) -> Result<f64, ConjugateError> {
        let prior = self.prior_mu();
        let posterior = self.posterior();
        Ok(posterior.pdf(mu0_pt) / prior.pdf(mu0_pt))
    }

    pub fn rope_probability(&self, lo: f64, hi: f64) -> Result<f64, ConjugateError> {
        if lo > hi {
            return Err(ConjugateError::InvalidData);
        }
        let post = self.posterior();
        Ok(post.cdf(hi) - post.cdf(lo))
    }

    /// Posterior predictive summary for a new observation.
    pub fn predictive(&self) -> Predictive {
        let mu = self.mu_n();
        let scale_sq = self.beta_n() * (self.kappa_n() + 1.0) / (self.alpha_n() * self.kappa_n());
        let nu = self.nu();
        let mean = if nu > 1.0 { Some(mu) } else { None };
        let variance = if nu > 2.0 { Some(scale_sq * nu / (nu - 2.0)) } else { None };
        Predictive { mean, variance, mode: Some(mu) }
    }
}

#[cfg(test)]
mod tests {
    // Closed-form reference values were computed independently of the
    // implementation (plain `math.lgamma` / `math.erf` / continued-fraction
    // regularized incomplete beta, plus elementary Gamma/Normal/t formulas)
    // and hardcoded here. The tests therefore do not re-derive expectations
    // from the same code paths the implementation uses.
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "expected {a} ~ {b} (tol {tol})");
    }

    // ---------- Beta-Binomial ----------

    #[test]
    fn beta_binomial_closed_form() {
        // Beta(2,3) prior, 7 successes in 10 trials -> posterior Beta(9,6).
        let bb = BetaBinomial::new(2.0, 3.0, 7, 10).unwrap();
        close(bb.posterior_alpha(), 9.0, 1e-12);
        close(bb.posterior_beta(), 6.0, 1e-12);
        let s = bb.summary(0.05).unwrap();
        // Reference: mean a/(a+b) = 0.6, mode (a-1)/(a+b-2) = 8/13.
        close(s.mean.unwrap(), 0.6, 1e-12);
        close(s.mode.unwrap(), 8.0 / 13.0, 1e-12);
        // Reference quantile/HDI endpoints (independent incomplete-beta computation).
        close(s.median, 0.6045567443921196, 1e-8);
        close(s.equal_tailed.0, 0.3513801106159914, 1e-8);
        close(s.equal_tailed.1, 0.8233889100178822, 1e-8);
        close(s.hdi.0, 0.36123378688922414, 1e-7);
        close(s.hdi.1, 0.8318303018027334, 1e-7);
        assert!(s.hdi.1 - s.hdi.0 <= s.equal_tailed.1 - s.equal_tailed.0 + 1e-8);
        // Savage-Dickey BF10 at theta0 = 0.5 against prior Beta(2,3):
        // independent pdf ratio f_post(0.5)/f_prior(0.5).
        let bf = bb.bayes_factor(0.5).unwrap();
        close(bf, 1.466308593750004, 1e-8);
        // ROPE: P(0.2 <= theta <= 0.8) (independent incomplete-beta CDF).
        let rope = bb.rope_probability(0.2, 0.8).unwrap();
        close(rope, 0.9557636898816, 1e-8);
        // Predictive mean: m * E[theta] = 10 * 0.6.
        let pred = bb.predictive(10).unwrap();
        close(pred.mean.unwrap(), 6.0, 1e-12);
    }

    #[test]
    fn beta_binomial_invalid() {
        assert!(BetaBinomial::new(0.0, 3.0, 0, 10).is_err());
        assert!(BetaBinomial::new(2.0, 3.0, 11, 10).is_err());
        assert!(BetaBinomial::new(2.0, 3.0, 0, 0).is_err());
    }

    // ---------- Gamma-Poisson ----------

    #[test]
    fn gamma_poisson_closed_form() {
        // Gamma(2, 1) prior, 5 events over exposure 3 -> Gamma(7, 4).
        let gp = GammaPoisson::new(2.0, 1.0, 5.0, 3.0).unwrap();
        close(gp.posterior_shape(), 7.0, 1e-12);
        close(gp.posterior_rate(), 4.0, 1e-12);
        let s = gp.summary(0.05).unwrap();
        // Reference: mean k/r = 1.75, mode (k-1)/r = 1.5.
        close(s.mean.unwrap(), 7.0 / 4.0, 1e-12);
        close(s.mode.unwrap(), 6.0 / 4.0, 1e-12);
        // Reference quantile/HDI endpoints (independent Poisson-sum CDF).
        close(s.median, 1.6674092686374427, 1e-8);
        close(s.equal_tailed.0, 0.7035907628799658, 1e-8);
        close(s.equal_tailed.1, 3.2648685056296705, 1e-8);
        close(s.hdi.0, 0.5875581136854326, 1e-7);
        close(s.hdi.1, 3.0655867771637233, 1e-7);
        assert!(s.hdi.1 - s.hdi.0 <= s.equal_tailed.1 - s.equal_tailed.0 + 1e-8);
        // Savage-Dickey BF10 at lambda0 = 1.0: independent pdf ratio.
        let bf = gp.bayes_factor(1.0).unwrap();
        close(bf, 1.1329324001931693, 1e-8);
        // ROPE: P(1.0 <= lambda <= 3.0) (independent Poisson-sum CDF).
        let rope = gp.rope_probability(1.0, 3.0).unwrap();
        close(rope, 0.843503714708775, 1e-8);
        let pred = gp.predictive(2.0).unwrap();
        close(pred.mean.unwrap(), 2.0 * 7.0 / 4.0, 1e-12);
    }

    #[test]
    fn gamma_poisson_invalid() {
        assert!(GammaPoisson::new(0.0, 1.0, 5.0, 3.0).is_err());
        assert!(GammaPoisson::new(2.0, 0.0, 5.0, 3.0).is_err());
        assert!(GammaPoisson::new(2.0, 1.0, -1.0, 3.0).is_err());
    }

    // ---------- Normal-Normal ----------

    #[test]
    fn normal_normal_closed_form() {
        // mu ~ N(0, 2^2), sigma = 1, n = 4, x_bar = 1.0.
        let nn = NormalNormal::new(0.0, 2.0, 1.0, 4, 1.0).unwrap();
        let tau0_sq = 4.0;
        let v_n = 1.0 / (1.0 / tau0_sq + 4.0 / 1.0); // 1/(0.25+4) = 4/17
        let mu_n = v_n * (0.0 / tau0_sq + 4.0 * 1.0 / 1.0);
        close(nn.posterior_variance(), v_n, 1e-12);
        close(nn.posterior_mean(), mu_n, 1e-12);
        close(v_n, 0.23529411764705882, 1e-12);
        close(mu_n, 0.9411764705882353, 1e-12);
        let s = nn.summary(0.05).unwrap();
        close(s.mean.unwrap(), mu_n, 1e-12);
        close(s.mode.unwrap(), mu_n, 1e-12);
        close(s.median, mu_n, 1e-9);
        // Analytic references: z_{0.975} = 1.959963984540054; the symmetric
        // normal HDI equals the equal-tailed interval.
        let sd_n = v_n.sqrt();
        let z = 1.959963984540054;
        close(s.equal_tailed.0, mu_n - z * sd_n, 1e-10);
        close(s.equal_tailed.1, mu_n + z * sd_n, 1e-10);
        close(s.hdi.0, mu_n - z * sd_n, 1e-8);
        close(s.hdi.1, mu_n + z * sd_n, 1e-8);
        // Savage-Dickey BF10 at mu = 0: independent normal pdf ratio.
        let bf = nn.bayes_factor(0.0).unwrap();
        close(bf, 0.6276665222058934, 1e-8);
        // ROPE: P(-1 <= mu <= 3) (independent normal CDF).
        let rope = nn.rope_probability(-1.0, 3.0).unwrap();
        close(rope, 0.9999576135590007, 1e-8);
        let pred = nn.predictive();
        close(pred.mean.unwrap(), mu_n, 1e-12);
        close(pred.variance.unwrap(), 1.0 + v_n, 1e-12);
    }

    #[test]
    fn normal_normal_invalid() {
        assert!(NormalNormal::new(0.0, 0.0, 1.0, 4, 1.0).is_err());
        assert!(NormalNormal::new(0.0, 2.0, 0.0, 4, 1.0).is_err());
        assert!(NormalNormal::new(0.0, 2.0, 1.0, 0, 1.0).is_err());
    }

    // ---------- Normal-Inverse-Gamma ----------

    #[test]
    fn nig_marginal_posterior_closed_form() {
        // mu0 = 0, kappa0 = 1, a0 = 1, b0 = 1, n = 6, x_bar = 0.8, ss = 3.0
        let nig = NormalInverseGamma::new(0.0, 1.0, 1.0, 1.0, 6, 0.8, 3.0).unwrap();
        let kappa_n = 7.0;
        let mu_n = (0.0 * 1.0 + 6.0 * 0.8) / kappa_n;
        let alpha_n = 1.0 + 3.0; // a0 + n/2
        let beta_n = 1.0 + 0.5 * 3.0 + 1.0 * 6.0 * 0.64 / (2.0 * kappa_n);
        close(nig.kappa_n(), kappa_n, 1e-12);
        close(nig.mu_n(), mu_n, 1e-12);
        close(nig.alpha_n(), alpha_n, 1e-12);
        close(nig.beta_n(), beta_n, 1e-12);
        close(nig.nu(), 2.0 * alpha_n, 1e-12);
        let post = nig.posterior();
        close(post.location(), mu_n, 1e-12);
        close(post.freedom(), 2.0 * alpha_n, 1e-12);
        // Marginal posterior is symmetric t centered at mu_n: median = mode = mu_n.
        let s = nig.summary(0.05).unwrap();
        close(s.median, mu_n, 1e-9);
        close(s.mode.unwrap(), mu_n, 1e-12);
        // Reference ET/HDI endpoints (independent t-CDF computation). Symmetric
        // unimodal t => HDI equals the equal-tailed interval.
        close(s.equal_tailed.0, -1.3673457648012373, 1e-6);
        close(s.equal_tailed.1, 2.738774336229808, 1e-6);
        close(s.hdi.0, -1.3673457648012373, 1e-6);
        close(s.hdi.1, 2.738774336229808, 1e-6);
        // Savage-Dickey BF10 at mu = 0: independent t pdf ratio.
        let bf = nig.bayes_factor(0.0).unwrap();
        close(bf, 1.2592113799957398, 1e-8);
        // ROPE: P(-0.5 <= mu <= 1.5) (independent t CDF).
        let rope = nig.rope_probability(-0.5, 1.5).unwrap();
        close(rope, 0.6966234141523656, 1e-8);
        // Predictive: t-scale^2 = beta_n (kappa_n+1)/(alpha_n kappa_n).
        let pred = nig.predictive();
        close(pred.mean.unwrap(), mu_n, 1e-12);
        let nu = 2.0 * alpha_n;
        let scale_sq = beta_n * (kappa_n + 1.0) / (alpha_n * kappa_n);
        close(pred.variance.unwrap(), scale_sq * nu / (nu - 2.0), 1e-12);
        close(pred.variance.unwrap(), 1.0568707482993198, 1e-8);
    }

    #[test]
    fn nig_invalid() {
        assert!(NormalInverseGamma::new(0.0, 0.0, 1.0, 1.0, 6, 0.8, 3.0).is_err());
        assert!(NormalInverseGamma::new(0.0, 1.0, 0.0, 1.0, 6, 0.8, 3.0).is_err());
        assert!(NormalInverseGamma::new(0.0, 1.0, 1.0, 0.0, 6, 0.8, 3.0).is_err());
        assert!(NormalInverseGamma::new(0.0, 1.0, 1.0, 1.0, 0, 0.8, 3.0).is_err());
        assert!(NormalInverseGamma::new(0.0, 1.0, 1.0, 1.0, 6, 0.8, -1.0).is_err());
    }
}
