//! Iteratively reweighted least squares (IRLS) Generalized Linear Models.
//!
//! Supports:
//! - Binomial family with canonical logit link (binary 0/1 response) — logistic
//!   regression.
//! - Poisson family with canonical log link (count response, integer >= 0).
//!
//! Algorithms: per-iteration weighted least squares solved via faer
//! Householder QR of the `sqrt(w)`-scaled design (rank-checked); Fisher
//! information from the same factorization; Wald statistics with two-tailed
//! p-values from statrs' `Normal`. No pseudoinverse: rank deficiency is a
//! structured error, never a silent pseudoinverse.
//!
//! Conventions:
//! - Rows are eligible only when they pass the selection mask and every entry
//!   in y and x is finite; all other rows are excluded and counted.
//! - Binomial responses must be exactly 0 or 1; Poisson responses must be
//!   finite, non-negative, integer-valued counts.
//! - Separation (|eta| saturating the link) or exceeding `max_iter` without
//!   convergence is a structured error; results are never silently NaN.
//! - Coefficients are reported on the original (unscaled) predictors.

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::triangular_inverse;
use faer::reborrow::*;
use faer::{Mat, Par};
use statrs::distribution::{ContinuousCDF, Normal};
use statrs::function::gamma::ln_gamma;

use leap_core::{CancelToken, LeapError};

/// Supported families (canonical links fixed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Binomial with canonical logit link. Binary 0/1 response.
    Binomial,
    /// Poisson with canonical log link. Integer count response >= 0.
    Poisson,
}

/// Specification of a GLM fit.
#[derive(Debug, Clone)]
pub struct GlmSpec<'a> {
    /// Response values (length `n`).
    pub y: &'a [f64],
    /// Design rows: `x[i]` has `p >= 1` predictor values (length `n`).
    pub x: &'a [Vec<f64>],
    /// Optional row mask: `selection[i] == true` marks eligible rows.
    /// `None` means every row is eligible.
    pub selection: Option<&'a [bool]>,
    /// Include an intercept column.
    pub intercept: bool,
    /// Family.
    pub family: Family,
    /// Optional names for the raw predictors (defaults to `x1..xp`).
    pub x_names: Option<&'a [String]>,
    /// Maximum IRLS iterations.
    pub max_iter: usize,
    /// Convergence tolerance on the maximum absolute coefficient step.
    pub tol: f64,
}

/// One fitted coefficient line.
#[derive(Debug, Clone, PartialEq)]
pub struct Coefficient {
    pub name: String,
    pub estimate: f64,
    pub std_error: f64,
    pub z_stat: f64,
    pub p_value: f64,
    /// 95% confidence interval.
    pub ci_low: f64,
    pub ci_high: f64,
    /// Odds ratio (binomial) or rate ratio (Poisson): `exp(estimate)`.
    pub ratio: f64,
}

/// Result of a GLM fit on the eligible subset.
#[derive(Debug, Clone, PartialEq)]
pub struct GlmResult {
    pub family: Family,
    pub n_used: usize,
    pub n_excluded_missing: usize,
    pub n_excluded_unselected: usize,
    pub converged: bool,
    pub iterations: usize,
    /// Number of parameters (including intercept when requested).
    pub n_params: usize,
    pub coefficients: Vec<Coefficient>,
    /// Effective rank of the final (weighted) design matrix.
    pub rank: usize,
    /// Predicted probability (binomial) or mean (Poisson) per eligible row.
    pub predicted: Vec<f64>,
    /// Indices (into the original y/x arrays) of the rows `predicted` aligns with.
    pub predicted_indices: Vec<usize>,
    /// Null deviance (intercept-only model).
    pub deviance_null: f64,
    /// Residual deviance (fitted model).
    pub deviance_residual: f64,
    /// Full log-likelihood (Poisson includes the log-factorial term).
    pub log_likelihood: f64,
    /// AIC = 2k - 2 * log-likelihood.
    pub aic: f64,
    /// BIC = k * ln(n) - 2 * log-likelihood.
    pub bic: f64,
}

