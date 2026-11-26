//! LEAP G7 Expansion module: ARIMA(p, d, q) modeling.
//!
//! Implements exact d-order differencing / inverse integration, AR(p)
//! Yule-Walker initialization with OLS (faer Householder QR) fallback,
//! conditional Gaussian maximum likelihood via a Nelder-Mead simplex,
//! stationarity / invertibility checks on the AR and MA polynomials
//! (companion-matrix roots via faer), innovation variance, log-likelihood,
//! AIC / AICc / BIC, and exact h-step ahead point forecasts with 80% / 95%
//! prediction intervals computed from psi-weights (MA(infinity) representation).
//!
//! Conventions:
//! - The mean is estimated as the sample mean of the original series and the
//!   model is fitted on `y - mean`, differenced d times.
//! - Differencing is exact integer-order differencing (recursive first
//!   difference). Inverse integration is exact cumulative summation.
//! - The log-likelihood is the conditional Gaussian likelihood of the
//!   differenced series given the first `p` observations (`mu` estimated from
//!   the sample). `n_used = len(y) - d`.
//! - Prediction intervals are on the original scale and propagate the full
//!   covariance of the deepest-level forecasts through the integration
//!   levels exactly (delta-free exact covariance propagation).

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::{householder, triangular_solve};
use faer::reborrow::*;
use faer::{Conj, Mat, Par};
use statrs::distribution::{ContinuousCDF, Normal};

use leap_core::{CancelToken, LeapError};

/// ARIMA specification. Bounds: `p <= 4`, `d <= 2`, `q <= 4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArimaSpec {
    /// AR order (0..=4).
    pub p: usize,
    /// Differencing order (0..=2).
    pub d: usize,
    /// MA order (0..=4).
    pub q: usize,
}

impl ArimaSpec {
    pub fn new(p: usize, d: usize, q: usize) -> Result<Self, LeapError> {
        if p > 4 {
            return Err(LeapError::InvalidInput(format!("p must be <= 4, got {p}")));
        }
        if d > 2 {
            return Err(LeapError::InvalidInput(format!("d must be <= 2, got {d}")));
        }
        if q > 4 {
            return Err(LeapError::InvalidInput(format!("q must be <= 4, got {q}")));
        }
        Ok(Self { p, d, q })
    }
}

/// Result of an ARIMA fit.
#[derive(Debug, Clone)]
pub struct ArimaResult {
    /// AR coefficients phi[0..p].
    pub phi: Vec<f64>,
    /// MA coefficients theta[0..q] (+theta_j e[t-j]).
    pub theta: Vec<f64>,
    /// Innovation variance sigma^2 (ML estimate for the differenced series).
    pub sigma2: f64,
    /// Estimated sample mean of the original series.
    pub mean: f64,
    /// Number of residual innovations (`len(y) - d`).
    pub n_used: usize,
    /// Conditional log-likelihood (Gaussian).
    pub log_likelihood: f64,
    /// AIC = -2LL + 2k.
    pub aic: f64,
    /// AICc (NaN when n - k - 1 <= 0).
    pub aicc: f64,
    /// BIC = -2LL + k ln(n).
    pub bic: f64,
    /// Number of estimated parameters k (phi + theta + sigma2).
    pub k: usize,
    /// AR polynomial stationary: every root of `1 - sum phi_i z^i = 0` has
    /// |z| > 1.
    pub ar_stationary: bool,
    /// MA polynomial invertible: every root of `1 + sum theta_j z^j = 0` has
    /// |z| > 1.
    pub ma_invertible: bool,
    /// AR polynomial roots as (re, im).
    pub ar_roots: Vec<(f64, f64)>,
    /// MA polynomial roots as (re, im).
    pub ma_roots: Vec<(f64, f64)>,
    /// Innovations (residuals) of the differenced series, length `n_used`.
    pub residuals: Vec<f64>,
    /// Differencing order used.
    pub d: usize,
    /// Last observed value of each level: `anchors[0]` = last centered
    /// original-scale value, `anchors[d]` = last d-th difference.
    pub anchors: Vec<f64>,
}

/// One forecast step.
#[derive(Debug, Clone)]
pub struct ForecastPoint {
    /// Step ahead (1-based).
    pub h: usize,
    /// Point forecast on the original scale.
    pub mean: f64,
    /// Forecast variance on the original scale.
    pub variance: f64,
    /// 80% interval lower bound.
    pub lo80: f64,
    /// 80% interval upper bound.
    pub hi80: f64,
    /// 95% interval lower bound.
    pub lo95: f64,
    /// 95% interval upper bound.
    pub hi95: f64,
}

