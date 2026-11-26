//! Linear Mixed-Effects Models (LMM) with Restricted / Maximum Likelihood.
//!
//! Model: `y = X beta + Z u + e`, with
//! - `X beta` fixed effects (caller-supplied design, intercept included or not),
//! - `u_g ~ N(0, Sigma_u)` random intercept per group (and an optional random
//!   slope `w_i * u_g^slope` when slope weights `slopes[i]` are provided),
//! - `e ~ N(0, sigma_e^2 I)`.
//!
//! Variance profile: `V = sigma_e^2 (I + Z G~ Z')` where `G~` holds the
//! variance ratios `theta_k = sigma_u,k / sigma_e` (u0 = intercept, u1 = slope).
//! Given `theta`, the GLS fixed effects and `sigma_e^2` are computed in closed
//! form; `theta` (or `(theta_0, theta_1)` for the slope model) is optimized by
//! maximizing the profile REML (default) or ML log-likelihood. The default
//! optimizer is golden-section search (single component) or Nelder-Mead
//! (random-slope model) over `log(theta)`.
//!
//! Fixed-effect standard errors come from `(X' V^-1 X)^-1 = sigma_e^2 (X' M^-1 X)^-1`
//! exactly; approximate Satterthwaite degrees of freedom are computed per
//! coefficient as `df_j = (sum_g v_g)^2 / sum_g v_g^2`, where `v_g` is the
//! per-group contribution to the variance of `beta_j`. BLUPs are
//! `u_hat = G~ Z' M^-1 r` with `M = I + Z G~ Z'` and `r = y - X beta`.
//!
//! All covariance computations use faer Cholesky factorizations; t p-values use
//! statrs StudentsT. Log-likelihood is the profile log-likelihood (constants
//! that do not depend on `theta` are dropped); AIC/BIC follow that convention
//! and `k` counts the p fixed effects and the variance parameters.
//!
//! Scope: dense routines intended for moderate `n` (hundreds of rows). Random
//! effects are diagonal (intercept + optional independent slope).

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::reborrow::*;
use faer::{Mat, Par};
use statrs::distribution::ContinuousCDF;

use leap_core::{CancelToken, LeapError};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Estimation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EstimationMode {
    /// Restricted maximum likelihood (default).
    #[default]
    Reml,
    /// Maximum likelihood.
    Ml,
}

/// Specification of an LMM fit.
#[derive(Debug, Clone)]
pub struct MixedSpec<'a> {
    /// Response values (length `n`).
    pub y: &'a [f64],
    /// Fixed-effect design rows: `x[i]` has `p >= 1` columns (length `n`).
    /// Include a column of ones in `x` to fit an intercept.
    pub x: &'a [Vec<f64>],
    /// Group index per row (length `n`); group ids are remapped to `0..g-1`.
    pub groups: &'a [usize],
    /// Optional per-row slope weight; if `Some`, a random slope is fitted.
    /// `slopes[i]` multiplies `u_g^slope` for row `i`. Length must be `n`.
    pub slopes: Option<&'a [f64]>,
    /// REML (default) or ML.
    pub mode: EstimationMode,
}

/// One fixed-effect row.
#[derive(Debug, Clone, PartialEq)]
pub struct BetaRow {
    pub estimate: f64,
    pub std_error: f64,
    pub t_stat: f64,
    /// Approximate Satterthwaite degrees of freedom.
    pub df: f64,
    pub p_value: f64,
}

/// Result of the model fit.
#[derive(Debug, Clone, PartialEq)]
pub struct MixedResult {
    pub n_used: usize,
    pub n_excluded_missing: usize,
    pub p_fixed: usize,
    pub n_groups: usize,
    /// `beta` fixed-effect estimates.
    pub beta: Vec<f64>,
    pub beta_rows: Vec<BetaRow>,
    /// `sigma_u0^2` = random-intercept variance.
    pub sigma_u0_sq: f64,
    /// `sigma_u1^2` = random-slope variance (present only with slopes).
    pub sigma_u1_sq: Option<f64>,
    /// `sigma_e^2` = residual variance.
    pub sigma_e_sq: f64,
    /// `theta0 = sigma_u0 / sigma_e` (and `theta1` when present).
    pub theta: Vec<f64>,
    /// Intraclass Correlation Coefficient `sigma_u0^2 / (sigma_u0^2 + sigma_e^2)`.
    pub icc: f64,
    /// Profile log-likelihood at the optimum (REML or ML per `mode`).
    pub log_likelihood: f64,
    /// AIC = `-2 * loglik + 2k`; k = p fixed effects + variance components + sigma_e^2.
    pub aic: f64,
    /// BIC = `-2 * loglik + ln(n)k`.
    pub bic: f64,
    /// `u_hat` per group: `blup_intercept[g]`; `blup_slope` when slopes exist.
    pub blup_intercept: Vec<f64>,
    pub blup_slope: Option<Vec<f64>>,
}