/// Eta magnitudes beyond this are treated as link saturation (separation).
const ETA_SATURATION: f64 = 30.0;
/// Floor on the per-row IRLS weight to avoid division by zero.
const W_FLOOR: f64 = 1e-12;
/// 95% two-sided normal quantile.
const Z_975: f64 = 1.959963984540054;

fn min_pairs<'a, T: Copy>(a: &'a [T], b: &'a [T]) -> impl Iterator<Item = (T, T)> + 'a {
    a.iter().copied().zip(b.iter().copied())
}

/// Fit a GLM per `spec`. Honors `token`; missing rows are dropped and counted.
pub fn fit_glm(spec: &GlmSpec, token: &CancelToken) -> Result<GlmResult, LeapError> {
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
    let p_raw = spec.x[0].len();
    if p_raw == 0 {
        return Err(LeapError::InvalidInput("no predictor columns".to_string()));
    }
    if let Some(names) = spec.x_names.filter(|n| n.len() != p_raw) {
        return Err(LeapError::InvalidInput(format!(
            "expected {} predictor names, got {}",
            p_raw,
            names.len()
        )));
    }
    if let Some(sel) = spec.selection.filter(|s| s.len() != n_total) {
        return Err(LeapError::InvalidInput(format!(
            "selection mask length {} does not match n {}",
            sel.len(),
            n_total
        )));
    }
    if spec.x.iter().any(|row| row.len() != p_raw) {
        return Err(LeapError::InvalidInput(
            "all design rows must have the same predictor count".to_string(),
        ));
    }
    if spec.max_iter == 0 {
        return Err(LeapError::InvalidInput("max_iter must be >= 1".to_string()));
    }
    if spec.tol <= 0.0 || !spec.tol.is_finite() {
        return Err(LeapError::InvalidInput(
            "tol must be a finite positive value".to_string(),
        ));
    }

    // Eligibility: finite y and all x, selected.
    let mut eligible = vec![false; n_total];
    let mut n_missing = 0usize;
    let mut n_unselected = 0usize;
    for (i, (&y, row)) in spec.y.iter().zip(spec.x.iter()).enumerate() {
        let finite = y.is_finite() && row.iter().all(|v| v.is_finite());
        if !finite {
            n_missing += 1;
            continue;
        }
        let selected = spec.selection.map(|s| s[i]).unwrap_or(true);
        if !selected {
            n_unselected += 1;
            continue;
        }
        eligible[i] = true;
    }

    // Per-family response validation on eligible rows.
    for (i, &y) in spec.y.iter().enumerate() {
        if !eligible[i] {
            continue;
        }
        match spec.family {
            Family::Binomial => {
                if y != 0.0 && y != 1.0 {
                    return Err(LeapError::InvalidInput(format!(
                        "binomial response at row {i} must be 0 or 1, got {y}"
                    )));
                }
            }
            Family::Poisson => {
                if y < 0.0 {
                    return Err(LeapError::InvalidInput(format!(
                        "poisson response at row {i} must be >= 0, got {y}"
                    )));
                }
                if (y - y.round()).abs() > 1e-8 {
                    return Err(LeapError::InvalidInput(format!(
                        "poisson response at row {i} must be an integer count, got {y}"
                    )));
                }
            }
        }
    }

    let eligible_idx: Vec<usize> = (0..n_total).filter(|&i| eligible[i]).collect();
    let n_used = eligible_idx.len();

    let p = p_raw + if spec.intercept { 1 } else { 0 };
    if n_used <= p {
        return Err(LeapError::InsufficientData(format!(
            "only {} eligible row(s) for {} parameter(s) (with intercept {})",
            n_used, p, spec.intercept
        )));
    }

    // Eligible design matrix, with intercept column first.
    let mut design: Vec<Vec<f64>> = Vec::with_capacity(n_used);
    for &i in &eligible_idx {
        let mut row = Vec::with_capacity(p);
        if spec.intercept {
            row.push(1.0);
        }
        row.extend_from_slice(&spec.x[i]);
        design.push(row);
    }
    let y: Vec<f64> = eligible_idx.iter().map(|&i| spec.y[i]).collect();
    let m = n_used;

    // Newton / IRLS loop.
    let mut beta = vec![0.0f64; p];

    let mut iterations = 0usize;
    let mut converged = false;
    let mut final_mu = Vec::new();
    let mut final_loglik = 0.0f64;

    for iter in 1..=spec.max_iter {
        token.check()?;
        iterations = iter;

        // Fitted values and working weights at the current beta.
        let mut mu = Vec::with_capacity(m);
        let mut w = Vec::with_capacity(m);
        for r in 0..m {
            let eta: f64 = min_pairs(&design[r], &beta).map(|(a, b)| a * b).sum();
            if eta.abs() > ETA_SATURATION {
                return Err(LeapError::ConvergenceFailure(format!(
                    "separation detected (eta = {eta:.2} at row index {})",
                    eligible_idx[r]
                )));
            }
            let mu_val = inv_link(spec.family, eta)?;
            if mu_val.is_nan() || !mu_val.is_finite() {
                return Err(LeapError::Numerical(
                    "non-finite fitted value during IRLS".to_string(),
                ));
            }
            mu.push(mu_val);
            w.push(weight(spec.family, mu_val));
        }

        // Gradient X' (y - mu).
        let mut grad = vec![0.0f64; p];
        for r in 0..m {
            let res = y[r] - mu[r];
            for (j, &v) in design[r].iter().enumerate() {
                grad[j] += v * res;
            }
        }

        // QR of sqrt(w) * X.
        let mut scaled = vec![vec![0.0f64; p]; m];
        for r in 0..m {
            let sw = w[r].sqrt();
            for j in 0..p {
                scaled[r][j] = design[r][j] * sw;
            }
        }
        let rank = m.min(p);
        let blocksize = qr_factor::recommended_blocksize::<f64>(m, p);
        let mut mem = MemBuffer::new(StackReq::any_of(&[
            qr_factor::qr_in_place_scratch::<f64>(m, p, blocksize, Par::Seq, Default::default()),
        ]));
        let mut stack = MemStack::new(&mut mem);
        let mut qr = Mat::from_fn(m, p, |i, j| scaled[i][j]);
        let mut h_factor = Mat::zeros(blocksize, rank);
        qr_factor::qr_in_place(
            qr.as_mut(),
            h_factor.as_mut(),
            Par::Seq,
            stack.rb_mut(),
            Default::default(),
        );
        token.check()?;

        // Rank check.
        let mut diag_r = vec![0.0f64; rank];
        for i in 0..rank {
            diag_r[i] = qr[(i, i)].abs();
        }
        let s_max = diag_r.iter().copied().fold(0.0f64, f64::max);
        if s_max <= 0.0 {
            return Err(LeapError::Numerical(
                "zero-rank weighted design matrix".to_string(),
            ));
        }
        let tol_rank = f64::EPSILON * (m.max(p) as f64) * s_max;
        let eff_rank = diag_r.iter().filter(|&&d| d > tol_rank).count();
        if eff_rank < p {
            return Err(LeapError::Numerical(format!(
                "rank deficient design matrix: effective rank {} < {} parameters",
                eff_rank, p
            )));
        }

        // Solve (X' W X) delta = grad with H = R' R:
        //   H^{-1} = R^{-1} R^{-T}, so delta = R^{-1} (R^{-T} grad).
        let mut r_upper = Mat::zeros(rank, rank);
        for i in 0..rank {
            for j in 0..rank {
                r_upper[(i, j)] = qr[(i, j)];
            }
        }
        let mut r_inv = Mat::zeros(rank, rank);
        triangular_inverse::invert_upper_triangular(
            r_inv.as_mut(),
            r_upper.as_ref().split_at_row(rank).0,
            Par::Seq,
        );
        // u = R^{-T} grad (u_i = sum_{j<=i} r_inv[j][i] * grad[j])
        let mut u = vec![0.0f64; rank];
        for i in 0..rank {
            let mut acc = 0.0;
            for j in 0..=i {
                acc += r_inv[(j, i)] * grad[j];
            }
            u[i] = acc;
        }
        // delta = R^{-1} u (delta_i = sum_{j>=i} r_inv[i][j] * u[j])
        let mut max_step = 0.0f64;
        let mut delta = vec![0.0f64; p];
        for i in 0..p {
            let mut acc = 0.0;
            for j in i..rank {
                acc += r_inv[(i, j)] * u[j];
            }
            delta[i] = if i < rank { acc } else { 0.0 };
            if !delta[i].is_finite() {
                return Err(LeapError::Numerical(
                    "non-finite Newton step (possibly rank-deficient design)".to_string(),
                ));
            }
            max_step = max_step.max(delta[i].abs());
        }

        for (j, &d) in delta.iter().enumerate() {
            beta[j] += d;
        }

        if beta.iter().any(|v| !v.is_finite()) {
            return Err(LeapError::Numerical(
                "non-finite coefficients during IRLS".to_string(),
            ));
        }

        if max_step < spec.tol {
            converged = true;
            break;
        }
    }

    if !converged {
        return Err(LeapError::ConvergenceFailure(format!(
            "IRLS did not converge after {iterations} iterations (max coefficient step >= tol)"
        )));
    }

    // Final fitted values and log-likelihood at the final beta.
    for r in 0..m {
        let eta: f64 = min_pairs(&design[r], &beta).map(|(a, b)| a * b).sum();
        let mv = inv_link(spec.family, eta)?;
        final_mu.push(mv);
        final_loglik += row_loglik(spec.family, y[r], mv);
    }

    // Covariance: H^{-1} = R^{-1} R^{-T} at final weights via QR of sqrt(w) X.
    let mut w_final = Vec::with_capacity(m);
    for &mv in &final_mu {
        w_final.push(weight(spec.family, mv));
    }
    let mut scaled = vec![vec![0.0f64; p]; m];
    for r in 0..m {
        let sw = w_final[r].sqrt();
        for j in 0..p {
            scaled[r][j] = design[r][j] * sw;
        }
    }
    let rank = m.min(p);
    let blocksize = qr_factor::recommended_blocksize::<f64>(m, p);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(m, p, blocksize, Par::Seq, Default::default()),
    ]));
    let mut stack = MemStack::new(&mut mem);
    let mut qr = Mat::from_fn(m, p, |i, j| scaled[i][j]);
    let mut h_factor = Mat::zeros(blocksize, rank);
    qr_factor::qr_in_place(
        qr.as_mut(),
        h_factor.as_mut(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    );
    token.check()?;
    let mut diag_r = vec![0.0f64; rank];
    for i in 0..rank {
        diag_r[i] = qr[(i, i)].abs();
    }
    let s_max = diag_r.iter().copied().fold(0.0f64, f64::max);
    if s_max <= 0.0 {
        return Err(LeapError::Numerical(
            "zero-rank final weighted design matrix".to_string(),
        ));
    }
    let tol_rank = f64::EPSILON * (m.max(p) as f64) * s_max;
    let eff_rank = diag_r.iter().filter(|&&d| d > tol_rank).count();
    if eff_rank < p {
        return Err(LeapError::Numerical(format!(
            "rank deficient design matrix: effective rank {} < {} parameters",
            eff_rank, p
        )));
    }

    let mut r_upper = Mat::zeros(rank, rank);
    for i in 0..rank {
        for j in 0..rank {
            r_upper[(i, j)] = qr[(i, j)];
        }
    }
    let mut r_inv = Mat::zeros(rank, rank);
    triangular_inverse::invert_upper_triangular(
        r_inv.as_mut(),
        r_upper.as_ref().split_at_row(rank).0,
        Par::Seq,
    );
    let mut cov = vec![vec![0.0f64; p]; p];
    for j in 0..p {
        for k in 0..p {
            let mut acc = 0.0;
            for i in j.max(k)..p {
                acc += r_inv[(j, i)] * r_inv[(k, i)];
            }
            cov[j][k] = acc;
        }
    }
    let se: Vec<f64> = (0..p).map(|j| cov[j][j].max(0.0).sqrt()).collect();

    // Wald statistics and p-values.
    let normal = Normal::new(0.0, 1.0)
        .map_err(|e| LeapError::Numerical(format!("Normal distribution: {e}")))?;

    let predictor_names: Vec<String> = spec
        .x_names
        .map(|s| s.to_vec())
        .unwrap_or_else(|| (1..=p_raw).map(|j| format!("x{j}")).collect());
    let mut full_names = Vec::with_capacity(p);
    if spec.intercept {
        full_names.push("(Intercept)".to_string());
    }
    full_names.extend(predictor_names);

    let mut coefficients = Vec::with_capacity(p);
    for j in 0..p {
        let est = beta[j];
        let se_j = se[j];
        if !est.is_finite() || !se_j.is_finite() || se_j < 0.0 {
            return Err(LeapError::Numerical(format!(
                "non-finite coefficient statistics at parameter {}",
                full_names[j]
            )));
        }
        let (z_stat, p_value) = if se_j > 0.0 {
            let z = est / se_j;
            let p = 2.0 * normal.sf(z.abs());
            (z, p.clamp(0.0, 1.0))
        } else if est == 0.0 {
            (0.0, 1.0)
        } else {
            (f64::NAN, f64::NAN)
        };
        if z_stat.is_nan() {
            return Err(LeapError::Numerical(format!(
                "non-finite z-statistic at parameter {}",
                full_names[j]
            )));
        }
        let ci_low = est - Z_975 * se_j;
        let ci_high = est + Z_975 * se_j;
        let ratio = est.exp();
        if !ci_low.is_finite() || !ci_high.is_finite() || !ratio.is_finite() {
            return Err(LeapError::Numerical(format!(
                "non-finite confidence interval at parameter {}",
                full_names[j]
            )));
        }
        coefficients.push(Coefficient {
            name: full_names[j].clone(),
            estimate: est,
            std_error: se_j,
            z_stat,
            p_value,
            ci_low,
            ci_high,
            ratio,
        });
    }

    // Deviances (null model: shared mean, no predictors).
    let mu_bar = y.iter().sum::<f64>() / m as f64;
    let deviance_null = deviance(spec.family, &y, &vec![mu_bar; m]);
    let deviance_residual = deviance(spec.family, &y, &final_mu);

    let aic = 2.0 * p as f64 - 2.0 * final_loglik;
    let bic = (p as f64) * (m as f64).ln() - 2.0 * final_loglik;

    Ok(GlmResult {
        family: spec.family,
        n_used,
        n_excluded_missing: n_missing,
        n_excluded_unselected: n_unselected,
        converged,
        iterations,
        n_params: p,
        coefficients,
        rank: eff_rank,
        predicted: final_mu,
        predicted_indices: eligible_idx,
        deviance_null,
        deviance_residual,
        log_likelihood: final_loglik,
        aic,
        bic,
    })
}