/// Exact d-order differencing (recursive first difference).
pub fn diff_series(y: &[f64], d: usize) -> Result<Vec<f64>, LeapError> {
    if d == 0 {
        return Ok(y.to_vec());
    }
    if y.len() < d + 1 {
        return Err(LeapError::InsufficientData(format!(
            "need at least {} points for d={d}, got {}",
            d + 1,
            y.len()
        )));
    }
    let mut level = y.to_vec();
    for _ in 0..d {
        let mut next = Vec::with_capacity(level.len() - 1);
        for i in 1..level.len() {
            next.push(level[i] - level[i - 1]);
        }
        level = next;
    }
    Ok(level)
}

/// Inverse of `diff_series`: integrate the d-th differences back to the
/// original scale with exact cumulative sums. `anchors[k]` is the last
/// observed value of level `k` for `k = 0..d` (`anchors.len() == d`); `w`
/// holds the forecasts of the d-th differences. Returns the original-scale
/// series with the same length as `w`.
pub fn integrate_series(
    w: &[f64],
    anchors: &[f64],
) -> Result<Vec<f64>, LeapError> {
    if anchors.is_empty() {
        return Err(LeapError::InvalidInput("anchors must be non-empty".to_string()));
    }
    let d = anchors.len();
    let mut level = w.to_vec();
    for level_idx in (0..d).rev() {
        let anchor = anchors[level_idx];
        let mut out = vec![0.0; level.len()];
        let mut total = anchor;
        for i in 0..level.len() {
            total += level[i];
            out[i] = total;
        }
        level = out;
    }
    Ok(level)
}

// -- small numerical helpers --------------------------------------------------

/// Solve a small dense system via Gaussian elimination with partial pivoting.
fn solve_dense(mat: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = mat.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let mut aug: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let mut row = mat[i].clone();
            row.push(b[i]);
            row
        })
        .collect();
    for col in 0..n {
        let mut max_row = col;
        for row in col + 1..n {
            if aug[row][col].abs() > aug[max_row][col].abs() {
                max_row = row;
            }
        }
        if aug[max_row][col].abs() < 1e-14 {
            return None;
        }
        if max_row != col {
            aug.swap(col, max_row);
        }
        let pivot = aug[col][col];
        for i in (col + 1)..n {
            let f = aug[i][col] / pivot;
            if f == 0.0 {
                continue;
            }
            for j in col..=n {
                aug[i][j] -= f * aug[col][j];
            }
        }
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut s = aug[i][n];
        for j in (i + 1)..n {
            s -= aug[i][j] * x[j];
        }
        if aug[i][i].abs() < 1e-14 {
            return None;
        }
        x[i] = s / aug[i][i];
    }
    Some(x)
}

/// Roots of `1 - sum_{i=1}^{p} c_i z^i = 0` (AR-style polynomial), as (re, im).
///
/// Returns an error when the eigenvalue decomposition fails (faer returns
/// `EvdError::NoConvergence` for non-finite input or when its iteration limit
/// is exhausted). The failure must not be silently turned into "no roots":
/// `all(...)` on an empty root set would report stationary / invertible.
fn ar_poly_roots(c: &[f64]) -> Result<Vec<(f64, f64)>, LeapError> {
    let p = c.len();
    if p == 0 {
        return Ok(Vec::new());
    }
    // Eigenvalues of the companion matrix of z^p - c1 z^{p-1} - ... - cp = 0
    // are the reciprocals of the roots of `1 - sum c_i z^i = 0`.
    let mut m = Mat::zeros(p, p);
    for i in 0..p - 1 {
        m[(i, i + 1)] = 1.0;
    }
    for j in 0..p {
        m[(p - 1, j)] = c[j];
    }
    let evals = m.eigenvalues_from_real().map_err(|e| {
        LeapError::Numerical(format!("AR/MA polynomial root computation failed: {e:?}"))
    })?;
    let mut roots = Vec::with_capacity(evals.len());
    for e in evals.iter() {
        if !e.re.is_finite() || !e.im.is_finite() {
            return Err(LeapError::Numerical(format!(
                "AR/MA polynomial root is non-finite: ({}, {})",
                e.re, e.im
            )));
        }
        let mag = e.re * e.re + e.im * e.im;
        // A zero companion eigenvalue corresponds to a root at infinity, so
        // there is no finite reciprocal root to report.
        if mag > 1e-12 {
            roots.push((e.re / mag, -e.im / mag));
        }
    }
    Ok(roots)
}

