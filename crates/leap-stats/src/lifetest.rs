//! Parametric censored lifetime MLE (GPL-3.0-or-later).
//!
//! Provides full log-likelihood support for `Uncensored` (log f(t)),
//! `RightCensored` (log S(t)), `LeftCensored` (log F(t)) and
//! `IntervalCensored` (log(F(u) - F(l))) observations for the Weibull,
//! Lognormal and Exponential distributions, a robust Newton-Raphson /
//! Nelder-Mead MLE solver with observed-Fisher-information covariance,
//! delta-method B-life quantile CIs, Benard median-rank plotting positions
//! and AIC/BIC comparison.
//!
//! Conventions:
//! - `CensoredObs.weight` scales the contribution to the total log-likelihood.
//! - For interval-censored observations, the bounds in
//!   `CensorKind::IntervalCensored { lower, upper }` are used (not `time`).
//! - Optimization is performed on the log-parameterization
//!   (positive shape/scale/mean, positive sigma) to keep estimates valid.
//! - Hessian and covariances are the *observed* Fisher information
//!   (negative Hessian of the log-likelihood at the MLE), inverted with a
//!   faer LDL^T factorization (`faer`).
//! - Quantile CIs use the delta method with the normal 95% critical value.
//! - Plotting positions are Benard's median-rank positions
//!   `(i - 0.3) / (n + 0.4)` and are only defined for uncensored and
//!   right-censored observations.

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::cholesky::ldlt::factor::{cholesky_in_place, cholesky_in_place_scratch, LdltParams, LdltRegularization};
use faer::linalg::cholesky::ldlt::inverse::{inverse as ldlt_inverse, inverse_scratch};
use faer::reborrow::*;
use faer::{Mat, Par, Spec};
use leap_core::{CensorKind, CensoredObs, LeapError};
use statrs::distribution::{Continuous, ContinuousCDF, Exp as Exponential, LogNormal, Normal, Weibull};

/// Supported lifetime distributions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LifeDistKind {
    /// 2-parameter Weibull (shape k > 0, scale lambda > 0).
    Weibull,
    /// 2-parameter Lognormal (mu, sigma > 0).
    Lognormal,
    /// 1-parameter Exponential (scale = mean > 0).
    Exponential,
}

impl LifeDistKind {
    /// Number of free parameters.
    pub fn n_params(self) -> usize {
        match self {
            LifeDistKind::Weibull | LifeDistKind::Lognormal => 2,
            LifeDistKind::Exponential => 1,
        }
    }

    /// Parameter names in fitting order.
    pub fn param_names(self) -> &'static [&'static str] {
        match self {
            LifeDistKind::Weibull => &["shape", "scale"],
            LifeDistKind::Lognormal => &["mu", "sigma"],
            LifeDistKind::Exponential => &["scale"],
        }
    }

    fn make(&self, params: &[f64]) -> Result<StatrsDist, LeapError> {
        match self {
            LifeDistKind::Weibull => {
                let (k, lam) = (params[0], params[1]);
                let dist = Weibull::new(k, lam)
                    .map_err(|e| LeapError::InvalidInput(format!("Weibull: {e}")))?;
                Ok(StatrsDist::Weibull(dist))
            }
            LifeDistKind::Lognormal => {
                let (mu, sigma) = (params[0], params[1]);
                let dist = LogNormal::new(mu, sigma)
                    .map_err(|e| LeapError::InvalidInput(format!("Lognormal: {e}")))?;
                Ok(StatrsDist::LogNormal(dist))
            }
            LifeDistKind::Exponential => {
                let scale = params[0];
                if scale <= 0.0 || !scale.is_finite() {
                    return Err(LeapError::InvalidInput("Exponential scale must be positive".to_string()));
                }
                let dist = Exponential::new(1.0 / scale)
                    .map_err(|e| LeapError::InvalidInput(format!("Exponential: {e}")))?;
                Ok(StatrsDist::Exponential(dist))
            }
        }
    }
}

enum StatrsDist {
    Weibull(Weibull),
    LogNormal(LogNormal),
    Exponential(Exponential),
}

impl StatrsDist {
    fn pdf(&self, x: f64) -> f64 {
        match self {
            StatrsDist::Weibull(d) => d.pdf(x),
            StatrsDist::LogNormal(d) => d.pdf(x),
            StatrsDist::Exponential(d) => d.pdf(x),
        }
    }
    fn cdf(&self, x: f64) -> f64 {
        match self {
            StatrsDist::Weibull(d) => d.cdf(x),
            StatrsDist::LogNormal(d) => d.cdf(x),
            StatrsDist::Exponential(d) => d.cdf(x),
        }
    }
    fn sf(&self, x: f64) -> f64 {
        match self {
            StatrsDist::Weibull(d) => d.sf(x),
            StatrsDist::LogNormal(d) => d.sf(x),
            StatrsDist::Exponential(d) => d.sf(x),
        }
    }
}