/// Inverse canonical link: mean from linear predictor.
fn inv_link(family: Family, eta: f64) -> Result<f64, LeapError> {
    match family {
        Family::Binomial => {
            if eta >= 0.0 {
                Ok(1.0 / (1.0 + (-eta).exp()))
            } else {
                let e = eta.exp();
                Ok(e / (1.0 + e))
            }
        }
        Family::Poisson => {
            if eta.abs() > 700.0 {
                return Err(LeapError::Numerical(format!(
                    "eta = {eta} out of range for log link"
                )));
            }
            Ok(eta.exp())
        }
    }
}

/// Fisher weight per row (canonical link: d(mu)/d(eta) = variance).
fn weight(family: Family, mu: f64) -> f64 {
    match family {
        Family::Binomial => (mu * (1.0 - mu)).max(W_FLOOR),
        Family::Poisson => mu.max(W_FLOOR),
    }
}

/// Per-row log-likelihood contribution.
fn row_loglik(family: Family, y: f64, mu: f64) -> f64 {
    match family {
        Family::Binomial => {
            if y == 0.0 {
                (1.0 - mu).ln()
            } else if y == 1.0 {
                mu.ln()
            } else {
                let eta = mu.ln() - (1.0 - mu).ln();
                y * eta - (1.0 + (-eta).exp()).ln()
            }
        }
        Family::Poisson => y * mu.ln() - mu - ln_gamma(y + 1.0),
    }
}