/// Yule-Walker initialization of phi (OLS fallback).
fn init_phi(w: &[f64], p: usize) -> Vec<f64> {
    if p == 0 {
        return Vec::new();
    }
    let n = w.len();
    if n <= p + 1 {
        return vec![0.0; p];
    }
    let mean = w.iter().sum::<f64>() / n as f64;
    let mut gamma = vec![0.0; p]; // gamma[k-1] = lag-k autocovariance
    let mut var = 0.0;
    for &v in w {
        let dv = v - mean;
        var += dv * dv;
    }
    var /= n as f64;
    for i in 0..n {
        let v = w[i] - mean;
        for k in 1..=p {
            if i >= k {
                gamma[k - 1] += v * (w[i - k] - mean);
            }
        }
    }
    for g in gamma.iter_mut() {
        *g /= n as f64;
    }
    let mut mat = vec![vec![0.0; p]; p];
    for i in 0..p {
        for j in 0..p {
            let k = (i as i64 - j as i64).unsigned_abs() as usize;
            mat[i][j] = if k == 0 { var } else { gamma[k - 1] };
        }
    }
    match solve_dense(&mat, &gamma) {
        Some(sol) => sol.iter().map(|&x| x.max(-2.0).min(2.0)).collect(),
        None => init_phi_ols(w, p),
    }
}

/// OLS initialization with faer Householder QR.
fn init_phi_ols(w: &[f64], p: usize) -> Vec<f64> {
    let n = w.len();
    if n <= p + 1 {
        return vec![0.0; p];
    }
    let mean = w.iter().sum::<f64>() / n as f64;
    let m_rows = n - p;
    let mut design = vec![vec![0.0; p]; m_rows];
    let mut y = vec![0.0; m_rows];
    for i in p..n {
        for j in 0..p {
            design[i - p][j] = w[i - (j + 1)] - mean;
        }
        y[i - p] = w[i] - mean;
    }
    let blocksize = qr_factor::recommended_blocksize::<f64>(m_rows, p);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(m_rows, p, blocksize, Par::Seq, Default::default()),
        householder::apply_block_householder_sequence_transpose_on_the_left_in_place_scratch::<f64>(
            m_rows,
            blocksize,
            1,
        ),
    ]));
    let mut stack = MemStack::new(&mut mem);
    let mut qr = Mat::from_fn(m_rows, p, |i, j| design[i][j]);
    let mut h_factor = Mat::zeros(blocksize, p);
    qr_factor::qr_in_place(
        qr.as_mut(),
        h_factor.as_mut(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    );
    let mut rhs = Mat::from_fn(m_rows, 1, |i, _| y[i]);
    householder::apply_block_householder_sequence_transpose_on_the_left_in_place_with_conj(
        qr.as_ref(),
        h_factor.as_ref(),
        Conj::Yes,
        rhs.as_mut(),
        Par::Seq,
        stack.rb_mut(),
    );
    rhs.truncate(p, 1);
    triangular_solve::solve_upper_triangular_in_place(
        qr.as_ref().split_at_row(p).0,
        rhs.as_mut(),
        Par::Seq,
    );
    (0..p).map(|i| rhs[(i, 0)].max(-10.0).min(10.0)).collect()
}

/// Innovations of `w` under (phi, theta) with zero initial conditions.
fn innovate(w: &[f64], phi: &[f64], theta: &[f64]) -> Vec<f64> {
    let n = w.len();
    let mut e = vec![0.0; n];
    for t in 0..n {
        let mut pred = 0.0;
        for i in 1..=phi.len() {
            if t >= i {
                pred += phi[i - 1] * w[t - i];
            }
        }
        for j in 1..=theta.len() {
            if t >= j {
                pred += theta[j - 1] * e[t - j];
            }
        }
        e[t] = w[t] - pred;
    }
    e
}

/// Innovation sum of squares for a (phi, theta) hypothesis.
fn ssr(w: &[f64], phi: &[f64], theta: &[f64]) -> f64 {
    innovate(w, phi, theta).iter().map(|&x| x * x).sum()
}