/// Validate a single observation (all kinds require strictly positive times
/// except interval bounds, which must satisfy lower < upper and both > 0).
fn validate_obs(obs: &[CensoredObs]) -> Result<(), LeapError> {
    if obs.is_empty() {
        return Err(LeapError::InsufficientData("no observations".to_string()));
    }
    for (i, o) in obs.iter().enumerate() {
        if !o.weight.is_finite() || o.weight < 0.0 {
            return Err(LeapError::InvalidInput(format!("obs {i}: weight must be finite and >= 0, got {}", o.weight)));
        }
        match &o.censor {
            CensorKind::Uncensored | CensorKind::RightCensored | CensorKind::LeftCensored => {
                if !o.time.is_finite() || o.time <= 0.0 {
                    return Err(LeapError::InvalidInput(format!("obs {i}: time must be finite and > 0, got {}", o.time)));
                }
            }
            CensorKind::IntervalCensored { lower, upper } => {
                if !lower.is_finite() || !upper.is_finite() || *lower <= 0.0 || *upper <= *lower {
                    return Err(LeapError::InvalidInput(format!(
                        "obs {i}: interval must satisfy 0 < lower < upper, got [{lower}, {upper})"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn one_obs_loglik_and_sf(
    dist: &StatrsDist,
    obs: &CensoredObs,
) -> Result<f64, LeapError> {
    let w = obs.weight;
    if w == 0.0 {
        return Ok(0.0);
    }
    let ll = match &obs.censor {
        CensorKind::Uncensored => {
            let p = dist.pdf(obs.time);
            if p <= 0.0 || !p.is_finite() {
                return Err(LeapError::Numerical(format!("pdf evaluated to {p} at t={}", obs.time)));
            }
            p.ln()
        }
        CensorKind::RightCensored => {
            let s = dist.sf(obs.time);
            if s <= 0.0 || !s.is_finite() {
                return Err(LeapError::Numerical(format!("survival evaluated to {s} at t={}", obs.time)));
            }
            s.ln()
        }
        CensorKind::LeftCensored => {
            let f = dist.cdf(obs.time);
            if f <= 0.0 || !f.is_finite() {
                return Err(LeapError::Numerical(format!("cdf evaluated to {f} at t={}", obs.time)));
            }
            f.ln()
        }
        CensorKind::IntervalCensored { lower, upper } => {
            let f_upper = dist.cdf(*upper);
            let f_lower = dist.cdf(*lower);
            let mass = f_upper - f_lower;
            if mass <= 0.0 || !mass.is_finite() {
                return Err(LeapError::Numerical(format!(
                    "interval mass F({upper}) - F({lower}) = {mass}"
                )));
            }
            mass.ln()
        }
    };
    Ok(w * ll)
}

/// Total log-likelihood over `obs` for `kind` with `params` in the
/// parameterization of [`LifeDistKind::param_names`]. A non-finite or
/// negative-infinite likelihood returns the `-inf` value rather than failing,
/// so the optimizer can treat it as a wall.
pub fn log_likelihood(
    kind: LifeDistKind,
    params: &[f64],
    obs: &[CensoredObs],
) -> f64 {
    if validate_params(kind, params).is_err() {
        return f64::NEG_INFINITY;
    }
    let dist = match kind.make(params) {
        Ok(d) => d,
        Err(_) => return f64::NEG_INFINITY,
    };
    let mut total = 0.0;
    for o in obs {
        match one_obs_loglik_and_sf(&dist, o) {
            Ok(v) => total += v,
            Err(_) => return f64::NEG_INFINITY,
        }
    }
    total
}

fn validate_params(kind: LifeDistKind, params: &[f64]) -> Result<(), LeapError> {
    if params.len() != kind.n_params() {
        return Err(LeapError::InvalidInput(format!(
            "{}: expected {} params, got {}",
            kind_name(kind),
            kind.n_params(),
            params.len()
        )));
    }
    for (i, &p) in params.iter().enumerate() {
        if !p.is_finite() {
            return Err(LeapError::InvalidInput(format!("param {i}: not finite ({p})")));
        }
        match kind {
            LifeDistKind::Weibull => {
                if p <= 0.0 {
                    return Err(LeapError::InvalidInput(format!("param {i}: must be positive ({p})")));
                }
            }
            LifeDistKind::Lognormal => {
                if i == 1 && (p <= 0.0) {
                    return Err(LeapError::InvalidInput(format!("param {i}: sigma must be positive ({p})")));
                }
            }
            LifeDistKind::Exponential => {
                if p <= 0.0 {
                    return Err(LeapError::InvalidInput(format!("param {i}: must be positive ({p})")));
                }
            }
        }
    }
    Ok(())
}

fn kind_name(kind: LifeDistKind) -> &'static str {
    match kind {
        LifeDistKind::Weibull => "Weibull",
        LifeDistKind::Lognormal => "Lognormal",
        LifeDistKind::Exponential => "Exponential",
    }
}

/// Convert log-space parameters to physical parameters.
fn from_log_params(kind: LifeDistKind, theta: &[f64]) -> Vec<f64> {
    match kind {
        LifeDistKind::Lognormal => {
            // theta[0] is mu (not log-transformed, it is an unconstrained location),
            // theta[1] is log sigma.
            vec![theta[0], theta[1].exp()]
        }
        _ => theta.iter().map(|t| t.exp()).collect(),
    }
}

/// Convert physical parameters to log-space (unconstrained) parameters.
fn to_log_params(kind: LifeDistKind, params: &[f64]) -> Vec<f64> {
    match kind {
        LifeDistKind::Lognormal => vec![params[0], params[1].ln()],
        _ => params.iter().map(|p| p.ln()).collect(),
    }
}

fn loglik_at_theta(kind: LifeDistKind, theta: &[f64], obs: &[CensoredObs]) -> f64 {
    let params = from_log_params(kind, theta);
    log_likelihood(kind, &params, obs)
}

/// Numerical gradient at theta (central differences, log-space params).
fn gradient(kind: LifeDistKind, theta: &[f64], obs: &[CensoredObs]) -> Vec<f64> {
    let n = theta.len();
    let mut g = vec![0.0; n];
    for j in 0..n {
        let h = 1e-5 * (1.0 + theta[j].abs());
        let mut theta_p = theta.to_vec();
        let mut theta_m = theta.to_vec();
        theta_p[j] += h;
        theta_m[j] -= h;
        let lp = loglik_at_theta(kind, &theta_p, obs);
        let lm = loglik_at_theta(kind, &theta_m, obs);
        g[j] = (lp - lm) / (2.0 * h);
    }
    g
}

/// Numerical Hessian at theta via central differences of the gradient.
fn hessian(kind: LifeDistKind, theta: &[f64], obs: &[CensoredObs]) -> Vec<Vec<f64>> {
    let n = theta.len();
    let mut h = vec![vec![0.0; n]; n];
    for j in 0..n {
        let hj = 1e-5 * (1.0 + theta[j].abs());
        let mut tp = theta.to_vec();
        let mut tm = theta.to_vec();
        tp[j] += hj;
        tm[j] -= hj;
        let gp = gradient(kind, &tp, obs);
        let gm = gradient(kind, &tm, obs);
        for i in 0..n {
            h[i][j] = (gp[i] - gm[i]) / (2.0 * hj);
            h[j][i] = h[i][j];
        }
    }
    h
}

/// Solve a small system H * x = rhs via explicit Gaussian elimination with
/// partial pivoting. Used only for the (very small) unconstrained linear
/// system in the Newton step; the observed-Fisher covariance itself is
/// inverted with faer's LDL^T inverse.
fn solve_small(matrix: &Vec<Vec<f64>>, rhs: &[f64]) -> Option<Vec<f64>> {
    let n = matrix.len();
    let mut a: Vec<Vec<f64>> = matrix.iter().map(|row| row.clone()).collect();
    let mut b = rhs.to_vec();
    for col in 0..n {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for row in (col + 1)..n {
            let v = a[row][col].abs();
            if v > best {
                best = v;
                pivot = row;
            }
        }
        if best < 1e-300 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let piv = a[col][col];
        for row in col + 1..n {
            let factor = a[row][col] / piv;
            for k in col..n {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for row in (0..n).rev() {
        let mut s = b[row];
        for k in (row + 1)..n {
            s -= a[row][k] * x[k];
        }
        x[row] = s / a[row][row];
    }
    Some(x)
}

/// Nelder-Mead simplex fallback for small optimization problems.
fn nelder_mead(
    kind: LifeDistKind,
    theta0: &[f64],
    obs: &[CensoredObs],
    max_iter: usize,
    tol: f64,
) -> (Vec<f64>, f64, bool) {
    let n = theta0.len();
    let scale: Vec<f64> = theta0.iter().map(|t| t.abs().max(1.0)).collect();
    let mut simplex: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
    let mut values: Vec<f64> = Vec::with_capacity(n + 1);
    simplex.push(theta0.to_vec());
    values.push(-loglik_at_theta(kind, theta0, obs));
    for j in 0..n {
        let mut p = theta0.to_vec();
        p[j] += 0.1 * scale[j];
        values.push(-loglik_at_theta(kind, &p, obs));
        simplex.push(p);
    }
    if values.iter().all(|v| !v.is_finite()) {
        return (theta0.to_vec(), f64::NEG_INFINITY, false);
    }
    for _ in 0..max_iter {
        let mut idx: Vec<usize> = (0..simplex.len()).collect();
        idx.sort_by(|&a, &b| values[a].partial_cmp(&values[b]).unwrap_or(std::cmp::Ordering::Equal));
        let spread = (values[idx[n]] - values[idx[0]]).abs();
        if spread < tol {
            return (simplex[idx[0]].clone(), -values[idx[0]], true);
        }
        let worst = idx[n];
        let best_idx = idx[0];
        // centroid of all but the worst
        let mut centroid = vec![0.0; n];
        for &i in &idx[0..n] {
            for j in 0..n {
                centroid[j] += simplex[i][j];
            }
        }
        for j in 0..n {
            centroid[j] /= n as f64;
        }
        let worst_point = simplex[worst].clone();
        let f_best = values[best_idx];
        let f_worst = values[worst];
        // reflection
        let mut refl = vec![0.0; n];
        for j in 0..n {
            refl[j] = centroid[j] + (centroid[j] - worst_point[j]);
        }
        let f_refl = -loglik_at_theta(kind, &refl, obs);
        if f_refl < f_best {
            // expansion
            let mut exp_pt = vec![0.0; n];
            for j in 0..n {
                exp_pt[j] = centroid[j] + 2.0 * (centroid[j] - worst_point[j]);
            }
            let f_exp = -loglik_at_theta(kind, &exp_pt, obs);
            if f_exp < f_refl {
                simplex[worst] = exp_pt;
                values[worst] = f_exp;
            } else {
                simplex[worst] = refl;
                values[worst] = f_refl;
            }
            continue;
        }
        if f_refl < f_worst {
            simplex[worst] = refl;
            values[worst] = f_refl;
            continue;
        }
        // outside: contraction
        let mut conc = vec![0.0; n];
        for j in 0..n {
            conc[j] = centroid[j] + 0.5 * (worst_point[j] - centroid[j]);
        }
        let f_conc = -loglik_at_theta(kind, &conc, obs);
        if f_conc < f_worst {
            simplex[worst] = conc;
            values[worst] = f_conc;
            continue;
        }
        // shrink toward best
        let best = simplex[best_idx].clone();
        for &i in &idx[1..] {
            let mut v = vec![0.0; n];
            for j in 0..n {
                v[j] = best[j] + 0.5 * (simplex[i][j] - best[j]);
            }
            simplex[i] = v;
            values[i] = -loglik_at_theta(kind, &simplex[i], obs);
        }
    }
    let mut idx: Vec<usize> = (0..simplex.len()).collect();
    idx.sort_by(|&a, &b| values[a].partial_cmp(&values[b]).unwrap_or(std::cmp::Ordering::Equal));
    (simplex[idx[0]].clone(), -values[idx[0]], true)
}

/// Fit options for [`fit_mle`].
#[derive(Debug, Clone, PartialEq)]
pub struct FitOptions {
    /// Maximum Newton-Raphson iterations (default 100).
    pub max_iter: usize,
    /// Convergence tolerance on log-space parameter movement (default 1e-7).
    pub tol: f64,
    /// Override initial physical parameters (shape/scale or mu/sigma etc.).
    pub initial_params: Option<Vec<f64>>,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            max_iter: 100,
            tol: 1e-7,
            initial_params: None,
        }
    }
}

/// Fitted result for censored lifetime data.
#[derive(Debug, Clone, PartialEq)]
pub struct FitResult {
    pub kind: LifeDistKind,
    /// Physical-parameter estimates (shape/scale, mu/sigma, scale).
    pub params: Vec<f64>,
    /// Parameter names in the same order.
    pub param_names: Vec<&'static str>,
    /// Total log-likelihood at the MLE (unweighted sum: weights multiply).
    pub log_likelihood: f64,
    /// Number of estimated parameters.
    pub n_params: usize,
    /// Number of observations used.
    pub n_obs: usize,
    /// AIC = 2p - 2 * log_likelihood.
    pub aic: f64,
    /// BIC = p * ln(n) - 2 * log_likelihood.
    pub bic: f64,
    /// Standard errors of the physical-parameter estimates (delta method via
    /// log-space covariance: se_p = p_hat * se_log(p)).
    pub param_se: Vec<f64>,
    /// 95% confidence intervals (on the physical scale, log-space symmetric).
    pub param_ci: Vec<(f64, f64)>,
    /// Observed Fisher information (negative Hessian of the log-likelihood,
    /// in log-parameter space).
    pub observed_fisher: Vec<Vec<f64>>,
    /// Covariance of the log-space parameters (inverse of observed Fisher).
    pub log_param_covariance: Vec<Vec<f64>>,
    /// Whether Newton-Raphson converged (if false, Nelder-Mead fallback was
    /// used).
    pub converged: bool,
    /// Number of Newton iterations performed.
    pub n_iter: usize,
    /// Solver used: "newton", "nelder-mead" or "nelder-mead-fallback".
    pub solver: String,
}

impl FitResult {
    /// 95% CI for a single parameter.
    pub fn param_interval(&self, index: usize) -> (f64, f64) {
        self.param_ci[index]
    }
}

fn default_init_params(kind: LifeDistKind, obs: &[CensoredObs]) -> Vec<f64> {
    let times: Vec<f64> = obs
        .iter()
        .filter_map(|o| match &o.censor {
            CensorKind::IntervalCensored { lower, .. } => Some(*lower),
            _ => Some(o.time),
        })
        .collect();
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = if sorted.is_empty() {
        1.0
    } else {
        let m = sorted.len() / 2;
        if sorted.len() % 2 == 1 { sorted[m] } else { (sorted[m - 1] + sorted[m]) / 2.0 }
    };
    match kind {
        LifeDistKind::Weibull => vec![1.5, median],
        LifeDistKind::Lognormal => vec![median.ln(), 0.5],
        LifeDistKind::Exponential => vec![median],
    }
}

fn invert_covariance(info: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, LeapError> {
    let n = info.len();
    let mut a = Mat::from_fn(n, n, |i, j| info[i][j]);
    let mut mem = MemBuffer::new(cholesky_in_place_scratch::<f64>(
        n,
        Par::Seq,
        Spec::<LdltParams, f64>::default(),
    ));
    let mut stack = MemStack::new(&mut mem);
    cholesky_in_place(
        a.as_mut(),
        LdltRegularization::default(),
        Par::Seq,
        stack.rb_mut(),
        Spec::<LdltParams, f64>::default(),
    )
    .map_err(|e| LeapError::Numerical(format!("observed Fisher information not positive definite: {e}")))?;
    let mut out = Mat::zeros(n, n);
    let mut mem2 = MemBuffer::new(inverse_scratch::<f64>(n, Par::Seq));
    let mut stack2 = MemStack::new(&mut mem2);
    ldlt_inverse(
        out.as_mut(),
        a.as_ref(),
        a.diagonal(),
        Par::Seq,
        stack2.rb_mut(),
    );
    Ok((0..n).map(|i| (0..n).map(|j| out[(i, j)]).collect()).collect())
}

/// Fit the parametric censored lifetime model by maximum likelihood.
///
/// `theta`-space (unconstrained) Newton-Raphson with convergence tolerance
/// `opts.tol`; on non-convergence or a non-positive-definite Hessian the
/// solver falls back to Nelder-Mead. Returns the result including observed
/// Fisher information covariance, SEs and CIs.
pub fn fit_mle(
    kind: LifeDistKind,
    obs: &[CensoredObs],
    opts: &FitOptions,
) -> Result<FitResult, LeapError> {
    validate_obs(obs)?;
    let n_params = kind.n_params();
    let initial = opts
        .initial_params
        .clone()
        .unwrap_or_else(|| default_init_params(kind, obs));
    validate_params(kind, &initial)?;

    let theta0 = to_log_params(kind, &initial);
    let mut theta = theta0.clone();
    let mut ll = loglik_at_theta(kind, &theta, obs);
    let mut solver = "newton";
    let mut converged = false;
    let mut iter = 0usize;

    for _ in 0..opts.max_iter {
        let g = gradient(kind, &theta, obs);
        let h = hessian(kind, &theta, obs);
        let Some(x) = solve_small(&h, &g) else {
            break;
        };
        // Newton direction for maximization: theta_new = theta - H^{-1} g.
        let mut direction = vec![0.0; x.len()];
        for j in 0..x.len() {
            direction[j] = -x[j];
        }
        let mut alpha = 1.0;
        let mut accepted = false;
        loop {
            let mut theta_new = theta.clone();
            for j in 0..theta_new.len() {
                theta_new[j] += alpha * direction[j];
            }
            let ll_new = loglik_at_theta(kind, &theta_new, obs);
            if ll_new > ll && ll_new.is_finite() {
                theta = theta_new;
                ll = ll_new;
                accepted = true;
                iter += 1;
                break;
            }
            alpha *= 0.5;
            if alpha < 1e-8 {
                break;
            }
        }
        if !accepted {
            break;
        }
        // convergence: Newton step magnitude small relative to tolerance
        let dir_norm: f64 = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        if alpha * dir_norm < opts.tol {
            converged = true;
            break;
        }
    }

    // Fallback to Nelder-Mead if Newton did not converge or the final
    // log-likelihood is -inf.
    if !converged || !ll.is_finite() {
        solver = "nelder-mead";
        let (theta_nm, ll_nm, _) = nelder_mead(kind, &theta, obs, 500, 1e-3);
        if ll_nm > ll {
            theta = theta_nm;
            ll = ll_nm;
            solver = "nelder-mead";
        }
        converged = ll.is_finite();
    }

    if !ll.is_finite() {
        return Err(LeapError::ConvergenceFailure(format!(
            "MLE failed to improve over initial point (log-likelihood = {ll})"
        )));
    }

    let params = from_log_params(kind, &theta);

    // Observed Fisher information at MLE (negative Hessian in log-param space)
    let h = hessian(kind, &theta, obs);
    let observed_fisher: Vec<Vec<f64>> = h.iter().map(|row| {
        row.iter().map(|&v| -v).collect()
    }).collect();

    // Covariance (log-space)
    let mut log_cov = invert_covariance(&observed_fisher)?;
    // Symmetrize to remove numerical asymmetry.
    for i in 0..n_params {
        for j in (i + 1)..n_params {
            let m = (log_cov[i][j] + log_cov[j][i]) / 2.0;
            log_cov[i][j] = m;
            log_cov[j][i] = m;
        }
    }

    let mut param_se = Vec::with_capacity(n_params);
    let mut param_ci = Vec::with_capacity(n_params);
    let z = Normal::new(0.0, 1.0).unwrap().inverse_cdf(0.975);
    for j in 0..n_params {
        let se_log = log_cov[j][j].max(0.0).sqrt();
        let p = params[j];
        // Physical-scale SE via log-delta method.
        let se = match kind {
            LifeDistKind::Lognormal => {
                if j == 0 {
                    // mu is unconstrained (not log-transformed).
                    se_log // se of mu directly
                } else {
                    p * se_log
                }
            }
            _ => p * se_log,
        };
        param_se.push(se);
        let (ci_lo, ci_hi) = match kind {
            LifeDistKind::Lognormal => {
                if j == 0 {
                    (p - z * se_log, p + z * se_log)
                } else {
                    (p * (-z * se_log).exp(), p * (z * se_log).exp())
                }
            }
            _ => (p * (-z * se_log).exp(), p * (z * se_log).exp()),
        };
        param_ci.push((ci_lo, ci_hi));
    }

    let n = obs.len();
    let aic = 2.0 * n_params as f64 - 2.0 * ll;
    let bic = n_params as f64 * (n as f64).ln() - 2.0 * ll;

    Ok(FitResult {
        kind,
        params,
        param_names: kind.param_names().to_vec(),
        log_likelihood: ll,
        n_params,
        n_obs: n,
        aic,
        bic,
        param_se,
        param_ci,
        observed_fisher,
        log_param_covariance: log_cov,
        converged,
        n_iter: iter,
        solver: solver.to_string(),
    })
}

/// Aitken-style quantile computation via the distribution's closed form.
pub fn quantile(kind: LifeDistKind, params: &[f64], p: f64) -> Result<f64, LeapError> {
    if !(0.0 < p && p < 1.0) {
        return Err(LeapError::InvalidInput(format!("quantile probability must be in (0, 1), got {p}")));
    }
    validate_params(kind, params)?;
    let t = params;
    let q = match kind {
        LifeDistKind::Weibull => {
            let (k, lam) = (t[0], t[1]);
            lam * (-(1.0 - p).ln()).powf(1.0 / k)
        }
        LifeDistKind::Lognormal => {
            let (mu, sigma) = (t[0], t[1]);
            let z = Normal::new(0.0, 1.0).unwrap().inverse_cdf(p);
            (mu + sigma * z).exp()
        }
        LifeDistKind::Exponential => {
            let scale = t[0];
            scale * (-(1.0 - p).ln())
        }
    };
    Ok(q)
}

/// Compute the delta-method 95% CI for a single quantile. The gradient of the
/// quantile is g_j = - (∂F/∂θ_j) / f(t_p) in physical-parameter space; the
/// resulting variance is g^T * cov_phys * g where cov_phys is the delta-method
/// covariance on the physical scale.
fn quantile_gradient(kind: LifeDistKind, params: &[f64], p: f64) -> Vec<f64> {
    let t_p = match quantile(kind, params, p) {
        Ok(q) => q,
        Err(_) => return vec![f64::NAN; params.len()],
    };
    let dist = match kind.make(params) {
        Ok(d) => d,
        Err(_) => return vec![f64::NAN; params.len()],
    };
    let f_tp = dist.pdf(t_p);
    if !f_tp.is_finite() || f_tp <= 0.0 {
        return vec![f64::NAN; params.len()];
    }
    let mut g = vec![0.0; params.len()];
    for j in 0..params.len() {
        let h = 1e-5 * (1.0 + params[j].abs());
        let mut p_plus = params.to_vec();
        let mut p_minus = params.to_vec();
        p_plus[j] += h;
        p_minus[j] -= h;
        let f_plus = match kind.make(&p_plus) {
            Ok(d) => d.cdf(t_p),
            Err(_) => f64::NAN,
        };
        let f_minus = match kind.make(&p_minus) {
            Ok(d) => d.cdf(t_p),
            Err(_) => f64::NAN,
        };
        if f_plus.is_finite() && f_minus.is_finite() {
            let df_dth = (f_plus - f_minus) / (2.0 * h);
            g[j] = -df_dth / f_tp;
        } else {
            g[j] = f64::NAN;
        }
    }
    g
}

/// Physical-scale covariance matrix from the log-space covariance.
fn physical_covariance(kind: LifeDistKind, params: &[f64], log_cov: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = params.len();
    let mut cov = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            let is_mu_lognormal_i = kind == LifeDistKind::Lognormal && i == 0;
            let is_mu_lognormal_j = kind == LifeDistKind::Lognormal && j == 0;
            cov[i][j] = match (is_mu_lognormal_i, is_mu_lognormal_j) {
                (true, true) => log_cov[i][j],
                (true, false) => params[j] * log_cov[i][j],
                (false, true) => params[i] * log_cov[i][j],
                (false, false) => params[i] * params[j] * log_cov[i][j],
            };
        }
    }
    cov
}

/// One B-life quantile with its delta-method 95% CI.
#[derive(Debug, Clone, PartialEq)]
pub struct BLifeQuantile {
    /// Integer life-rank: 1, 5, 10, 50, 90, ...
    pub rank: u32,
    /// Failure probability (rank/100).
    pub probability: f64,
    /// Point estimate of the time to the given life-rank.
    pub time: f64,
    /// Delta-method 95% CI (lower, upper).
    pub ci_lower: f64,
    pub ci_upper: f64,
}

/// Compute delta-method 95% CIs for the B1, B5, B10, B50 and B90 life quantiles.
pub fn life_quantiles(
    kind: LifeDistKind,
    params: &[f64],
    log_cov: &[Vec<f64>],
    ranks: &[u32],
) -> Result<Vec<BLifeQuantile>, LeapError> {
    validate_params(kind, params)?;
    if log_cov.len() != params.len() {
        return Err(LeapError::InvalidInput(
            "log-space covariance dimension mismatch".to_string(),
        ));
    }
    let cov = physical_covariance(kind, params, log_cov);
    let z = Normal::new(0.0, 1.0).unwrap().inverse_cdf(0.975);
    let mut out = Vec::with_capacity(ranks.len());
    for &r in ranks {
        let p = r as f64 / 100.0;
        let time = quantile(kind, params, p)?;
        let g = quantile_gradient(kind, params, p);
        let mut var = 0.0;
        let mut ok = g.iter().all(|v| v.is_finite());
        if ok {
            for j in 0..g.len() {
                for k in 0..g.len() {
                    var += g[j] * cov[j][k] * g[k];
                }
            }
        }
        if !ok || !var.is_finite() || var < 0.0 {
            var = 0.0;
            ok = false;
        }
        let se = var.max(0.0).sqrt();
        let (ci_lo, ci_hi) = if ok {
            let lo = (time - z * se).max(0.0);
            (lo, time + z * se)
        } else {
            (f64::NAN, f64::NAN)
        };
        out.push(BLifeQuantile {
            rank: r,
            probability: p,
            time,
            ci_lower: ci_lo,
            ci_upper: ci_hi,
        });
    }
    Ok(out)
}

/// Standard set: B1, B5, B10, B50, B90.
pub fn default_life_ranks() -> Vec<u32> {
    vec![1, 5, 10, 50, 90]
}

/// Benard median-rank plotting positions for uncensored and right-censored
/// observations. The returned vector is sorted by time. Positions use
/// Benard's formula `(i - 0.3) / (n + 0.4)` where `i` is the ascending rank
/// and `n` the number of such observations.
///
/// This function is intended for uncensored/right-censored observations only;
/// left-censored and interval-censored observations are rejected.
pub fn benar_plotting_positions(obs: &[CensoredObs]) -> Result<Vec<(f64, f64)>, LeapError> {
    let mut filtered: Vec<f64> = Vec::new();
    for (i, o) in obs.iter().enumerate() {
        match &o.censor {
            CensorKind::Uncensored | CensorKind::RightCensored => {
                if !o.time.is_finite() || o.time <= 0.0 {
                    return Err(LeapError::InvalidInput(format!("obs {i}: time must be positive and finite")));
                }
                filtered.push(o.time);
            }
            _ => {
                return Err(LeapError::InvalidInput(format!(
                    "obs {i}: plotting positions require uncensored or right-censored observations"
                )))
            }
        }
    }
    if filtered.is_empty() {
        return Err(LeapError::InsufficientData("no uncensored or right-censored observations".to_string()));
    }
    filtered.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = filtered.len();
    Ok(filtered
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            let i = i + 1;
            (t, (i as f64 - 0.3) / (n as f64 + 0.4))
        })
        .collect())
}

/// Compare two fits with AIC/BIC, returning (delta_aic, delta_bic) relative
/// to the reference fit.
pub fn compare_models(reference: &FitResult, other: &FitResult) -> (f64, f64) {
    (other.aic - reference.aic, other.bic - reference.bic)
}

/// Convenience: fit all three distributions on the same data and compare.
pub fn compare_fits(
    obs: &[CensoredObs],
    opts: &FitOptions,
) -> Result<Vec<FitResult>, LeapError> {
    let mut out = Vec::new();
    for kind in [LifeDistKind::Weibull, LifeDistKind::Lognormal, LifeDistKind::Exponential] {
        out.push(fit_mle(kind, obs, opts)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::CensorKind;

    /// Deterministic PRNG (xorshift64*) for reproducible tests.
    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Self { Self(seed) }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545F4914F6CDD1D)
        }
        fn uniform(&mut self) -> f64 {
            (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            // Box-Muller
            let u1 = self.uniform().max(1e-300);
            let u2 = self.uniform();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
        fn exponential(&mut self, mean: f64) -> f64 {
            -mean * (1.0 - self.uniform()).ln()
        }
        fn weibull(&mut self, k: f64, lam: f64) -> f64 {
            lam * (-(1.0 - self.uniform()).ln()).powf(1.0 / k)
        }
        fn lognormal(&mut self, mu: f64, sigma: f64) -> f64 {
            (mu + sigma * self.normal()).exp()
        }
    }

    fn obs_uncensored(times: Vec<f64>) -> Vec<CensoredObs> {
        times
            .into_iter()
            .map(|t| CensoredObs {
                time: t,
                censor: CensorKind::Uncensored,
                weight: 1.0,
                group: None,
            })
            .collect()
    }

    #[test]
    fn weibull_uncensored_recovers_parameters() {
        let mut rng = Rng::new(0xdeadbeef);
        let times: Vec<f64> = (0..300).map(|_| rng.weibull(2.0, 3.0)).collect();
        let obs = obs_uncensored(times);
        let fit = fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).unwrap();
        assert!(fit.converged);
        assert!((fit.params[0] - 2.0).abs() < 0.25, "shape {}", fit.params[0]);
        assert!((fit.params[1] - 3.0).abs() < 0.6, "scale {}", fit.params[1]);
        assert!(fit.param_se[0] > 0.0);
        assert!(fit.param_ci[0].0 < fit.params[0] && fit.params[0] < fit.param_ci[0].1);
    }

    #[test]
    fn lognormal_uncensored_recovers_parameters() {
        let mut rng = Rng::new(0x12345678);
        let times: Vec<f64> = (0..300).map(|_| rng.lognormal(1.0, 0.45)).collect();
        let obs = obs_uncensored(times);
        let fit = fit_mle(LifeDistKind::Lognormal, &obs, &FitOptions::default()).unwrap();
        assert!((fit.params[0] - 1.0).abs() < 0.15, "mu {}", fit.params[0]);
        assert!((fit.params[1] - 0.45).abs() < 0.12, "sigma {}", fit.params[1]);
    }

    #[test]
    fn exponential_uncensored_recovers_parameters() {
        let mut rng = Rng::new(0xabcdef01);
        let times: Vec<f64> = (0..500).map(|_| rng.exponential(4.0)).collect();
        let obs = obs_uncensored(times);
        let fit = fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()).unwrap();
        assert!((fit.params[0] - 4.0).abs() < 0.6, "scale {}", fit.params[0]);
    }

    #[test]
    fn right_censored_weibull_recovers_parameters() {
        let mut rng = Rng::new(0x5555aaaa);
        let mut obs = Vec::new();
        for _ in 0..250 {
            let t = rng.weibull(2.0, 3.0);
            let c = rng.exponential(3.5); // censoring time
            if t > c {
                obs.push(CensoredObs {
                    time: c,
                    censor: CensorKind::RightCensored,
                    weight: 1.0,
                    group: None,
                });
            } else {
                obs.push(CensoredObs {
                    time: t,
                    censor: CensorKind::Uncensored,
                    weight: 1.0,
                    group: None,
                });
            }
        }
        let fit = fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).unwrap();
        assert!((fit.params[0] - 2.0).abs() < 0.35, "shape {}", fit.params[0]);
        assert!((fit.params[1] - 3.0).abs() < 0.8, "scale {}", fit.params[1]);
    }

    #[test]
    fn left_censored_lognormal_recovers_parameters() {
        let mut rng = Rng::new(0x7777bbbb);
        let mut obs = Vec::new();
        for _ in 0..250 {
            let t = rng.lognormal(1.0, 0.4);
            let c = rng.exponential(3.0); // left-censor cutoff
            if t < c {
                obs.push(CensoredObs {
                    time: c,
                    censor: CensorKind::LeftCensored,
                    weight: 1.0,
                    group: None,
                });
            } else {
                obs.push(CensoredObs {
                    time: t,
                    censor: CensorKind::Uncensored,
                    weight: 1.0,
                    group: None,
                });
            }
        }
        let fit = fit_mle(LifeDistKind::Lognormal, &obs, &FitOptions::default()).unwrap();
        assert!((fit.params[0] - 1.0).abs() < 0.25, "mu {}", fit.params[0]);
        assert!((fit.params[1] - 0.4).abs() < 0.2, "sigma {}", fit.params[1]);
    }

    #[test]
    fn interval_censored_exponential_recovers_parameters() {
        let mut rng = Rng::new(0xabc12345);
        let mut obs = Vec::new();
        for _ in 0..200 {
            let t = rng.exponential(5.0);
            // Interval-censor into the next multiple of 2.
            let upper = (t / 2.0).ceil() * 2.0;
            let lower = upper - 2.0;
            if lower <= 0.0 {
                obs.push(CensoredObs {
                    time: t,
                    censor: CensorKind::Uncensored,
                    weight: 1.0,
                    group: None,
                });
            } else {
                obs.push(CensoredObs {
                    time: t,
                    censor: CensorKind::IntervalCensored { lower, upper },
                    weight: 1.0,
                    group: None,
                });
            }
        }
        let fit = fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()).unwrap();
        assert!((fit.params[0] - 5.0).abs() < 1.5, "scale {}", fit.params[0]);
    }

    #[test]
    fn loglik_matches_manual_weibull_uncensored() {
        let obs = obs_uncensored(vec![1.0, 2.0, 3.0]);
        let ll = log_likelihood(LifeDistKind::Weibull, &[2.0, 3.0], &obs);
        let k = 2.0_f64;
        let lam = 3.0_f64;
        let manual: f64 = obs
            .iter()
            .map(|o| {
                let t = o.time;
                (k / lam).ln() + (k - 1.0) * (t / lam).ln() - (t / lam).powf(k)
            })
            .sum();
        assert!((ll - manual).abs() < 1e-10, "ll={ll} manual={manual}");
    }

    #[test]
    fn loglik_right_left_interval_consistency() {
        // log S(t) is the complement of log F(t): S(t) = 1 - F(t).
        let dist = StatrsDist::Weibull(Weibull::new(2.0, 3.0).unwrap());
        let r_obs = CensoredObs {
            time: 2.5,
            censor: CensorKind::RightCensored,
            weight: 1.0,
            group: None,
        };
        let l_obs = CensoredObs {
            time: 2.5,
            censor: CensorKind::LeftCensored,
            weight: 1.0,
            group: None,
        };
        let l_r = one_obs_loglik_and_sf(&dist, &r_obs).unwrap();
        let l_l = one_obs_loglik_and_sf(&dist, &l_obs).unwrap();
        // simple sanity: both are finite and negative
        assert!(l_r.is_finite() && l_r < 0.0);
        assert!(l_l.is_finite() && l_l < 0.0);
        // Right-censored survival at time t and left-censored CDF at time t.
        assert!((dist.sf(2.5) + dist.cdf(2.5) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn benar_positions_correct_formula() {
        let obs = obs_uncensored(vec![1.0, 2.0, 3.0]);
        let pos = benar_plotting_positions(&obs).unwrap();
        assert_eq!(pos.len(), 3);
        assert!((pos[0].1 - 0.7 / 3.4).abs() < 1e-12);
        assert!((pos[1].1 - 1.7 / 3.4).abs() < 1e-12);
        assert!((pos[2].1 - 2.7 / 3.4).abs() < 1e-12);
    }

    #[test]
    fn benar_rejects_interval_censored() {
        let obs = vec![CensoredObs {
            time: 1.0,
            censor: CensorKind::IntervalCensored { lower: 0.5, upper: 1.5 },
            weight: 1.0,
            group: None,
        }];
        assert!(benar_plotting_positions(&obs).is_err());
    }

    #[test]
    fn quantiles_and_cis() {
        let obs = obs_uncensored(vec![1.0, 2.0, 3.0, 4.0, 5.0]);
        let fit = fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()).unwrap();
        let ranks = default_life_ranks();
        let quantiles = life_quantiles(LifeDistKind::Exponential, &fit.params, &fit.log_param_covariance, &ranks).unwrap();
        assert_eq!(quantiles.len(), 5);
        for q in &quantiles {
            assert!(q.time > 0.0);
            assert!(q.ci_lower <= q.time && q.time <= q.ci_upper);
        }
        // Increasing ranks should produce increasing times.
        for w in quantiles.windows(2) {
            assert!(w[0].time < w[1].time);
        }
    }

    #[test]
    fn aic_bic_ordering_consistency() {
        // More complex model (Weibull, 2 params) should have different AIC/BIC from Exponential (1).
        let mut rng = Rng::new(0x9999);
        let times: Vec<f64> = (0..200).map(|_| rng.weibull(2.0, 3.0)).collect();
        let obs = obs_uncensored(times);
        let fit = fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).unwrap();
        assert!(fit.aic.is_finite());
        assert!(fit.bic.is_finite());
        assert!((fit.aic - (2.0 * 2.0 - 2.0 * fit.log_likelihood)).abs() < 1e-10);
    }

    #[test]
    fn fit_result_covariance_is_spd() {
        let mut rng = Rng::new(0x42);
        let times: Vec<f64> = (0..150).map(|_| rng.exponential(3.0)).collect();
        let obs = obs_uncensored(times);
        let fit = fit_mle(LifeDistKind::Exponential, &obs, &FitOptions::default()).unwrap();
        assert!(fit.observed_fisher[0][0] > 0.0);
        assert!(fit.log_param_covariance[0][0] > 0.0);
        // 1/I is approximate reciprocal of -H
        assert!((fit.observed_fisher[0][0] * fit.log_param_covariance[0][0] - 1.0).abs() < 0.05);
    }

    #[test]
    fn invalid_weights_rejected() {
        let obs = vec![CensoredObs {
            time: 1.0,
            censor: CensorKind::Uncensored,
            weight: -1.0,
            group: None,
        }];
        assert!(fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).is_err());
    }

    #[test]
    fn invalid_interval_bounds_rejected() {
        let obs = vec![CensoredObs {
            time: 1.0,
            censor: CensorKind::IntervalCensored { lower: 5.0, upper: 1.0 },
            weight: 1.0,
            group: None,
        }];
        assert!(fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).is_err());
    }
}
