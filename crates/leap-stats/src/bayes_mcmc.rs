//! LEAP multi-chain Bayesian inference module (GPL-3.0-or-later).
//!
//! Deterministic, pure-Rust multi-chain Hamiltonian Monte Carlo (HMC) with
//! adaptive step-size warmup, a random-walk Metropolis-Hastings fallback, and
//! split-Rhat / lag-autocorrelation ESS / HDI / WAIC diagnostics.
//!
//! Models:
//! 1. Bayesian Linear Regression (normal prior on beta, Normal prior on
//!    log-sigma) — OLS posterior.
//! 2. Bayesian Logistic Regression (normal priors on beta).
//!
//! NOTE: the workspace-level `rand` crate is not a dependency of this crate
//! (only this file is in scope for the task), so the deterministic PRNG is
//! implemented locally as splitmix64. Fixed seeds make runs fully deterministic
//! with no external MCMC crates.

use std::f64::consts::PI;
use std::time::Instant;

// ---------------------------------------------------------------------------
// Deterministic PRNG (splitmix64) — fixed seed, no external entropy
// ---------------------------------------------------------------------------

struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Rng { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Standard normal via Box-Muller.
    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_f64().max(1e-300);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }
}

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

/// Design matrix rows (include an intercept column yourself if wanted) and the
/// target vector. For logistic regression `y` must be 0/1.
#[derive(Clone, Debug)]
pub struct RegressionData {
    pub x: Vec<Vec<f64>>,
    pub y: Vec<f64>,
}

impl RegressionData {
    pub fn new(x: Vec<Vec<f64>>, y: Vec<f64>) -> Result<Self, BayesError> {
        if x.len() != y.len() {
            return Err(BayesError::Shape("x rows and y lengths differ"));
        }
        if x.is_empty() {
            return Err(BayesError::Shape("no observations"));
        }
        let k = x[0].len();
        if k == 0 {
            return Err(BayesError::Shape("no covariates"));
        }
        if x.iter().any(|row| row.len() != k) {
            return Err(BayesError::Shape("ragged x rows"));
        }
        Ok(RegressionData { x, y })
    }

    fn n(&self) -> usize {
        self.y.len()
    }