/// Nelder-Mead simplex optimization (objective returns NaN/Inf => treated as
/// worst).
fn nelder_mead(x0: &[f64], f: impl Fn(&[f64]) -> f64, tol: f64, max_iter: usize) -> Vec<f64> {
    let dim = x0.len();
    if dim == 0 {
        return x0.to_vec();
    }
    let step0 = 0.05;
    let mut pts: Vec<Vec<f64>> = Vec::with_capacity(dim + 1);
    pts.push(x0.to_vec());
    for i in 0..dim {
        let mut p = x0.to_vec();
        p[i] += step0;
        pts.push(p);
    }
    let (alpha, gamma, rho, sigma) = (1.0, 2.0, 0.5, 0.5);
    for _ in 0..max_iter {
        let mut vals: Vec<(f64, usize)> = pts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let v = f(p);
                (if v.is_finite() { v } else { f64::MAX / 2.0 }, i)
            })
            .collect();
        vals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let f_min = vals[0].0;
        let f_max = vals[dim].0;
        if (f_max - f_min).abs() < tol {
            break;
        }
        let mut centroid = vec![0.0; dim];
        for j in 0..dim {
            let p = &pts[vals[j].1];
            for k in 0..dim {
                centroid[k] += p[k];
            }
        }
        for k in 0..dim {
            centroid[k] /= dim as f64;
        }
        let worst_idx = vals[dim].1;
        // reflect
        let mut refl = vec![0.0; dim];
        for k in 0..dim {
            refl[k] = centroid[k] + alpha * (centroid[k] - pts[worst_idx][k]);
        }
        let f_refl_raw = f(&refl);
        let f_refl = if f_refl_raw.is_finite() { f_refl_raw } else { f64::MAX / 2.0 };
        if f_refl < f_min {
            // expand
            let mut exp = vec![0.0; dim];
            for k in 0..dim {
                exp[k] = centroid[k] + gamma * (centroid[k] - pts[worst_idx][k]);
            }
            let f_exp_raw = f(&exp);
            let f_exp = if f_exp_raw.is_finite() { f_exp_raw } else { f64::MAX / 2.0 };
            if f_exp < f_refl {
                pts[worst_idx] = exp;
            } else {
                pts[worst_idx] = refl;
            }
        } else if f_refl < vals[dim - 1].0 {
            pts[worst_idx] = refl;
        } else {
            // contraction (inside or outside)
            let mut con = vec![0.0; dim];
            if f_refl_raw.is_finite() && f_refl < f_min {
                for k in 0..dim {
                    con[k] = centroid[k] + rho * (centroid[k] - pts[worst_idx][k]);
                }
            } else {
                for k in 0..dim {
                    con[k] = pts[worst_idx][k] + rho * (centroid[k] - pts[worst_idx][k]);
                }
            }
            let f_con_raw = f(&con);
            let f_con = if f_con_raw.is_finite() { f_con_raw } else { f64::MAX / 2.0 };
            if f_con < vals[dim].0 {
                pts[worst_idx] = con;
            } else {
                // shrink toward best
                let best = pts[vals[0].1].clone();
                for j in 1..=dim {
                    let idx = vals[j].1;
                    for k in 0..dim {
                        pts[idx][k] = best[k] + sigma * (pts[idx][k] - best[k]);
                    }
                }
            }
        }
    }
    // return the best point (including the original)
    let mut best = x0.to_vec();
    let v = f(&best);
    let mut best_val = if v.is_finite() { v } else { f64::MAX / 2.0 };
    for p in &pts[1..] {
        let v = f(p);
        let v = if v.is_finite() { v } else { f64::MAX / 2.0 };
        if v < best_val {
            best_val = v;
            best = p.clone();
        }
    }
    best
}

/// psi-weights for the MA(infinity) representation.
fn psi_weights(phi: &[f64], theta: &[f64], jmax: usize) -> Vec<f64> {
    let mut psi = vec![0.0; jmax + 1];
    psi[0] = 1.0;
    for j in 1..=jmax {
        let mut acc = 0.0;
        for i in 1..=phi.len().min(j) {
            acc += phi[i - 1] * psi[j - i];
        }
        if j <= theta.len() {
            acc += theta[j - 1];
        }
        psi[j] = acc;
    }
    psi
}