/// Total deviance given fitted means (null model uses a shared mean).
fn deviance(family: Family, y: &[f64], mu: &[f64]) -> f64 {
    let mut total = 0.0;
    for i in 0..y.len() {
        let yi = y[i];
        let mi = mu[i].max(1e-300);
        match family {
            Family::Binomial => {
                let m_clamped = mi.clamp(1e-12, 1.0 - 1e-12);
                let first = if yi == 0.0 {
                    0.0
                } else if yi == 1.0 {
                    (yi / m_clamped).ln()
                } else {
                    yi * (yi / m_clamped).ln()
                };
                let second = if 1.0 - yi == 0.0 {
                    0.0
                } else {
                    (1.0 - yi) * ((1.0 - yi) / (1.0 - m_clamped)).ln()
                };
                total += 2.0 * (first + second);
            }
            Family::Poisson => {
                let first = if yi == 0.0 { 0.0 } else { yi * (yi / mi).ln() };
                total += 2.0 * (first - yi + mi);
            }
        }
    }
    total.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_spec<'a>(
        y: &'a [f64],
        x: &'a [Vec<f64>],
        family: Family,
    ) -> GlmSpec<'a> {
        GlmSpec {
            y,
            x,
            selection: None,
            intercept: true,
            family,
            x_names: None,
            max_iter: 100,
            tol: 1e-10,
        }
    }

    #[test]
    fn binomial_converges_and_fits() {
        let y = vec![1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0];
        let x = vec![
            vec![0.8], vec![0.2], vec![0.9], vec![-0.5], vec![-0.3], vec![0.1], vec![-0.8],
        ];
        let spec = default_spec(&y, &x, Family::Binomial);
        let token = CancelToken::new();
        let r = fit_glm(&spec, &token).expect("should converge");
        assert!(r.converged);
        assert_eq!(r.n_used, 7);
        // MLE property for canonical links with intercept: sum(mu) == sum(y)
        let sum_mu: f64 = r.predicted.iter().sum();
        assert!((sum_mu - y.iter().sum::<f64>()).abs() < 1e-6, "sum(mu)={sum_mu}");
        assert!(r.deviance_residual >= 0.0);
        assert!(r.deviance_null >= r.deviance_residual - 1e-8);
        assert!(r.log_likelihood.is_finite());
        assert!(r.aic.is_finite() && r.bic.is_finite());
        for c in &r.coefficients {
            assert!(c.estimate.is_finite() && c.std_error.is_finite());
            assert!(c.p_value >= 0.0 && c.p_value <= 1.0);
            assert!(c.ci_low <= c.estimate && c.estimate <= c.ci_high);
            assert!(c.ratio.is_finite() && c.ratio > 0.0);
        }
    }

    #[test]
    fn poisson_converges_and_fits() {
        let y = vec![1.0, 0.0, 2.0, 3.0, 1.0, 0.0, 4.0, 2.0];
        let x = vec![
            vec![0.5],
            vec![-1.0],
            vec![0.2],
            vec![2.0],
            vec![-0.5],
            vec![1.0],
            vec![0.8],
            vec![-0.2],
        ];
        let spec = default_spec(&y, &x, Family::Poisson);
        let token = CancelToken::new();
        let r = fit_glm(&spec, &token).expect("should converge");
        assert!(r.converged);
        // MLE property: sum(mu) == sum(y)
        let sum_mu: f64 = r.predicted.iter().sum();
        assert!((sum_mu - y.iter().sum::<f64>()).abs() < 1e-6, "sum(mu)={sum_mu}");
        assert!(r.predicted.iter().all(|&m| m.is_finite() && m > 0.0));
        assert!(r.deviance_residual >= 0.0);
        assert!(r.deviance_null >= r.deviance_residual - 1e-8);
        assert!(r.log_likelihood.is_finite());
        for c in &r.coefficients {
            assert!(c.ratio.is_finite() && c.ratio > 0.0);
        }
    }

    #[test]
    fn binomial_collinear_predictor_errors() {
        // Intercept + constant predictor column -> rank deficient.
        let y = vec![1.0, 0.0, 1.0, 0.0];
        let x = vec![vec![1.0], vec![1.0], vec![1.0], vec![1.0]];
        let spec = default_spec(&y, &x, Family::Binomial);
        let token = CancelToken::new();
        let err = fit_glm(&spec, &token).unwrap_err();
        assert!(format!("{err}").contains("rank deficient"), "got: {err}");
    }

    #[test]
    fn binomial_rejects_non_binary_response() {
        let y = vec![0.5, 1.0, 0.0, 1.0];
        let x = vec![vec![0.0], vec![1.0], vec![2.0], vec![3.0]];
        let spec = default_spec(&y, &x, Family::Binomial);
        let token = CancelToken::new();
        let err = fit_glm(&spec, &token).unwrap_err();
        assert!(format!("{err}").contains("binomial response"), "got: {err}");
    }

    #[test]
    fn poisson_rejects_non_integer_response() {
        let y = vec![1.5, 2.0, 3.0, 1.0];
        let x = vec![vec![0.0], vec![1.0], vec![2.0], vec![3.0]];
        let spec = default_spec(&y, &x, Family::Poisson);
        let token = CancelToken::new();
        let err = fit_glm(&spec, &token).unwrap_err();
        assert!(format!("{err}").contains("integer"), "got: {err}");
    }

    #[test]
    fn separation_is_explicit_error() {
        // Completely separated data: y=1 where x>0, y=0 where x<0.
        let y = vec![1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
        let x = vec![
            vec![3.0], vec![2.0], vec![1.5], vec![-1.0], vec![-2.0], vec![-3.0],
        ];
        let spec = default_spec(&y, &x, Family::Binomial);
        let token = CancelToken::new();
        let err = fit_glm(&spec, &token);
        assert!(err.is_err());
        let msg = format!("{}", err.unwrap_err());
        assert!(
            msg.contains("separation") || msg.contains("did not converge"),
            "got: {msg}"
        );
    }

    #[test]
    fn selection_mask_is_honored() {
        let y = vec![1.0, 0.0, 1.0, 0.0];
        let x = vec![vec![0.6], vec![0.4], vec![0.3], vec![2.0]];
        let sel = vec![true, true, true, false];
        let mut spec = default_spec(&y, &x, Family::Binomial);
        spec.selection = Some(&sel);
        let token = CancelToken::new();
        let r = fit_glm(&spec, &token).expect("converged");
        assert_eq!(r.n_used, 3);
        assert_eq!(r.n_excluded_unselected, 1);
        assert_eq!(r.predicted.len(), 3);
        assert_eq!(r.predicted_indices, vec![0, 1, 2]);
    }
}