    fn k(&self) -> usize {
        self.x[0].len()
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum BayesError {
    #[error("shape error: {0}")]
    Shape(&'static str),
    #[error("invalid parameters: {0}")]
    InvalidParameters(&'static str),
}

// ---------------------------------------------------------------------------
// Posterior model trait
// ---------------------------------------------------------------------------

const PRIOR_SD: f64 = 10.0; // Normal(0, 10^2) on beta

trait PosteriorModel {
    /// Number of unconstrained parameters.
    fn dim(&self) -> usize;
    /// Initial parameter point.
    fn init(&self) -> Vec<f64>;
    /// Log joint density (log-likelihood + log-prior). NaN/-inf if invalid.
    fn log_joint(&self, theta: &[f64]) -> f64;
    /// Gradient of log_joint.
    fn grad(&self, theta: &[f64]) -> Vec<f64>;
    /// Per-observation log-likelihood (for WAIC).
    fn log_lik_per_obs(&self, theta: &[f64]) -> Vec<f64>;
    /// Number of observations.
    fn n_obs(&self) -> usize;
}


// ---------------------------------------------------------------------------
// Small linear algebra helper (Gaussian elimination, k x k)
// ---------------------------------------------------------------------------

fn solve_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
    let n = b.len();
    let mut x = vec![0.0; n];
    for col in 0..n {
        let mut pivot = col;
        for row in (col + 1)..n {
            if a[row][col].abs() > a[pivot][col].abs() {
                pivot = row;
            }
        }
        if a[pivot][col].abs() < 1e-12 {
            return vec![0.0; n]; // singular — return zero init
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        for row in (col + 1)..n {
            let factor = a[row][col] / a[col][col];
            if factor == 0.0 {
                continue;
            }
            for j in col..=n.min(a[row].len()).min(n) {
                // only up to n (square system)
                if j < a[row].len() && j < a[col].len() {
                    a[row][j] -= factor * a[col][j];
                }
            }
            b[row] -= factor * b[col];
        }
    }
    for col in (0..n).rev() {
        let mut sum = b[col];
        for j in (col + 1)..n {
            sum -= a[col][j] * x[j];
        }
        x[col] = sum / a[col][col];
    }
    x
}

/// Closed-form OLS estimate for the init point (beta_hat, residual sd).
fn ols_init_point(data: &RegressionData) -> (Vec<f64>, f64) {
    let n = data.n();
    let k = data.k();
    let mut xtx = vec![vec![0.0; k]; k];
    let mut xty = vec![0.0; k];
    for i in 0..n {
        for a in 0..k {
            xty[a] += data.x[i][a] * data.y[i];
            for b in 0..k {
                xtx[a][b] += data.x[i][a] * data.x[i][b];
            }
        }
    }
    let beta = solve_linear(xtx, xty);
    let mut sse = 0.0;
    for i in 0..n {
        let mut m = 0.0;
        for j in 0..k {
            m += data.x[i][j] * beta[j];
        }
        let r = data.y[i] - m;
        sse += r * r;
    }
    let sigma = (sse / (n.max(1)) as f64).sqrt().max(1e-3);
    (beta, sigma)
}

// --------------------------- OLS ---------------------------

struct OlsModel {
    data: RegressionData,
}

impl OlsModel {
    fn sse(&self, betas: &[f64]) -> (f64, Vec<f64>) {
        let mut sse = 0.0;
        let mut mu = Vec::with_capacity(self.data.n());
        for (i, row) in self.data.x.iter().enumerate() {
            let mut m = 0.0;
            for j in 0..self.data.k() {
                m += row[j] * betas[j];
            }
            mu.push(m);
            let r = self.data.y[i] - m;
            sse += r * r;
        }
        (sse, mu)
    }
}

impl PosteriorModel for OlsModel {
    fn dim(&self) -> usize {
        self.data.k() + 1
    }

    fn init(&self) -> Vec<f64> {
        let (beta, sigma) = ols_init_point(&self.data);
        let mut t = beta;
        t.push(sigma.ln());
        t
    }

    fn log_joint(&self, theta: &[f64]) -> f64 {
        let k = self.data.k();
        let betas = &theta[..k];
        let log_sigma = theta[k];
        if !log_sigma.is_finite() || betas.iter().any(|b| !b.is_finite()) {
            return f64::NEG_INFINITY;
        }
        let sigma = log_sigma.exp();
        if sigma <= 0.0 || !sigma.is_finite() {
            return f64::NEG_INFINITY;
        }
        let n = self.data.n() as f64;
        let (sse, _) = self.sse(betas);
        if !sse.is_finite() {
            return f64::NEG_INFINITY;
        }
        let sigma2 = sigma * sigma;
        let log_lik = -0.5 * n * (2.0 * PI).ln() - n * log_sigma - 0.5 * sse / sigma2;
        let beta_prior = -0.5 * betas.iter().map(|b| b * b).sum::<f64>()
            / (PRIOR_SD * PRIOR_SD)
            - (k as f64) * PRIOR_SD.ln()
            - 0.5 * (k as f64) * (2.0 * PI).ln();
        let log_sigma_prior = -0.5 * log_sigma * log_sigma - 0.5 * (2.0 * PI).ln();
        log_lik + beta_prior + log_sigma_prior
    }

    fn grad(&self, theta: &[f64]) -> Vec<f64> {
        let k = self.data.k();
        let betas = &theta[..k];
        let log_sigma = theta[k];
        let sigma = log_sigma.exp();
        let sigma2 = sigma * sigma;
        let n = self.data.n();
        let mut g = vec![0.0; k + 1];
        let mut mu = Vec::with_capacity(n);
        let mut sse = 0.0;
        let mut res = Vec::with_capacity(n);
        for (i, row) in self.data.x.iter().enumerate() {
            let mut m = 0.0;
            for j in 0..k {
                m += row[j] * betas[j];
            }
            mu.push(m);
            let r = self.data.y[i] - m;
            res.push(r);
            sse += r * r;
        }
        for j in 0..k {
            let mut s = 0.0;
            for i in 0..n {
                s += res[i] * self.data.x[i][j];
            }
            g[j] = s / sigma2 - betas[j] / (PRIOR_SD * PRIOR_SD);
        }
        g[k] = -(n as f64) + sse / sigma2 - log_sigma;
        g
    }

    fn log_lik_per_obs(&self, theta: &[f64]) -> Vec<f64> {
        let k = self.data.k();
        let betas = &theta[..k];
        let log_sigma = theta[k];
        let sigma2 = log_sigma.exp().powi(2);
        let mut out = Vec::with_capacity(self.data.n());
        for (i, row) in self.data.x.iter().enumerate() {
            let mut m = 0.0;
            for j in 0..k {
                m += row[j] * betas[j];
            }
            let r = self.data.y[i] - m;
            out.push(-0.5 * (2.0 * PI).ln() - log_sigma - 0.5 * r * r / sigma2);
        }
        out
    }

    fn n_obs(&self) -> usize {
        self.data.n()
    }
}

// --------------------------- Logistic ---------------------------

struct LogisticModel {
    data: RegressionData,
}

impl LogisticModel {
    fn log_denom(s: f64) -> f64 {
        s.max(0.0) + (-s.abs()).exp().ln_1p()
    }
}

impl PosteriorModel for LogisticModel {
    fn dim(&self) -> usize {
        self.data.k()
    }

    fn init(&self) -> Vec<f64> {
        let n = self.data.n();
        let mean_y = self.data.y.iter().sum::<f64>() / n as f64;
        let p = mean_y.clamp(1e-3, 1.0 - 1e-3);
        let mut t = vec![0.0; self.data.k()];
        t[0] = (p / (1.0 - p)).ln();
        t
    }

    fn log_joint(&self, theta: &[f64]) -> f64 {
        let k = self.data.k();
        if theta.len() != k || theta.iter().any(|v| !v.is_finite()) {
            return f64::NEG_INFINITY;
        }
        let mut log_lik = 0.0;
        for (i, row) in self.data.x.iter().enumerate() {
            let mut s = 0.0;
            for j in 0..k {
                s += row[j] * theta[j];
            }
            log_lik += self.data.y[i] * s - Self::log_denom(s);
        }
        let prior = -0.5 * theta.iter().map(|b| b * b).sum::<f64>()
            / (PRIOR_SD * PRIOR_SD)
            - (k as f64) * PRIOR_SD.ln()
            - 0.5 * (k as f64) * (2.0 * PI).ln();
        log_lik + prior
    }

    fn grad(&self, theta: &[f64]) -> Vec<f64> {
        let k = self.data.k();
        let mut g = vec![0.0; k];
        for (i, row) in self.data.x.iter().enumerate() {
            let mut s = 0.0;
            for j in 0..k {
                s += row[j] * theta[j];
            }
            let p = if s >= 0.0 {
                1.0 / (1.0 + (-s).exp())
            } else {
                let e = s.exp();
                e / (1.0 + e)
            };
            let r = self.data.y[i] - p;
            for j in 0..k {
                g[j] += r * row[j];
            }
        }
        for j in 0..k {
            g[j] -= theta[j] / (PRIOR_SD * PRIOR_SD);
        }
        g
    }

    fn log_lik_per_obs(&self, theta: &[f64]) -> Vec<f64> {
        let k = self.data.k();
        let mut out = Vec::with_capacity(self.data.n());
        for (i, row) in self.data.x.iter().enumerate() {
            let mut s = 0.0;
            for j in 0..k {
                s += row[j] * theta[j];
            }
            out.push(self.data.y[i] * s - Self::log_denom(s));
        }
        out
    }

    fn n_obs(&self) -> usize {
        self.data.n()
    }
}

// ---------------------------------------------------------------------------
// Config / results
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct HmcConfig {
    /// Number of chains (>= 2 for meaningful split-Rhat).
    pub chains: usize,
    /// Adaptation / warmup iterations.
    pub warmup: usize,
    /// Kept draws per chain (post-warmup).
    pub draws: usize,
    /// Base RNG seed; chain c uses seed = seed ^ (0x9E3779B97F4A7C15 * (c+1)).
    pub seed: u64,
    /// Target acceptance probability during warmup adaptation.
    pub target_accept: f64,
    /// Leapfrog steps per proposal.
    pub leapfrog_steps: usize,
}

impl Default for HmcConfig {
    fn default() -> Self {
        HmcConfig {
            chains: 4,
            warmup: 400,
            draws: 500,
            seed: 0x1245_0001,
            target_accept: 0.8,
            leapfrog_steps: 4,
        }
    }
}

impl HmcConfig {
    fn validate(&self) -> Result<(), BayesError> {
        if self.chains < 2 {
            return Err(BayesError::InvalidParameters(
                "chains must be >= 2 for multi-chain diagnostics",
            ));
        }
        if self.warmup == 0 {
            return Err(BayesError::InvalidParameters("warmup must be > 0"));
        }
        if self.draws == 0 {
            return Err(BayesError::InvalidParameters("draws must be > 0"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct FitResult {
    /// Parameter names (beta_0..beta_k, log_sigma for OLS).
    pub param_names: Vec<String>,
    /// Posterior mean over pooled draws.
    pub mean: Vec<f64>,
    /// Posterior SD over pooled draws.
    pub sd: Vec<f64>,
    /// 95% highest-density interval (shortest equal-mass window).
    pub hdi95: Vec<(f64, f64)>,
    /// 95% equal-tailed interval.
    pub ci95: Vec<(f64, f64)>,
    /// Split-Rhat per parameter (2*chains split halves).
    pub rhat: Vec<f64>,
    /// Lag-autocorrelation ESS per parameter.
    pub ess: Vec<f64>,
    /// Sum of pointwise log pointwise predictive densities.
    pub lppd: f64,
    /// Effective number of parameters (WAIC).
    pub p_waic: f64,
    /// WAIC = -2 * (lppd - p_waic).
    pub waic: f64,
    /// Per-chain fallback flag: true if random-walk MH was used instead of HMC.
    pub used_fallback: Vec<bool>,
    /// Per-chain divergence count (HMC).
    pub divergences: Vec<usize>,
    /// Total kept draws per chain.
    pub draws_per_chain: usize,
    /// Wall-clock time in seconds for the fit.
    pub elapsed_secs: f64,
}

// ---------------------------------------------------------------------------
// HMC sampler
// ---------------------------------------------------------------------------

fn chain_seed(seed: u64, chain: usize) -> u64 {
    seed ^ (0x9E3779B97F4A7C15u64.wrapping_mul(chain as u64 + 1))
}

/// Fixed-step-size leapfrog integrator. Returns diverged = true if the
/// trajectory leaves the finite-density region.
fn leapfrog(
    model: &impl PosteriorModel,
    theta: &[f64],
    v: &[f64],
    eps: f64,
    steps: usize,
) -> (Vec<f64>, Vec<f64>, bool) {
    let mut theta_new = theta.to_vec();
    let mut v_new = v.to_vec();
    let lj0 = model.log_joint(&theta_new);
    if !lj0.is_finite() {
        return (theta_new, v_new, true);
    }
    let mut g = model.grad(&theta_new);
    for _ in 0..steps {
        for j in 0..theta_new.len() {
            v_new[j] += 0.5 * eps * g[j];
        }
        for j in 0..theta_new.len() {
            theta_new[j] += eps * v_new[j];
        }
        let lj2 = model.log_joint(&theta_new);
        if !lj2.is_finite() {
            return (theta_new, v_new, true);
        }
        let g2 = model.grad(&theta_new);
        for j in 0..theta_new.len() {
            v_new[j] += 0.5 * eps * g2[j];
        }
        if !theta_new.iter().all(|x| x.is_finite()) || !v_new.iter().all(|x| x.is_finite()) {
            return (theta_new, v_new, true);
        }
        g = g2;
    }
    (theta_new, v_new, false)
}

/// One HMC proposal + accept/reject. Returns (new_theta, diverged).
fn hmc_step(
    model: &impl PosteriorModel,
    rng: &mut Rng,
    theta: &[f64],
    eps: f64,
    steps: usize,
) -> (Vec<f64>, bool) {
    let dim = model.dim();
    let v: Vec<f64> = (0..dim).map(|_| rng.next_normal()).collect();
    let lj0 = model.log_joint(theta);
    let kinetic0 = 0.5 * v.iter().map(|x| x * x).sum::<f64>();
    // H = kinetic + potential, potential = -log_joint
    let h0 = kinetic0 - lj0;
    let (theta_new, v_new, diverged) = leapfrog(model, theta, &v, eps, steps);
    if diverged {
        return (theta.to_vec(), true);
    }
    let lj_new = model.log_joint(&theta_new);
    if !lj_new.is_finite() {
        return (theta.to_vec(), true);
    }
    let kinetic_new = 0.5 * v_new.iter().map(|x| x * x).sum::<f64>();
    let h_new = kinetic_new - lj_new;
    // Acceptance prob = min(1, exp(H_old - H_new))
    let log_accept = (h0 - h_new).min(50.0);
    let accept = if log_accept >= 0.0 {
        true
    } else {
        rng.next_f64() < log_accept.exp()
    };
    if accept {
        (theta_new, false)
    } else {
        (theta.to_vec(), false)
    }
}

/// Random-walk Metropolis-Hastings fallback (fixed proposal sd, no adaptation).
fn mh_chain(
    model: &impl PosteriorModel,
    rng: &mut Rng,
    theta: &mut Vec<f64>,
    draws: usize,
    proposal_sd: f64,
) -> Vec<Vec<f64>> {
    let dim = model.dim();
    let mut out = Vec::with_capacity(draws);
    let mut log_lp = model.log_joint(theta);
    for _ in 0..draws {
        let mut theta_new = theta.clone();
        for j in 0..dim {
            theta_new[j] += proposal_sd * rng.next_normal();
        }
        let log_lp_new = model.log_joint(&theta_new);
        let accept = log_lp_new.is_finite() && (log_lp_new - log_lp >= 0.0 || rng.next_f64() < (log_lp_new - log_lp).exp());
        if accept {
            *theta = theta_new;
            log_lp = log_lp_new;
        }
        out.push(theta.clone());
    }
    out
}

fn run_chain(
    model: &impl PosteriorModel,
    config: &HmcConfig,
    chain_idx: usize,
) -> (Vec<Vec<f64>>, bool, usize) {
    let dim = model.dim();
    let mut rng = Rng::new(chain_seed(config.seed, chain_idx));
    let mut theta = model.init();
    if !model.log_joint(&theta).is_finite() {
        theta = vec![0.0; dim];
    }

    // Warmup: adaptive step-size (dual-averaging style with exponential
    // step-size control: log_step <- log_step + rho_t * (alpha - target)).
    let mut log_eps = 0.02_f64.ln(); // conservative start
    let mut divergences = 0usize;
    for t in 1..=config.warmup {
        let eps = log_eps.exp();
        let (theta_new, diverged) = hmc_step(model, &mut rng, &theta, eps, config.leapfrog_steps);
        let alpha = if theta_new == theta { 0.0 } else { 1.0 };
        if diverged {
            divergences += 1;
            log_eps = (log_eps - 0.35).max(-7.0); // strong shrink on divergence
        } else {
            // dual-averaging-style adaptive step-size update: grow the step
            // when acceptance exceeds the target, shrink it otherwise.
            let rho = 0.1_f64.min(1.0 / (1.0 + (t as f64 - 1.0) / 50.0));
            log_eps += rho * (alpha - config.target_accept);
        }
        log_eps = log_eps.max(-7.0).min(-1.4); // eps <= 0.25
        theta = theta_new;
    }
    let log_step_final = log_eps;

    // Divergence guard → random-walk MH fallback.
    let div_frac = divergences as f64 / config.warmup as f64;
    if div_frac > 0.30 {
        let mut mh_rng = Rng::new(chain_seed(config.seed, chain_idx).wrapping_add(1));
        let mut init = model.init();
        if !model.log_joint(&init).is_finite() {
            init = vec![0.0; dim];
        }
        let proposal_sd = 0.5_f64.min(1.0 / (dim as f64).sqrt());
        let draws_out = mh_chain(model, &mut mh_rng, &mut init, config.draws, proposal_sd);
        return (draws_out, true, divergences);
    }

    // Post-warmup sampling with the adapted step size.
    let eps_final = (log_step_final - 0.2).exp().min(0.2);
    let mut draws_out = Vec::with_capacity(config.draws);
    let mut theta_cur = theta;
    for _ in 0..config.draws {
        let (theta_new, _diverged) =
            hmc_step(model, &mut rng, &theta_cur, eps_final, config.leapfrog_steps);
        theta_cur = theta_new;
        draws_out.push(theta_cur.clone());
    }

    (draws_out, false, divergences)
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

fn sorted_quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let n = sorted.len();
    let pos = q * (n - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        return sorted[lo];
    }
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

/// 95% highest-density interval (shortest equal-mass window).
fn hdi(sorted: &[f64], mass: f64) -> (f64, f64) {
    let n = sorted.len();
    if n == 0 {
        return (f64::NAN, f64::NAN);
    }
    let w = ((mass * n as f64).ceil() as usize).max(1).min(n);
    let mut best_width = f64::INFINITY;
    let mut best_lo = sorted[0];
    let mut best_hi = sorted[w - 1];
    for i in 0..=(n - w) {
        let width = sorted[i + w - 1] - sorted[i];
        if width < best_width {
            best_width = width;
            best_lo = sorted[i];
            best_hi = sorted[i + w - 1];
        }
    }
    (best_lo, best_hi)
}

/// Split-Rhat across all chains (Gelman-Rubin, full Hamiltonian form):
/// each chain is split into two halves → 2*M split chains of length m.
fn split_rhat(chains: &[Vec<Vec<f64>>]) -> Vec<f64> {
    let m = chains.len();
    if m == 0 {
        return vec![];
    }
    let dim = chains[0][0].len();
    let n_half = chains[0].len() / 2;
    if n_half == 0 {
        return vec![f64::NAN; dim];
    }
    let mut out = vec![f64::NAN; dim];
    for j in 0..dim {
        let mut half_chains: Vec<Vec<f64>> = Vec::new();
        for ch in chains {
            let half0: Vec<f64> = ch.iter().take(n_half).map(|d| d[j]).collect();
            let half1: Vec<f64> = ch.iter().skip(n_half).take(n_half).map(|d| d[j]).collect();
            half_chains.push(half0);
            half_chains.push(half1);
        }
        let total_split = half_chains.len();
        let chain_means: Vec<f64> = half_chains
            .iter()
            .map(|c| c.iter().sum::<f64>() / c.len() as f64)
            .collect();
        let grand_mean = chain_means.iter().sum::<f64>() / total_split as f64;
        // Within-chain variance, averaged across split chains
        let mut w = 0.0;
        for c in &half_chains {
            let c_mean = c.iter().sum::<f64>() / c.len() as f64;
            let var = c.iter().map(|x| (x - c_mean).powi(2)).sum::<f64>() / (c.len() - 1) as f64;
            w += var;
        }
        w /= total_split as f64;
        // Between-chain variance of means
        let mut b = 0.0;
        for mean in &chain_means {
            b += (mean - grand_mean).powi(2);
        }
        b = n_half as f64 * b / (total_split - 1) as f64;
        // var_plus = ((m-1)/m)*W + B/m  (m = n_half)
        let var_plus = ((n_half - 1) as f64 / n_half as f64) * w + b / n_half as f64;
        out[j] = if w > 0.0 && var_plus > 0.0 {
            (var_plus / w).sqrt()
        } else {
            1.0
        };
    }
    out
}

/// Lag-autocorrelation ESS (initial positive sequence).
fn ess_lag_autocorr(series: &[f64]) -> f64 {
    let n = series.len();
    if n < 4 {
        return n as f64;
    }
    let mean = series.iter().sum::<f64>() / n as f64;
    let var = series.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64;
    if var <= 0.0 {
        return n as f64;
    }
    let max_t = (n / 4).max(1);
    let mut sum_rho = 0.0;
    for t in 1..=max_t {
        let mut num = 0.0;
        for i in 0..(n - t) {
            num += (series[i] - mean) * (series[i + t] - mean);
        }
        let rho = num / ((n - t) as f64 * var);
        if rho <= 0.0 {
            break;
        }
        sum_rho += rho;
    }
    (n as f64 / (1.0 + 2.0 * sum_rho)).max(1.0)
}

fn pooled_series(chains: &[Vec<Vec<f64>>], dim_j: usize) -> Vec<f64> {
    let mut out = Vec::new();
    for ch in chains {
        for d in ch {
            out.push(d[dim_j]);
        }
    }
    out
}

fn fit(
    model: &impl PosteriorModel,
    param_names: Vec<String>,
    config: &HmcConfig,
) -> Result<FitResult, BayesError> {
    config.validate()?;

    let started = Instant::now();
    let mut chains: Vec<Vec<Vec<f64>>> = Vec::new();
    let mut fallbacks = Vec::new();
    let mut divs = Vec::new();
    for c in 0..config.chains {
        let (draws, fallback, divergences) = run_chain(model, config, c);
        fallbacks.push(fallback);
        divs.push(divergences);
        chains.push(draws);
    }

    let dim = model.dim();
    let mut result = FitResult {
        param_names,
        mean: vec![0.0; dim],
        sd: vec![0.0; dim],
        hdi95: vec![(0.0, 0.0); dim],
        ci95: vec![(0.0, 0.0); dim],
        rhat: vec![f64::NAN; dim],
        ess: vec![f64::NAN; dim],
        lppd: 0.0,
        p_waic: 0.0,
        waic: 0.0,
        used_fallback: fallbacks,
        divergences: divs,
        draws_per_chain: config.draws,
        elapsed_secs: 0.0,
    };

    // Per-parameter summaries over pooled draws
    let mut pooled_by_param: Vec<Vec<f64>> = Vec::new();
    for j in 0..dim {
        let series = pooled_series(&chains, j);
        let n = series.len() as f64;
        let mean = series.iter().sum::<f64>() / n;
        let var = series.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
        result.mean[j] = mean;
        result.sd[j] = var.sqrt();
        let mut sorted = series.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        result.hdi95[j] = hdi(&sorted, 0.95);
        result.ci95[j] = (sorted_quantile(&sorted, 0.025), sorted_quantile(&sorted, 0.975));
        pooled_by_param.push(series);
    }

    result.rhat = split_rhat(&chains);
    for j in 0..dim {
        result.ess[j] = ess_lag_autocorr(&pooled_by_param[j]);
    }

    // WAIC: pointwise lppd and p_waic over pooled draws
    let n_obs = model.n_obs();
    let all_draws: Vec<Vec<f64>> = chains.iter().flatten().cloned().collect();
    let n_draws = all_draws.len();
    let mut lppd = 0.0;
    let mut p_waic = 0.0;
    // Precompute per-draw per-obs log-likelihoods once.
    let mut obs_loglik: Vec<Vec<f64>> = Vec::with_capacity(n_draws);
    for d in &all_draws {
        obs_loglik.push(model.log_lik_per_obs(d));
    }
    for i in 0..n_obs {
        let mut max_l = f64::NEG_INFINITY;
        for row in &obs_loglik {
            max_l = max_l.max(row[i]);
        }
        let mut sum_exp = 0.0;
        let mut sum_l = 0.0;
        let mut sum_l2 = 0.0;
        for row in &obs_loglik {
            let v = row[i];
            sum_exp += (v - max_l).exp();
            sum_l += v;
            sum_l2 += v * v;
        }
        let mean_exp = sum_exp / n_draws as f64;
        lppd += max_l + mean_exp.ln();
        let mean_l = sum_l / n_draws as f64;
        let mean_l2 = sum_l2 / n_draws as f64;
        p_waic += mean_l2 - mean_l * mean_l;
    }
    result.lppd = lppd;
    result.p_waic = p_waic;
    result.waic = -2.0 * (result.lppd - result.p_waic);

    result.elapsed_secs = started.elapsed().as_secs_f64();
    Ok(result)
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Run multi-chain HMC for Bayesian linear regression (Normal priors on beta,
/// Normal prior on log-sigma).
pub fn fit_ols(
    data: &RegressionData,
    config: &HmcConfig,
) -> Result<FitResult, BayesError> {
    let model = OlsModel {
        data: data.clone(),
    };
    let mut names: Vec<String> = (0..data.k()).map(|j| format!("beta_{j}")).collect();
    names.push("log_sigma".to_string());
    fit(&model, names, config)
}

/// Run multi-chain HMC for Bayesian logistic regression (Normal priors on beta).
pub fn fit_logistic(
    data: &RegressionData,
    config: &HmcConfig,
) -> Result<FitResult, BayesError> {
    for y in &data.y {
        if *y != 0.0 && *y != 1.0 {
            return Err(BayesError::InvalidParameters("logistic y must be 0/1"));
        }
    }
    let model = LogisticModel {
        data: data.clone(),
    };
    let names: Vec<String> = (0..data.k()).map(|j| format!("beta_{j}")).collect();
    fit(&model, names, config)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_ols() -> (RegressionData, Vec<f64>, f64) {
        let mut rng = Rng::new(0xC0FFEE_0001);
        let n = 100;
        let beta_true = vec![1.5, -0.8, 0.5];
        let sigma_true = 0.4;
        let mut x = Vec::new();
        let mut y = Vec::new();
        for _ in 0..n {
            let x1 = rng.next_f64() * 2.0 - 1.0;
            let x2 = rng.next_f64() * 2.0 - 1.0;
            let mu = beta_true[0] + beta_true[1] * x1 + beta_true[2] * x2;
            let yi = mu + sigma_true * rng.next_normal();
            x.push(vec![1.0, x1, x2]);
            y.push(yi);
        }
        (RegressionData::new(x, y).unwrap(), beta_true, sigma_true)
    }

    fn synthetic_logistic() -> (RegressionData, Vec<f64>) {
        let mut rng = Rng::new(0xC0FFEE_0002);
        let n = 500;
        let beta_true = vec![0.8, -1.2, 1.0];
        let mut x = Vec::new();
        let mut y = Vec::new();
        for _ in 0..n {
            let x1 = rng.next_f64() * 2.0 - 1.0;
            let x2 = rng.next_f64() * 2.0 - 1.0;
            let s = beta_true[0] + beta_true[1] * x1 + beta_true[2] * x2;
            let p = 1.0 / (1.0 + (-s).exp());
            let yi = if rng.next_f64() < p { 1.0 } else { 0.0 };
            x.push(vec![1.0, x1, x2]);
            y.push(yi);
        }
        (RegressionData::new(x, y).unwrap(), beta_true)
    }

    #[test]
    fn ols_converges_and_recovers_posterior() {
        let (data, beta_true, sigma_true) = synthetic_ols();
        let config = HmcConfig {
            chains: 4,
            warmup: 400,
            draws: 500,
            seed: 0x1234_5678,
            ..Default::default()
        };
        let res = fit_ols(&data, &config).unwrap();
        for (i, r) in res.rhat.iter().enumerate() {
            assert!(*r < 1.05, "param {i} split-Rhat {r} >= 1.05");
        }
        for (i, e) in res.ess.iter().enumerate() {
            assert!(*e > 100.0, "param {i} ESS {e} <= 100");
        }
        for j in 0..3 {
            let err = (res.mean[j] - beta_true[j]).abs();
            assert!(
                err < 0.2,
                "beta_{j} mean {} vs true {}",
                res.mean[j],
                beta_true[j]
            );
        }
        let sigma_post = res.mean[3].exp();
        assert!(
            (sigma_post - sigma_true).abs() < 0.15,
            "sigma {sigma_post} vs true {sigma_true}"
        );
        println!(
            "OLS: rhat={:?}, ess={:?}, sigma_post={:.3}, waic={:.1}, fallback={:?}",
            res.rhat, res.ess, sigma_post, res.waic, res.used_fallback
        );
    }

    #[test]
    fn logistic_converges_and_recovers_posterior() {
        let (data, beta_true) = synthetic_logistic();
        let config = HmcConfig {
            chains: 4,
            warmup: 400,
            draws: 500,
            seed: 0xCAFE_F00D,
            ..Default::default()
        };
        let res = fit_logistic(&data, &config).unwrap();
        for (i, r) in res.rhat.iter().enumerate() {
            assert!(*r < 1.05, "param {i} split-Rhat {r} >= 1.05");
        }
        for (i, e) in res.ess.iter().enumerate() {
            assert!(*e > 100.0, "param {i} ESS {e} <= 100");
        }
        for j in 0..3 {
            let err = (res.mean[j] - beta_true[j]).abs();
            assert!(
                err < 0.35,
                "beta_{j} mean {} vs true {}",
                res.mean[j],
                beta_true[j]
            );
        }
        println!(
            "Logistic: rhat={:?}, ess={:?}, means={:?}, waic={:.1}, fallback={:?}",
            res.rhat, res.ess, res.mean, res.waic, res.used_fallback
        );
    }

    #[test]
    fn diagnostics_are_sane() {
        let (data, _, _) = synthetic_ols();
        let config = HmcConfig {
            chains: 3,
            warmup: 200,
            draws: 200,
            seed: 0xB16B00B,
            ..Default::default()
        };
        let res = fit_ols(&data, &config).unwrap();
        assert_eq!(res.param_names.len(), 4);
        assert_eq!(res.rhat.len(), 4);
        assert_eq!(res.hdi95.len(), 4);
        assert_eq!(res.ci95.len(), 4);
        assert_eq!(res.used_fallback.len(), 3);
        for w in &res.hdi95 {
            assert!(w.0 <= w.1);
        }
        for (lo, hi) in &res.ci95 {
            assert!(lo <= hi);
        }
        assert!(res.lppd.is_finite());
        assert!(res.waic.is_finite());
        assert!(res.lppd > -1e6 && res.lppd < 1e6);
    }
}