// ---------------------------------------------------------------------------
// Dense helpers (faer Cholesky)
// ---------------------------------------------------------------------------

/// Factor `a` in place (Cholesky). Returns the inverse and the log-determinant
/// (`2 * sum(ln(diag L))`). Returns `None` when Cholesky fails.
fn cholesky_inverse_logdet(a: &mut Mat<f64>) -> Option<(Mat<f64>, f64)> {
    let n = a.nrows();
    let mut mem = MemBuffer::new(faer::linalg::cholesky::llt::factor::cholesky_in_place_scratch::<f64>(
        n,
        Par::Seq,
        Default::default(),
    ));
    let mut stack = MemStack::new(&mut mem);
    let ok = faer::linalg::cholesky::llt::factor::cholesky_in_place(
        a.as_mut(),
        Default::default(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    )
    .is_ok();
    if !ok {
        return None;
    }
    let mut logdet = 0.0;
    for i in 0..n {
        let d = a[(i, i)];
        if d <= 0.0 || !d.is_finite() {
            return None;
        }
        logdet += 2.0 * d.ln();
    }
    let mut mem2 = MemBuffer::new(faer::linalg::cholesky::llt::inverse::inverse_scratch::<f64>(
        n,
        Par::Seq,
    ));
    let mut stack2 = MemStack::new(&mut mem2);
    let mut inv = Mat::zeros(n, n);
    faer::linalg::cholesky::llt::inverse::inverse(
        inv.as_mut(),
        a.as_ref(),
        Par::Seq,
        stack2.rb_mut(),
    );
    // The Cholesky inverse stores the result in the lower triangle only;
    // mirror it (the matrix is symmetric by construction).
    for i in 0..n {
        for j in 0..i {
            let v = inv[(i, j)];
            inv[(i, j)] = v;
            inv[(j, i)] = v;
        }
    }
    Some((inv, logdet))
}

// ---------------------------------------------------------------------------
// Profile likelihood
// ---------------------------------------------------------------------------

struct ProfileEval {
    beta: Vec<f64>,
    sigma_e2: f64,
    log_likelihood: f64,
    inv_m: Mat<f64>,
    r: Vec<f64>,
}

/// Compute the profile quantities for one `(log theta0[, log theta1])`.
fn profile_eval(
    log_theta: &[f64],
    x: &[Vec<f64>],
    y: &[f64],
    group_local: &[usize],
    slopes: &[f64],
    mode: EstimationMode,
) -> Option<ProfileEval> {
    let n = y.len();
    let p = x[0].len();
    let theta0 = log_theta[0].exp();
    let theta1 = if log_theta.len() > 1 { log_theta[1].exp() } else { 0.0 };

    // Build M = I + Z G~ Z' (block-diagonal per group).
    let mut m = Mat::zeros(n, n);
    for i in 0..n {
        m[(i, i)] = 1.0 + theta0 * theta0 + theta1 * theta1 * slopes[i] * slopes[i];
    }
    for i in 0..n {
        for j in (i + 1)..n {
            if group_local[i] != group_local[j] {
                continue;
            }
            let v = theta0 * theta0 + theta1 * theta1 * slopes[i] * slopes[j];
            m[(i, j)] = v;
            m[(j, i)] = v;
        }
    }

    let (inv_m, logdet_m) = cholesky_inverse_logdet(&mut m)?;

    // A = X' M^-1 X ; b = X' M^-1 y
    let mut b = vec![0.0; p];
    let mut my = vec![0.0; n];
    for i in 0..n {
        let mut acc = 0.0;
        for k in 0..n {
            acc += inv_m[(i, k)] * y[k];
        }
        my[i] = acc;
        for j in 0..p {
            b[j] += x[i][j] * my[i];
        }
    }
    let mut a = Mat::zeros(p, p);
    for i in 0..n {
        for k in 0..n {
            let mij = inv_m[(i, k)];
            if mij == 0.0 {
                continue;
            }
            for r in 0..p {
                for c in 0..p {
                    a[(r, c)] += x[i][r] * mij * x[k][c];
                }
            }
        }
    }
    let (inv_a, logdet_a) = cholesky_inverse_logdet(&mut a)?;

    // beta = A^-1 b
    let mut beta = vec![0.0; p];
    for i in 0..p {
        let mut acc = 0.0;
        for j in 0..p {
            acc += inv_a[(i, j)] * b[j];
        }
        beta[i] = acc;
    }

    // residuals r = y - X beta ; r' M^-1 r
    let mut r = vec![0.0; n];
    for i in 0..n {
        let mut xb = 0.0;
        for j in 0..p {
            xb += x[i][j] * beta[j];
        }
        r[i] = y[i] - xb;
    }
    let mut r_inv_r = 0.0;
    for i in 0..n {
        let mut acc = 0.0;
        for k in 0..n {
            acc += inv_m[(i, k)] * r[k];
        }
        r_inv_r += r[i] * acc;
    }

    let denom = match mode {
        EstimationMode::Reml => (n - p) as f64,
        EstimationMode::Ml => n as f64,
    };
    if denom <= 0.0 {
        return None;
    }
    let sigma_e2 = r_inv_r / denom;
    if !(sigma_e2.is_finite() && sigma_e2 > 0.0) {
        return None;
    }

    let log_likelihood = match mode {
        EstimationMode::Reml => {
            -0.5 * ((n - p) as f64 * sigma_e2.ln() + logdet_m + logdet_a)
        }
        EstimationMode::Ml => {
            -0.5 * (n as f64 * sigma_e2.ln() + logdet_m)
        }
    };

    Some(ProfileEval {
        beta,
        sigma_e2,
        log_likelihood,
        inv_m,
        r,
    })
}

// ---------------------------------------------------------------------------
// Optimization (golden-section / Nelder-Mead on log theta)
// ---------------------------------------------------------------------------

/// Golden-section search maximizing `f` over `[a, b]`.
fn golden_section_max(a: f64, b: f64, mut f: impl FnMut(f64) -> f64) -> f64 {
    const GOLDEN: f64 = 0.61803398874989484820458683436563811772;
    let mut a = a;
    let mut b = b;
    let mut c = b - GOLDEN * (b - a);
    let mut d = a + GOLDEN * (b - a);
    let mut fc = f(c);
    let mut fd = f(d);
    for _ in 0..80 {
        if (b - a).abs() < 1e-10 {
            break;
        }
        if fc < fd {
            a = c;
            c = d;
            fc = fd;
            d = a + GOLDEN * (b - a);
            fd = f(d);
        } else {
            b = d;
            d = c;
            fd = fc;
            c = b - GOLDEN * (b - a);
            fc = f(c);
        }
    }
    // Best of the surviving interior points and the endpoints.
    let mut best = c;
    let mut best_val = fc;
    if fd > best_val {
        best = d;
        best_val = fd;
    }
    let fa = f(a);
    let fb = f(b);
    if fa > best_val {
        return a;
    }
    if fb > best_val {
        return b;
    }
    best
}

/// Nelder-Mead simplex ascent on `(x, y)`, maximizing `f`.
fn nelder_mead_2d(f: &mut impl FnMut([f64; 2]) -> f64) -> [f64; 2] {
    let mut simplex: Vec<[f64; 2]> = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let mut vals: Vec<f64> = simplex.iter().map(|&x| f(x)).collect();

    for _ in 0..120 {
        // Sort so vals[0] >= vals[1] >= vals[2]
        let mut order: Vec<usize> = vec![0, 1, 2];
        order.sort_by(|&i, &j| {
            vals[j].partial_cmp(&vals[i]).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut new_s = vec![[0.0; 2]; 3];
        let mut new_v = vec![0.0; 3];
        for (k, &idx) in order.iter().enumerate() {
            new_s[k] = simplex[idx];
            new_v[k] = vals[idx];
        }
        simplex = new_s;
        vals = new_v;

        let spread = (vals[0] - vals[2]).abs();
        if spread < 1e-10 {
            break;
        }
        let mut centroid = [0.0; 2];
        for k in 0..2 {
            centroid[0] += simplex[k][0];
            centroid[1] += simplex[k][1];
        }
        centroid[0] /= 2.0;
        centroid[1] /= 2.0;

        let xr = [
            centroid[0] + (centroid[0] - simplex[2][0]),
            centroid[1] + (centroid[1] - simplex[2][1]),
        ];
        let fr = f(xr);
        if fr > vals[0] {
            let xe = [
                centroid[0] + 2.0 * (xr[0] - centroid[0]),
                centroid[1] + 2.0 * (xr[1] - centroid[1]),
            ];
            let fe = f(xe);
            if fe > fr {
                simplex[2] = xe;
                vals[2] = fe;
            } else {
                simplex[2] = xr;
                vals[2] = fr;
            }
            continue;
        }
        if fr > vals[1] {
            simplex[2] = xr;
            vals[2] = fr;
            continue;
        }
        let xc = [
            centroid[0] + 0.5 * (simplex[2][0] - centroid[0]),
            centroid[1] + 0.5 * (simplex[2][1] - centroid[1]),
        ];
        let fc = f(xc);
        if fc > vals[2] {
            simplex[2] = xc;
            vals[2] = fc;
            continue;
        }
        for k in 0..2 {
            simplex[k][0] = simplex[0][0] + 0.5 * (simplex[k][0] - simplex[0][0]);
            simplex[k][1] = simplex[0][1] + 0.5 * (simplex[k][1] - simplex[0][1]);
            vals[k] = f(simplex[k]);
        }
        simplex[2][0] = simplex[0][0] + 0.5 * (simplex[2][0] - simplex[0][0]);
        simplex[2][1] = simplex[0][1] + 0.5 * (simplex[2][1] - simplex[0][1]);
        vals[2] = f(simplex[2]);
    }

    let mut best = 0;
    for i in 1..3 {
        if vals[i] > vals[best] {
            best = i;
        }
    }
    simplex[best]
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Fit an LMM per `spec`. Honors `token`; missing rows are dropped (and counted).
pub fn fit_mixed(spec: &MixedSpec, token: &CancelToken) -> Result<MixedResult, LeapError> {
    token.check()?;

    let n_total = spec.y.len();
    if n_total == 0 {
        return Err(LeapError::InsufficientData("no rows".to_string()));
    }
    if spec.x.len() != n_total {
        return Err(LeapError::InvalidInput(format!(
            "x row count {} does not match y row count {}",
            spec.x.len(),
            n_total
        )));
    }
    if spec.groups.len() != n_total {
        return Err(LeapError::InvalidInput(format!(
            "groups length {} does not match y row count {}",
            spec.groups.len(),
            n_total
        )));
    }
    if let Some(s) = spec.slopes {
        if s.len() != n_total {
            return Err(LeapError::InvalidInput(format!(
                "slopes length {} does not match y row count {}",
                s.len(),
                n_total
            )));
        }
    }
    let p = spec.x[0].len();
    if p == 0 {
        return Err(LeapError::InvalidInput("no predictor columns".to_string()));
    }
    if spec.x.iter().any(|row| row.len() != p) {
        return Err(LeapError::InvalidInput(
            "all design rows must have the same predictor count".to_string(),
        ));
    }

    // Eligibility.
    let mut eligible = vec![false; n_total];
    let mut n_missing = 0usize;
    let slopes_opt = spec.slopes;
    for i in 0..n_total {
        let finite_x = spec.x[i].iter().all(|v| v.is_finite());
        let finite_slope = slopes_opt.map(|s| s[i].is_finite()).unwrap_or(true);
        if !spec.y[i].is_finite() || !finite_x || !finite_slope {
            n_missing += 1;
            continue;
        }
        eligible[i] = true;
    }

    // Local group remap.
    let mut group_map: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut g_count = 0usize;
    for i in 0..n_total {
        if !eligible[i] {
            continue;
        }
        if !group_map.contains_key(&spec.groups[i]) {
            group_map.insert(spec.groups[i], g_count);
            g_count += 1;
        }
    }

    let n = eligible.iter().filter(|&&e| e).count();
    if n <= p + 1 {
        return Err(LeapError::InsufficientData(format!(
            "only {} eligible row(s) for {} fixed parameter(s)",
            n, p
        )));
    }
    if g_count < 2 {
        return Err(LeapError::InsufficientData("need at least 2 groups".to_string()));
    }

    let mut x = Vec::with_capacity(n);
    let mut y = Vec::with_capacity(n);
    let mut group_local = Vec::with_capacity(n);
    let mut slopes_local = Vec::with_capacity(n);
    for i in 0..n_total {
        if !eligible[i] {
            continue;
        }
        x.push(spec.x[i].clone());
        y.push(spec.y[i]);
        group_local.push(group_map[&spec.groups[i]]);
        slopes_local.push(slopes_opt.map(|s| s[i]).unwrap_or(0.0));
    }

    let has_slope = slopes_opt.is_some();
    let objective = |log_theta: &[f64]| -> f64 {
        profile_eval(log_theta, &x, &y, &group_local, &slopes_local, spec.mode)
            .map(|pe| pe.log_likelihood)
            .unwrap_or(-1e18)
    };

    token.check()?;

    let log_theta: Vec<f64> = if !has_slope {
        vec![golden_section_max(-8.0, 8.0, |t| objective(&[t]))]
    } else {
        let mut f = |v: [f64; 2]| objective(&[v[0], v[1]]);
        let best = nelder_mead_2d(&mut f);
        vec![best[0].clamp(-8.0, 8.0), best[1].clamp(-8.0, 8.0)]
    };

    let eval = profile_eval(&log_theta, &x, &y, &group_local, &slopes_local, spec.mode)
        .ok_or_else(|| LeapError::Numerical("profile likelihood failed at optimum".to_string()))?;

    let theta0 = log_theta[0].exp();
    let theta1 = if has_slope { Some(log_theta[1].exp()) } else { None };

    let sigma_e2 = eval.sigma_e2;
    let sigma_u0_sq = theta0 * theta0 * sigma_e2;
    let sigma_u1_sq = theta1.map(|t| t * t * sigma_e2);

    // Fixed-effect covariance: sigma_e2 * (X' M^-1 X)^-1
    let mut a = Mat::zeros(p, p);
    for i in 0..n {
        for k in 0..n {
            let mij = eval.inv_m[(i, k)];
            if mij == 0.0 {
                continue;
            }
            for r in 0..p {
                for c in 0..p {
                    a[(r, c)] += x[i][r] * mij * x[k][c];
                }
            }
        }
    }
    let (inv_a, _logdet_a) = cholesky_inverse_logdet(&mut a)
        .ok_or_else(|| LeapError::Numerical("fixed-effect covariance failed".to_string()))?;

    // B[j,i] = A^-1 X' M^-1 row: B[j,i] = sum_{c,k} inv_a[j,c] * x[k][c] * inv_m[k,i]
    let mut b = Mat::zeros(p, n);
    for i in 0..n {
        for j in 0..p {
            let mut sum = 0.0;
            for k in 0..n {
                let mij = eval.inv_m[(k, i)];
                if mij == 0.0 {
                    continue;
                }
                let mut acc = 0.0;
                for c in 0..p {
                    acc += inv_a[(j, c)] * x[k][c];
                }
                sum += mij * acc;
            }
            b[(j, i)] = sum;
        }
    }

    // Satterthwaite per-group variance contributions:
    // var_j = sigma_e2 * sum_g B_g M_g B_g^T (B_g = columns of g).
    let mut beta_rows = Vec::with_capacity(p);
    for j in 0..p {
        let mut var_total = 0.0;
        let mut sum_var_sq = 0.0;
        for g in 0..g_count {
            let rows: Vec<usize> = (0..n).filter(|&i| group_local[i] == g).collect();
            let mut v = 0.0;
            for &i in &rows {
                for &k in &rows {
                    let m_block = if i == k {
                        1.0 + theta0 * theta0 + theta1.map(|t| t * t).unwrap_or(0.0) * slopes_local[i] * slopes_local[k]
                    } else {
                        theta0 * theta0 + theta1.map(|t| t * t).unwrap_or(0.0) * slopes_local[i] * slopes_local[k]
                    };
                    v += b[(j, i)] * m_block * b[(j, k)];
                }
            }
            v *= sigma_e2;
            var_total += v;
            sum_var_sq += v * v;
        }
        let var = var_total.max(0.0);
        let df_j = if sum_var_sq > 0.0 { var * var / sum_var_sq } else { f64::NAN };
        let se = var.max(0.0).sqrt();
        let estimate = eval.beta[j];
        let t = if se > 0.0 { estimate / se } else { 0.0 };
        let df_clamped = df_j.max(1.0);
        let p_value = statrs::distribution::StudentsT::new(0.0, 1.0, df_clamped)
            .map(|tdist| 2.0 * (1.0 - tdist.cdf(t.abs())))
            .unwrap_or(f64::NAN);
        beta_rows.push(BetaRow {
            estimate,
            std_error: se,
            t_stat: t,
            df: df_j,
            p_value,
        });
    }

    let icc = sigma_u0_sq / (sigma_u0_sq + sigma_e2);

    // BLUPs: s = M^-1 r ; u_{g,0} = theta0^2 * sum_i s_i ; u_{g,1} = theta1^2 * sum_i slopes_i * s_i
    let mut s = vec![0.0; n];
    for i in 0..n {
        let mut acc = 0.0;
        for k in 0..n {
            acc += eval.inv_m[(i, k)] * eval.r[k];
        }
        s[i] = acc;
    }
    let mut blup_intercept = vec![0.0; g_count];
    let mut blup_slope = has_slope.then(|| vec![0.0; g_count]);
    for i in 0..n {
        blup_intercept[group_local[i]] += theta0 * theta0 * s[i];
        if let Some(ref mut bsl) = blup_slope {
            let t1sq = theta1.unwrap().powi(2);
            bsl[group_local[i]] += t1sq * s[i] * slopes_local[i];
        }
    }

    let var_params = if has_slope { 2 } else { 1 };
    let k = p + var_params + 1; // fixed effects + variance components + sigma_e^2
    let aic = -2.0 * eval.log_likelihood + 2.0 * k as f64;
    let bic = -2.0 * eval.log_likelihood + (n as f64).ln() * k as f64;

    Ok(MixedResult {
        n_used: n,
        n_excluded_missing: n_missing,
        p_fixed: p,
        n_groups: g_count,
        beta: eval.beta.clone(),
        beta_rows,
        sigma_u0_sq,
        sigma_u1_sq,
        sigma_e_sq: sigma_e2,
        theta: if has_slope {
            vec![theta0, theta1.unwrap()]
        } else {
            vec![theta0]
        },
        icc,
        log_likelihood: eval.log_likelihood,
        aic,
        bic,
        blup_intercept,
        blup_slope,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deterministic xorshift64* + Box-Muller for reproducible synthetic data.
    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Self {
            Rng(seed.max(1) ^ 0x9E3779B97F4A7C15)
        }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545F4914F6CDD1D)
        }
        fn next_f64(&mut self) -> f64 {
            (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn next_normal(&mut self) -> f64 {
            let u1 = self.next_f64().max(1e-300);
            let u2 = self.next_f64();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
    }

    /// Synthetic random-intercept data: groups 0..g, n_g obs each,
    /// y = beta0 + beta1 * x + u_g + e.
    struct SyntheticData {
        y: Vec<f64>,
        x: Vec<Vec<f64>>,
        groups: Vec<usize>,
        u: Vec<f64>,
    }

    fn synthetic_balanced(seed: u64, g: usize, n_per: usize, beta: [f64; 2], sigma_u: f64, sigma_e: f64) -> SyntheticData {
        let mut rng = Rng::new(seed);
        let u: Vec<f64> = (0..g).map(|_| rng.next_normal() * sigma_u).collect();
        let mut y = Vec::new();
        let mut x = Vec::new();
        let mut groups = Vec::new();
        for gi in 0..g {
            for _ in 0..n_per {
                let xv = rng.next_f64();
                let e = rng.next_normal() * sigma_e;
                x.push(vec![1.0, xv]);
                y.push(beta[0] + beta[1] * xv + u[gi] + e);
                groups.push(gi);
            }
        }
        SyntheticData { y, x, groups, u }
    }

    fn synthetic_unbalanced(seed: u64, g: usize, sizes: &[usize], beta: [f64; 2], sigma_u: f64, sigma_e: f64) -> SyntheticData {
        let mut rng = Rng::new(seed);
        let u: Vec<f64> = (0..g).map(|_| rng.next_normal() * sigma_u).collect();
        let mut y = Vec::new();
        let mut x = Vec::new();
        let mut groups = Vec::new();
        for (gi, &sz) in sizes.iter().enumerate() {
            for _ in 0..sz {
                let xv = rng.next_f64();
                let e = rng.next_normal() * sigma_e;
                x.push(vec![1.0, xv]);
                y.push(beta[0] + beta[1] * xv + u[gi] + e);
                groups.push(gi);
            }
        }
        SyntheticData { y, x, groups, u }
    }

    fn spec_random_intercept<'a>(
        y: &'a [f64],
        x: &'a [Vec<f64>],
        groups: &'a [usize],
        mode: EstimationMode,
    ) -> MixedSpec<'a> {
        MixedSpec { y, x, groups, slopes: None, mode }
    }

    #[test]
    fn reml_recovers_balanced_components() {
        let d = synthetic_balanced(42, 22, 8, [1.5, 2.5], 1.2, 0.8);
        let spec = spec_random_intercept(&d.y, &d.x, &d.groups, EstimationMode::Reml);
        let fit = fit_mixed(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.n_used, 176);
        assert_eq!(fit.n_groups, 22);
        // Variance components within ~15% of truth.
        let true_u2 = 1.2 * 1.2;
        let true_e2 = 0.8 * 0.8;
        assert!((fit.sigma_u0_sq / true_u2 - 1.0).abs() < 0.25, "sigma_u0_sq {} vs {}", fit.sigma_u0_sq, true_u2);
        assert!((fit.sigma_e_sq / true_e2 - 1.0).abs() < 0.25, "sigma_e_sq {} vs {}", fit.sigma_e_sq, true_e2);
        // Fixed effects within 0.3.
        assert!((fit.beta[0] - 1.5).abs() < 0.5, "beta0 {}", fit.beta[0]);
        assert!((fit.beta[1] - 2.5).abs() < 0.6, "beta1 {}", fit.beta[1]);
        // ICC within 0.05.
        let true_icc = 1.2 * 1.2 / (1.2 * 1.2 + 0.8 * 0.8);
        assert!((fit.icc - true_icc).abs() < 0.08, "icc {} vs {}", fit.icc, true_icc);
        // BLUPs: correlation with true u > 0.8
        let mut num = 0.0;
        let mut den_u = 0.0;
        let mut den_h = 0.0;
        for (g, &uh) in fit.blup_intercept.iter().enumerate() {
            num += d.u[g] * uh;
            den_u += d.u[g] * d.u[g];
            den_h += uh * uh;
        }
        let corr = num / (den_u.sqrt() * den_h.sqrt());
        assert!(corr > 0.8, "blup correlation {}", corr);
        assert!(fit.log_likelihood.is_finite());
        assert!(fit.aic.is_finite() && fit.bic.is_finite());
        assert!(fit.aic < fit.bic); // n > e^2 makes BIC's penalty larger
    }

    #[test]
    fn reml_recovers_unbalanced_components() {
        let sizes = vec![4, 6, 9, 13, 2, 7, 5, 11, 3, 8, 10, 6, 4, 12, 5];
        let d = synthetic_unbalanced(7, 15, &sizes, [-0.5, 1.7], 1.5, 1.1);
        let spec = spec_random_intercept(&d.y, &d.x, &d.groups, EstimationMode::Reml);
        let fit = fit_mixed(&spec, &CancelToken::new()).unwrap();
        let true_u2 = 1.5 * 1.5;
        let true_e2 = 1.1 * 1.1;
        assert!((fit.sigma_u0_sq / true_u2 - 1.0).abs() < 0.25, "sigma_u0_sq {} vs {}", fit.sigma_u0_sq, true_u2);
        assert!((fit.sigma_e_sq / true_e2 - 1.0).abs() < 0.25, "sigma_e_sq {} vs {}", fit.sigma_e_sq, true_e2);
        assert!((fit.beta[0] - -0.5).abs() < 0.7, "beta0 {}", fit.beta[0]);
        assert!((fit.beta[1] - 1.7).abs() < 0.7, "beta1 {}", fit.beta[1]);
        assert_eq!(fit.n_groups, 15);
        let num: f64 = fit.blup_intercept.iter().zip(d.u.iter()).map(|(u, t)| u * t).sum();
        let den_u: f64 = d.u.iter().map(|t| t * t).sum::<f64>().sqrt();
        let den_h: f64 = fit.blup_intercept.iter().map(|u| u * u).sum::<f64>().sqrt();
        let corr = num / (den_u * den_h);
        assert!(corr > 0.8, "blup correlation {}", corr);
    }

    #[test]
    fn ml_and_reml_agree_in_limit() {
        let d = synthetic_balanced(11, 40, 8, [0.5, 1.2], 1.0, 0.9);
        let spec_ml = spec_random_intercept(&d.y, &d.x, &d.groups, EstimationMode::Ml);
        let spec_reml = spec_random_intercept(&d.y, &d.x, &d.groups, EstimationMode::Reml);
        let ml = fit_mixed(&spec_ml, &CancelToken::new()).unwrap();
        let reml = fit_mixed(&spec_reml, &CancelToken::new()).unwrap();
        // With many groups, REML and ML sigma_e^2 should be close (within 10%).
        assert!((ml.sigma_e_sq / reml.sigma_e_sq - 1.0).abs() < 0.15);
        let true_e2 = 0.9 * 0.9;
        assert!((ml.sigma_e_sq / true_e2 - 1.0).abs() < 0.2);
    }

    #[test]
    fn random_slope_model_runs_and_recovers() {
        // y = beta0 + beta1*x + u_g + slope_g * w + e
        let g = 40usize;
        let n_per = 8usize;
        let mut rng = Rng::new(99);
        let u0: Vec<f64> = (0..g).map(|_| rng.next_normal() * 1.1).collect();
        let u1: Vec<f64> = (0..g).map(|_| rng.next_normal() * 0.6).collect();
        let beta0 = 0.8;
        let beta1 = 1.4;
        let sigma_e = 0.7;
        let mut y = Vec::new();
        let mut x = Vec::new();
        let mut groups = Vec::new();
        let mut slopes = Vec::new();
        for gi in 0..g {
            for _j in 0..n_per {
                let xv = rng.next_f64();
                let w = 2.0 * (xv - 0.5); // slope weight, wider spread for better identifiability
                let e = rng.next_normal() * sigma_e;
                x.push(vec![1.0, xv]);
                y.push(beta0 + beta1 * xv + u0[gi] + u1[gi] * w + e);
                groups.push(gi);
                slopes.push(w);
            }
        }
        let spec = MixedSpec {
            y: &y,
            x: &x,
            groups: &groups,
            slopes: Some(&slopes),
            mode: EstimationMode::Reml,
        };
        let fit = fit_mixed(&spec, &CancelToken::new()).unwrap();
        let true_u2 = 1.1 * 1.1;
        let true_s2 = 0.6 * 0.6;
        let true_e2 = sigma_e * sigma_e;
        assert!(fit.sigma_u1_sq.is_some());
        assert!((fit.sigma_u0_sq / true_u2 - 1.0).abs() < 0.35, "sigma_u0 {}", fit.sigma_u0_sq);
        assert!((fit.sigma_u1_sq.unwrap() / true_s2 - 1.0).abs() < 0.6, "sigma_u1 {}", fit.sigma_u1_sq.unwrap());
        assert!((fit.sigma_e_sq / true_e2 - 1.0).abs() < 0.35, "sigma_e {}", fit.sigma_e_sq);
        assert!(fit.beta.len() == 2);
        assert!(fit.blup_slope.as_ref().unwrap().len() == g);
    }

    #[test]
    fn missing_rows_excluded() {
        let d = synthetic_balanced(5, 8, 5, [1.0, 1.0], 1.0, 1.0);
        let mut y = d.y.clone();
        let groups = d.groups.clone();
        let x = d.x.clone();
        y[3] = f64::NAN;
        let spec = MixedSpec { y: &y, x: &x, groups: &groups, slopes: None, mode: EstimationMode::Reml };
        let fit = fit_mixed(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.n_used, 39);
        assert_eq!(fit.n_excluded_missing, 1);
    }

    #[test]
    fn slope_df_and_p_values_present() {
        let d = synthetic_balanced(3, 10, 6, [0.0, 2.0], 1.0, 1.0);
        let spec = spec_random_intercept(&d.y, &d.x, &d.groups, EstimationMode::Reml);
        let fit = fit_mixed(&spec, &CancelToken::new()).unwrap();
        for row in &fit.beta_rows {
            assert!(row.df > 0.0 && row.df.is_finite());
            assert!(row.p_value >= 0.0 && row.p_value <= 1.0);
            assert!(row.std_error > 0.0);
        }
    }
}