/// Fit ARIMA(p, d, q) to `y` (original scale).
pub fn fit_arima(
    y: &[f64],
    spec: &ArimaSpec,
    token: &CancelToken,
) -> Result<ArimaResult, LeapError> {
    token.check()?;
    if y.len() < spec.d + 3 {
        return Err(LeapError::InsufficientData(format!(
            "need at least {} points for d={}, got {}",
            spec.d + 3,
            spec.d,
            y.len()
        )));
    }
    for &v in y {
        if !v.is_finite() {
            return Err(LeapError::InvalidInput("series contains non-finite value".to_string()));
        }
    }
    let mean = y.iter().sum::<f64>() / y.len() as f64;
    let z: Vec<f64> = y.iter().map(|&v| v - mean).collect();

    let mut levels: Vec<Vec<f64>> = Vec::with_capacity(spec.d + 1);
    levels.push(z.clone());
    for k in 0..spec.d {
        levels.push(diff_series(&levels[k], 1)?);
    }
    let w = levels[spec.d].clone();
    let n = w.len();
    if n < spec.p + 2 {
        return Err(LeapError::InsufficientData(format!(
            "need at least {} differenced points, got {n}",
            spec.p + 2
        )));
    }

    let anchors: Vec<f64> = levels.iter().map(|lvl| lvl[lvl.len() - 1]).collect();

    let p = spec.p;
    let q = spec.q;
    let phi_init = init_phi(&w, p);

    let mut x0 = Vec::with_capacity(p + q);
    x0.extend_from_slice(&phi_init);
    x0.extend(std::iter::repeat_n(0.0, q));

    let objective = |params: &[f64]| -> f64 {
        let phi = &params[0..p];
        let theta = &params[p..p + q];
        let s = ssr(&w, phi, theta);
        if !s.is_finite() || s <= 0.0 {
            return f64::MAX / 4.0;
        }
        (s / n as f64).ln()
    };

    let result = if p + q > 0 {
        nelder_mead(&x0, objective, 1e-10, 600)
    } else {
        x0.clone()
    };

    let phi: Vec<f64> = result[0..p].to_vec();
    let theta: Vec<f64> = result[p..p + q].to_vec();

    token.check()?;

    let e = innovate(&w, &phi, &theta);
    let rss: f64 = e.iter().map(|&x| x * x).sum();
    let sigma2 = (rss / n as f64).max(1e-12);
    let nll = 0.5 * (n as f64 * (2.0 * std::f64::consts::PI).ln() + n as f64 * sigma2.ln() + rss / sigma2);
    let log_likelihood = -nll;

    let k = p + q + 1;
    let aic = 2.0 * k as f64 - 2.0 * log_likelihood;
    let denom = n as i64 - k as i64 - 1;
    let aicc = if denom > 0 {
        aic + 2.0 * k as f64 * (k as f64 + 1.0) / denom as f64
    } else {
        f64::NAN
    };
    let bic = -2.0 * log_likelihood + k as f64 * (n as f64).ln();

    // AR stationarity: roots of 1 - sum phi_i z^i outside unit circle
    let ar_roots = ar_poly_roots(&phi)?;
    let ar_stationary = ar_roots.iter().all(|&(re, im)| (re * re + im * im) > 1.0 + 1e-9);

    // MA invertibility: roots of 1 + sum theta_j z^j outside unit circle
    //   = roots of 1 - sum (-theta_j) z^j
    let ma_neg: Vec<f64> = theta.iter().map(|&t| -t).collect();
    let ma_roots = ar_poly_roots(&ma_neg)?;
    let ma_invertible = ma_roots.iter().all(|&(re, im)| (re * re + im * im) > 1.0 + 1e-9);

    Ok(ArimaResult {
        phi,
        theta,
        sigma2,
        mean,
        n_used: n,
        log_likelihood,
        aic,
        aicc,
        bic,
        k,
        ar_stationary,
        ma_invertible,
        ar_roots,
        ma_roots,
        residuals: e,
        d: spec.d,
        anchors,
    })
}

/// Exact h-step ahead forecasts on the original scale with 80% / 95%
/// prediction intervals.
pub fn forecast(
    result: &ArimaResult,
    horizon: usize,
    token: &CancelToken,
) -> Result<Vec<ForecastPoint>, LeapError> {
    token.check()?;
    if horizon == 0 {
        return Ok(Vec::new());
    }
    let m = result.n_used;
    if m == 0 {
        return Err(LeapError::InsufficientData("no residuals available".to_string()));
    }
    let phi = &result.phi;
    let theta = &result.theta;
    let sigma2 = result.sigma2;
    let eps = &result.residuals;
    let d = result.d;

    // Psi-weights are needed for indices 1..=m+horizon-1 by the finite-history
    // point forecasts, and for 0..=horizon-1 by the forecast-error covariance.
    // Compute exactly that range instead of silently truncating it: dropping
    // high-index weights understates forecast variances and intervals.
    let jmax = m.saturating_add(horizon).saturating_sub(1);
    let psi = psi_weights(phi, theta, jmax);

    // Deepest-level (level d) forecasts: w_{T+h} = sum_{i=h}^{m+h-1} psi_i eps_{T+h-i}
    let mut w_mean = vec![0.0; horizon];
    let mut w_cov = vec![vec![0.0; horizon]; horizon];
    for (h_idx, w_mean_h) in w_mean.iter_mut().enumerate() {
        let h = h_idx + 1;
        token.check()?;
        let mut pred = 0.0;
        let upper = m.saturating_add(h).saturating_sub(1);
        for i in h..=upper {
            let idx = m + h - i - 1; // residual index (0-based)
            if idx < m {
                pred += psi[i] * eps[idx];
            }
        }
        *w_mean_h = pred;
        let mut v = 0.0;
        for i in 0..h.min(psi.len()) {
            v += psi[i] * psi[i];
        }
        w_cov[h_idx][h_idx] = sigma2 * v;
    }
    for i in 0..horizon {
        for j in 0..horizon {
            if i == j {
                continue;
            }
            let lo = i.min(j);
            let hi = i.max(j);
            let delta = hi - lo;
            let mut c = 0.0;
            for k in 0..=lo {
                let j2 = k + delta;
                if j2 < psi.len() {
                    c += psi[k] * psi[j2];
                }
            }
            w_cov[i][j] = sigma2 * c;
        }
    }

    // Integrate upward d levels (level d -> 0)
    let mut level_mean = w_mean;
    let mut level_cov = w_cov;
    for level in (0..d).rev() {
        let anchor = result.anchors[level];
        let mut new_mean = vec![0.0; horizon];
        let mut new_cov = vec![vec![0.0; horizon]; horizon];
        for h in 0..horizon {
            let mut s = anchor;
            for i in 0..=h {
                s += level_mean[i];
            }
            new_mean[h] = s;
            for j in 0..horizon {
                let mut c = 0.0;
                for a in 0..=h {
                    for b in 0..=j {
                        c += level_cov[a][b];
                    }
                }
                new_cov[h][j] = c;
            }
        }
        level_mean = new_mean;
        level_cov = new_cov;
    }

    let normal = Normal::new(0.0, 1.0).unwrap();
    let z80 = normal.inverse_cdf(0.90);
    let z95 = normal.inverse_cdf(0.975);

    let mut out = Vec::with_capacity(horizon);
    for h in 0..horizon {
        let mean = result.mean + level_mean[h];
        let var = level_cov[h][h].max(0.0);
        let sd = var.sqrt();
        out.push(ForecastPoint {
            h: h + 1,
            mean,
            variance: var,
            lo80: mean - z80 * sd,
            hi80: mean + z80 * sd,
            lo95: mean - z95 * sd,
            hi95: mean + z95 * sd,
        });
    }
    Ok(out)
}

// -----------------------------------------------------------------------------
// Tests
// -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic LCG + Box-Muller Gaussian RNG.
    struct LcgRng(u64);
    impl LcgRng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11
        }
        fn next_f64(&mut self) -> f64 {
            (self.next_u64() as f64 / (1u64 << 53) as f64).clamp(1e-12, 1.0 - 1e-12)
        }
        fn next_normal(&mut self) -> f64 {
            let u1 = self.next_f64();
            let u2 = self.next_f64();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
    }

    fn gen_ar1(phi: f64, n: usize, seed: u64) -> Vec<f64> {
        let mut rng = LcgRng::new(seed);
        let mut out = Vec::with_capacity(n);
        let mut x = rng.next_normal();
        for _ in 0..n {
            x = phi * x + rng.next_normal();
            out.push(x);
        }
        out
    }

    fn gen_ma1(theta: f64, n: usize, seed: u64) -> Vec<f64> {
        let mut rng = LcgRng::new(seed);
        let mut out = Vec::with_capacity(n);
        let mut e_prev = rng.next_normal();
        for _ in 0..n {
            let e = rng.next_normal();
            out.push(e + theta * e_prev);
            e_prev = e;
        }
        out
    }

    fn gen_arima_1_1_1(phi: f64, theta: f64, n: usize, seed: u64) -> Vec<f64> {
        let mut rng = LcgRng::new(seed);
        let mut out = Vec::with_capacity(n);
        let (mut y_prev, mut w_prev, mut e_prev) = (0.0, 0.0, 0.0);
        for _ in 0..n {
            let e = rng.next_normal();
            let w_new = phi * w_prev + e + theta * e_prev;
            let y_new = y_prev + w_new;
            out.push(y_new);
            y_prev = y_new;
            w_prev = w_new;
            e_prev = e;
        }
        out
    }

    #[test]
    fn diff_series_is_exact() {
        let y: Vec<f64> = (0..8).map(|i| (i as f64 * 0.7).sin()).collect();
        let d1 = diff_series(&y, 1).unwrap();
        assert_eq!(d1.len(), 7);
        for i in 0..7 {
            assert!((d1[i] - (y[i + 1] - y[i])).abs() < 1e-12);
        }
        let d2 = diff_series(&y, 2).unwrap();
        assert_eq!(d2.len(), 6);
        for i in 0..6 {
            assert!((d2[i] - (d1[i + 1] - d1[i])).abs() < 1e-12);
        }
    }

    #[test]
    fn integrate_series_undoes_differencing() {
        // d=1: level-0 forecast = anchor + cumsum(w)
        let anchors = vec![0.5];
        let w: Vec<f64> = vec![0.1, 0.2, 0.3, 0.4];
        let out = integrate_series(&w, &anchors).unwrap();
        let mut total = 0.5;
        for (i, &v) in out.iter().enumerate() {
            total += w[i];
            assert!((v - total).abs() < 1e-12);
        }
        // d=2: anchors[0] = level-0 anchor, anchors[1] = level-1 anchor
        let anchors2 = vec![0.5, 0.3];
        let out2 = integrate_series(&w, &anchors2).unwrap();
        // level 1 integrated first: l1[i] = 0.3 + cumsum(w)[i]
        let mut total = 0.3;
        let mut l1 = Vec::new();
        for &v in &w {
            total += v;
            l1.push(total);
        }
        // level 0: out2[i] = 0.5 + cumsum(l1)[i]
        let mut total = 0.5;
        for i in 0..w.len() {
            total += l1[i];
            assert!((out2[i] - total).abs() < 1e-12);
        }
    }

    #[test]
    fn arima_spec_bounds_enforced() {
        assert!(ArimaSpec::new(5, 0, 0).is_err());
        assert!(ArimaSpec::new(0, 3, 0).is_err());
        assert!(ArimaSpec::new(0, 0, 5).is_err());
        assert!(ArimaSpec::new(4, 2, 4).is_ok());
    }

    #[test]
    fn recovers_ar1() {
        let y = gen_ar1(0.7, 400, 42);
        let spec = ArimaSpec::new(1, 0, 0).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        assert!((r.phi[0] - 0.7).abs() < 0.1, "phi={:?}", r.phi);
        assert!(r.ar_stationary);
        assert!(r.log_likelihood.is_finite());
        assert!(r.aic.is_finite());
    }

    #[test]
    fn recovers_ma1() {
        let y = gen_ma1(0.5, 400, 7);
        let spec = ArimaSpec::new(0, 0, 1).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        assert!((r.theta[0] - 0.5).abs() < 0.15, "theta={:?}", r.theta);
        assert!(r.ma_invertible);
    }

    #[test]
    fn recovers_arima_1_1_1() {
        let y = gen_arima_1_1_1(0.5, 0.4, 400, 11);
        let spec = ArimaSpec::new(1, 1, 1).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        assert!((r.phi[0] - 0.5).abs() < 0.2, "phi={:?}", r.phi);
        assert!((r.theta[0] - 0.4).abs() < 0.2, "theta={:?}", r.theta);
        assert!(r.ar_stationary);
    }

    #[test]
    fn ar_poly_roots_propagates_eigen_failure() {
        // Non-finite companion entries make faer's EVD return NoConvergence.
        // The old wrapper silently produced an empty root set, which made the
        // stationarity / invertibility `all(...)` checks vacuously true.
        assert!(ar_poly_roots(&[f64::NAN]).is_err());
        assert!(ar_poly_roots(&[f64::INFINITY]).is_err());
    }

    #[test]
    fn stationarity_check_flags_nonstationary() {
        let y = gen_ar1(0.9, 300, 3);
        let spec = ArimaSpec::new(1, 0, 0).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        assert!(r.ar_stationary);
        let roots = ar_poly_roots(&[1.2]).unwrap();
        assert!(!roots.iter().all(|&(re, im)| re * re + im * im > 1.0 + 1e-9));
    }

    #[test]
    fn forecasts_have_increasing_width() {
        let y = gen_ar1(0.7, 200, 99);
        let spec = ArimaSpec::new(1, 0, 0).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        let fc = forecast(&r, 10, &CancelToken::new()).unwrap();
        assert_eq!(fc.len(), 10);
        for h in 0..9 {
            let width_h = fc[h].hi95 - fc[h].lo95;
            let width_h1 = fc[h + 1].hi95 - fc[h + 1].lo95;
            assert!(width_h1 >= width_h, "widths should increase: h={h}");
        }
        for f in &fc {
            assert!(f.hi95 - f.lo95 >= f.hi80 - f.lo80 - 1e-9);
            assert!(f.hi80 >= f.lo80);
        }
    }

    #[test]
    fn forecast_variance_grows_with_horizon() {
        let y = gen_ar1(0.5, 300, 77);
        let spec = ArimaSpec::new(1, 0, 0).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        let fc = forecast(&r, 15, &CancelToken::new()).unwrap();
        assert!(fc[0].variance > 0.0);
        assert!(fc[14].variance > fc[0].variance);
    }

    #[test]
    fn forecast_variance_grows_for_d1() {
        // For d >= 1 the original-scale forecast variance must incorporate
        // cross-covariances of the deepest level; in particular it must be
        // larger than the diagonal-only lower bound and increase with horizon.
        let y = gen_arima_1_1_1(0.5, 0.4, 250, 17);
        let spec = ArimaSpec::new(1, 1, 1).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        let horizon = 10;
        let fc = forecast(&r, horizon, &CancelToken::new()).unwrap();
        assert_eq!(fc.len(), horizon);
        for h in 0..horizon - 1 {
            assert!(
                fc[h + 1].variance > fc[h].variance,
                "variance must grow with horizon: h={} var={} -> h={} var={}",
                h,
                fc[h].variance,
                h + 1,
                fc[h + 1].variance
            );
        }
        // h=1 variance must be at least the deepest-level 1-step variance (the
        // integrated level-0 variance is a sum that adds extra terms).
        let w1_diag = r.sigma2 * 1.0; // psi[0]^2 = 1 for h=1
        assert!(fc[0].variance >= w1_diag * 0.9);
    }

    #[test]
    fn long_history_forecast_uses_all_psi_weights() {
        // m + horizon - 1 > 2000 used to be truncated. With a unit AR root
        // every psi weight is 1, so dropping any past residual term changes
        // the point forecast by exactly the number of dropped terms.
        let m = 2001;
        let r = ArimaResult {
            phi: vec![1.0],
            theta: Vec::new(),
            sigma2: 1.0,
            mean: 0.0,
            n_used: m,
            log_likelihood: 0.0,
            aic: 0.0,
            aicc: 0.0,
            bic: 0.0,
            k: 1,
            ar_stationary: false,
            ma_invertible: true,
            ar_roots: vec![(1.0, 0.0)],
            ma_roots: Vec::new(),
            residuals: vec![1.0; m],
            d: 0,
            anchors: vec![0.0],
        };
        let fc = forecast(&r, 2, &CancelToken::new()).unwrap();
        assert!((fc[0].mean - m as f64).abs() < 1e-9, "h=1 mean={}", fc[0].mean);
        assert!((fc[1].mean - m as f64).abs() < 1e-9, "h=2 mean={}", fc[1].mean);
    }

    #[test]
    fn aic_prefers_ar_to_white_noise() {
        let y = gen_ar1(0.7, 200, 55);
        let spec0 = ArimaSpec::new(0, 0, 0).unwrap();
        let spec1 = ArimaSpec::new(1, 0, 0).unwrap();
        let r0 = fit_arima(&y, &spec0, &CancelToken::new()).unwrap();
        let r1 = fit_arima(&y, &spec1, &CancelToken::new()).unwrap();
        assert!(r1.aic < r0.aic);
    }

    #[test]
    fn forecast_intervals_are_symmetric() {
        let y = gen_arima_1_1_1(0.5, 0.4, 250, 5);
        let spec = ArimaSpec::new(1, 1, 1).unwrap();
        let r = fit_arima(&y, &spec, &CancelToken::new()).unwrap();
        let fc = forecast(&r, 8, &CancelToken::new()).unwrap();
        for f in &fc {
            assert!((f.hi95 - f.mean - (f.mean - f.lo95)).abs() < 1e-6);
            assert!(f.hi95 >= f.hi80 && f.lo80 >= f.lo95);
        }
    }
}
