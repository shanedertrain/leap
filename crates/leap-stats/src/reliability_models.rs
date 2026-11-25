//! Reliability models: Cox Proportional Hazards and Accelerated Life Testing.
//!
//! - `cox_ph`: Cox PH regression with Breslow & Efron tie handling:
//!   Newton-Raphson on the partial log-likelihood, coefficients, standard
//!   errors (observed Fisher information inverse), hazard ratios with 95%
//!   confidence intervals, two-sided Wald p-values, likelihood-ratio test
//!   against the null (all-zero coefficients), Breslow baseline cumulative
//!   hazard, and the Harrell concordance C-index.
//! - `fit_alt`: Accelerated Life Testing with right-censored Weibull or
//!   Lognormal lifetime.
//!   - Arrhenius thermal model: `ln scale = b0 + b1 * (11604.52 / T_K)`,
//!     reporting activation energy `Ea` in eV (equal to `b1`).
//!   - Inverse Power Law: `ln scale = b0 - n * ln(stress)`, with `n = -b1`.
//!   Extrapolation to the use condition returns the predicted scale, B10,
//!   B50 and the acceleration factor `AF = scale_use / scale_test`.
//!
//! Conventions:
//! - Rows are eligible only when `time` is finite and positive and every
//!   covariate entry is finite; rows that fail are rejected outright (no
//!   silent selection). There is no intercept column in the Cox design.
//! - Distinct event times are tied groups. Breslow uses a single shared
//!   risk-set denominator per tie group. Efron uses the ordering-average tie
//!   approximation: for each `m = 1..=d` every size-`m` subset of the tied
//!   events is removed from the risk set with weight `1 / C(d, m)`, computed
//!   exactly by subset enumeration; tie groups with more than 16 events are
//!   rejected.
//! - The Breslow baseline cumulative hazard uses the standard increment
//!   `d_t / sum_{l in riskset(t)} exp(x_l' beta)` at each distinct event time.
//! - The concordance C-index is the concordance probability averaged over
//!   comparable pairs (event subject strictly before the other subject's
//!   time), with 0.5 credit for ties in linear predictor.
//! - ALT fits are plain maximum-likelihood on the physical parameter vector
//!   (b0, b1, log-shape) via damped Newton-Raphson with a numeric Hessian;
//!   the observed-Fisher information is inverted with faer's LDL^T inverse.

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::cholesky::ldlt::factor::{
    cholesky_in_place as ldlt_factor, cholesky_in_place_scratch as ldlt_factor_scratch,
    LdltParams, LdltRegularization,
};
use faer::linalg::cholesky::ldlt::inverse::{
    inverse as ldlt_inverse, inverse_scratch as ldlt_inverse_scratch,
};
use faer::reborrow::*;
use faer::{Mat, Par, Spec};
use statrs::distribution::{ChiSquared, ContinuousCDF, LogNormal, Normal, Weibull};

use leap_core::LeapError;

const Z_95: f64 = 1.959_963_984_540_054; // Phi^{-1}(0.975)
const K_B_EV_INV: f64 = 11_604.52; // 11604.52 = 1 / k_B [K], with k_B in eV/K
const MAX_TIE_EVENTS: usize = 16; // hard cap on tie-group size for subset enumeration

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

fn factorial(n: usize) -> f64 {
    let mut r = 1.0;
    for i in 2..=n {
        r *= i as f64;
    }
    r
}

/// Compute the observed-information inverse (faer LDL^T).
fn invert_info(info: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, LeapError> {
    let n = info.len();
    let mut a = Mat::from_fn(n, n, |i, j| info[i][j]);
    let mut mem = MemBuffer::new(ldlt_factor_scratch::<f64>(
        n,
        Par::Seq,
        Spec::<LdltParams, f64>::default(),
    ));
    let mut stack = MemStack::new(&mut mem);
    ldlt_factor(
        a.as_mut(),
        LdltRegularization::default(),
        Par::Seq,
        stack.rb_mut(),
        Spec::<LdltParams, f64>::default(),
    )
    .map_err(|e| LeapError::Numerical(format!("observed information not positive definite: {e}")))?;
    let mut out = Mat::zeros(n, n);
    let mut mem2 = MemBuffer::new(ldlt_inverse_scratch::<f64>(n, Par::Seq));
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

/// Solve a small linear system via Gaussian elimination with partial pivoting.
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

fn matvec(matrix: &[Vec<f64>], rhs: &[f64]) -> Vec<f64> {
    (0..matrix.len())
        .map(|i| (0..rhs.len()).map(|j| matrix[i][j] * rhs[j]).sum())
        .collect()
}

// ---------------------------------------------------------------------------
// Cox Proportional Hazards
// ---------------------------------------------------------------------------

/// Tie-handling method for the partial likelihood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TieHandling {
    /// All tied events share one risk-set denominator.
    Breslow,
    /// Expected log-likelihood over random orderings of the tied event set.
    Efron,
}

/// Specification of a Cox PH fit.
#[derive(Debug, Clone)]
pub struct CoxPhSpec<'a> {
    /// Event / censor times (finite, > 0).
    pub time: &'a [f64],
    /// `true` = event (failure), `false` = right-censored.
    pub event: &'a [bool],
    /// Design matrix rows (length `p >= 1` each, no intercept column).
    pub x: &'a [Vec<f64>],
    /// Tie-handling method.
    pub ties: TieHandling,
    /// Names for the raw predictors (defaults to `x1..xp`).
    pub x_names: Option<&'a [String]>,
    /// Maximum Newton-Raphson iterations (default 100).
    pub max_iter: usize,
    /// Convergence tolerance on the maximum absolute coefficient step.
    pub tol: f64,
}

/// One fitted Cox PH result.
#[derive(Debug, Clone, PartialEq)]
pub struct CoxPhResult {
    /// Coefficient estimates (length `p`).
    pub coef: Vec<f64>,
    pub std_error: Vec<f64>,
    /// Hazard ratios `exp(coef)`.
    pub hazard_ratio: Vec<f64>,
    pub hr_ci_low: Vec<f64>,
    pub hr_ci_high: Vec<f64>,
    pub wald_z: Vec<f64>,
    pub wald_p: Vec<f64>,
    /// Partial log-likelihood at the fit.
    pub log_likelihood: f64,
    /// Partial log-likelihood at the null (all-zero coefficients).
    pub null_log_likelihood: f64,
    /// Likelihood-ratio statistic `2 * (ll - null_ll)`.
    pub likelihood_ratio: f64,
    pub lr_p_value: f64,
    /// Harrell concordance C-index.
    pub concordance: f64,
    /// Distinct event times.
    pub baseline_times: Vec<f64>,
    /// Breslow baseline cumulative hazard at each event time (monotone).
    pub baseline_cum_hazard: Vec<f64>,
    pub x_names: Vec<String>,
    pub iterations: usize,
}

struct RiskSet {
    time: f64,
    events: Vec<usize>, // indices of events at this time
    risk: Vec<usize>,   // indices of observations at risk at this time
}

fn risk_sets(time: &[f64], event: &[bool]) -> Vec<RiskSet> {
    let mut times: Vec<f64> = time
        .iter()
        .zip(event.iter())
        .filter(|&(_, &e)| e)
        .map(|(&t, _)| t)
        .collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    times.dedup();

    times
        .iter()
        .map(|&t| {
            let events: Vec<usize> = (0..time.len()).filter(|&i| event[i] && time[i] == t).collect();
            let risk: Vec<usize> = (0..time.len()).filter(|&i| time[i] >= t).collect();
            RiskSet { time: t, events, risk }
        })
        .collect()
}

/// Log-likelihood, gradient and observed information (negative Hessian) of the
/// Cox partial likelihood for the given tie method.
fn cox_terms(
    x: &[Vec<f64>],
    risk_sets_ref: &[RiskSet],
    beta: &[f64],
    ties: TieHandling,
) -> Result<(f64, Vec<f64>, Vec<Vec<f64>>), LeapError> {
    let p = beta.len();
    let mut ll = 0.0;
    let mut grad = vec![0.0; p];
    let mut info = vec![vec![0.0; p]; p];

    let eta: Vec<f64> = x.iter().map(|xi| dot(xi, beta)).collect();

    for rs in risk_sets_ref {
        // Max-subtraction for numerical stability.
        let mut max_eta = f64::NEG_INFINITY;
        for &l in &rs.risk {
            max_eta = max_eta.max(eta[l]);
        }
        let mut w: Vec<f64> = vec![0.0; x.len()];
        let mut sum_w = 0.0;
        for &l in &rs.risk {
            w[l] = (eta[l] - max_eta).exp();
            sum_w += w[l];
        }

        // Numerator contribution of the tie group.
        for &i in &rs.events {
            ll += dot(&x[i], beta);
            for j in 0..p {
                grad[j] += x[i][j];
            }
        }

        match ties {
            TieHandling::Breslow => {
                let log_denom = max_eta + sum_w.ln();
                ll -= log_denom;
                let mut mu = vec![0.0; p];
                for &l in &rs.risk {
                    let c = w[l] / sum_w;
                    for j in 0..p {
                        mu[j] += c * x[l][j];
                    }
                }
                for j in 0..p {
                    grad[j] -= mu[j];
                }
                for &l in &rs.risk {
                    let c = w[l] / sum_w;
                    for a in 0..p {
                        for b in 0..p {
                            info[a][b] += c * x[l][a] * x[l][b];
                        }
                    }
                }
                for a in 0..p {
                    for b in 0..p {
                        info[a][b] -= mu[a] * mu[b];
                    }
                }
            }
            TieHandling::Efron => {
                let d = rs.events.len();
                if d > MAX_TIE_EVENTS {
                    return Err(LeapError::InvalidInput(format!(
                        "efron tie handling: {} events tied at time {} exceeds cap {}",
                        d, rs.time, MAX_TIE_EVENTS
                    )));
                }
                let total = 1usize << d;
                // Masks with 1 <= popcount <= d: every size-m subset of the
                // tied events, m = 1..=d, weighted by 1 / C(d, m). Mask 0
                // (the full risk set) is not an ordering step here.
                for mask in 1..total {
                    let m = mask.count_ones() as usize;
                    let p_sub = 1.0 / (factorial(d) / (factorial(m) * factorial(d - m)));
                    // subset of risk members removed (those in events flagged in mask)
                    let mut removed = vec![false; x.len()];
                    for j in 0..d {
                        if mask & (1 << j) != 0 {
                            removed[rs.events[j]] = true;
                        }
                    }
                    let mut sum_w_s = 0.0;
                    for &l in &rs.risk {
                        if !removed[l] {
                            sum_w_s += w[l];
                        }
                    }
                    if sum_w_s <= 0.0 {
                        // Degenerate m = d case where the tied events are the
                        // whole risk set: the last event is still at risk just
                        // before it fails, so retain the full risk denominator.
                        for &l in &rs.risk {
                            removed[l] = false;
                        }
                        sum_w_s = sum_w;
                    }
                    let log_denom_s = max_eta + sum_w_s.ln();
                    ll -= p_sub * log_denom_s;

                    let mut mu_s = vec![0.0; p];
                    for &l in &rs.risk {
                        if removed[l] {
                            continue;
                        }
                        let c = w[l] / sum_w_s;
                        for j in 0..p {
                            mu_s[j] += c * x[l][j];
                        }
                    }
                    for j in 0..p {
                        grad[j] -= p_sub * mu_s[j];
                    }
                    for &l in &rs.risk {
                        if removed[l] {
                            continue;
                        }
                        let c = w[l] / sum_w_s;
                        for a in 0..p {
                            for b in 0..p {
                                info[a][b] += p_sub * c * x[l][a] * x[l][b];
                            }
                        }
                    }
                    for a in 0..p {
                        for b in 0..p {
                            info[a][b] -= p_sub * mu_s[a] * mu_s[b];
                        }
                    }
                }
            }
        }
    }

    Ok((ll, grad, info))
}

/// Count events at the same time and validate the spec.
fn validate_spec(spec: &CoxPhSpec<'_>) -> Result<(), LeapError> {
    let n = spec.time.len();
    if n == 0 {
        return Err(LeapError::InsufficientData("cox_ph: no observations".to_string()));
    }
    if spec.event.len() != n || spec.x.len() != n {
        return Err(LeapError::InvalidInput(
            "cox_ph: time / event / x lengths must match".to_string(),
        ));
    }
    let p = spec.x[0].len();
    if p == 0 {
        return Err(LeapError::InvalidInput(
            "cox_ph: design matrix must have at least one column (no intercept is added)".to_string(),
        ));
    }
    for (i, xi) in spec.x.iter().enumerate() {
        if xi.len() != p {
            return Err(LeapError::InvalidInput(format!(
                "cox_ph: row {i} has wrong width ({p} expected)"
            )));
        }
        for &v in xi {
            if !v.is_finite() {
                return Err(LeapError::InvalidInput(format!("cox_ph: non-finite covariate at row {i}")));
            }
        }
    }
    for (i, &t) in spec.time.iter().enumerate() {
        if !t.is_finite() || t <= 0.0 {
            return Err(LeapError::InvalidInput(format!(
                "cox_ph: time at row {i} must be finite and > 0"
            )));
        }
    }
    if !spec.event.iter().any(|&e| e) {
        return Err(LeapError::InsufficientData(
            "cox_ph: no events to fit; need >= 1 event".to_string(),
        ));
    }
    Ok(())
}

/// Fit a Cox Proportional Hazards model.
///
/// Returns coefficients, SEs, hazard ratios with 95% CIs, Wald and
/// likelihood-ratio p-values, Breslow baseline cumulative hazard and the
/// Harrell C-index.
pub fn cox_ph(spec: &CoxPhSpec<'_>) -> Result<CoxPhResult, LeapError> {
    validate_spec(spec)?;
    let n = spec.time.len();
    let p = spec.x[0].len();

    let max_iter = if spec.max_iter == 0 { 100 } else { spec.max_iter };
    let tol = if spec.tol == 0.0 { 1e-8 } else { spec.tol };

    let risk_sets = risk_sets(spec.time, spec.event);

    let mut beta = vec![0.0; p];
    let mut iterations = 0;
    for iter in 1..=max_iter {
        iterations = iter;
        let (ll, grad, info) = cox_terms(spec.x, &risk_sets, &beta, spec.ties)?;
        let cov = invert_info(&info)?;
        let mut step = matvec(&cov, &grad);
        // Cap step magnitude so a nearly singular information matrix cannot
        // drive the coefficients to implausible values.
        let max_step_mag: f64 = step.iter().map(|v| v.abs()).fold(0.0, f64::max);
        const MAX_STEP: f64 = 4.0;
        if max_step_mag > MAX_STEP {
            for v in step.iter_mut() {
                *v *= MAX_STEP / max_step_mag;
            }
        }
        let mut t = 1.0;
        let mut improved = false;
        let mut new_beta = beta.clone();
        for _ in 0..40 {
            let cand: Vec<f64> = beta.iter().zip(step.iter()).map(|(b, s)| b + t * s).collect();
            let (new_ll, _, _) = cox_terms(spec.x, &risk_sets, &cand, spec.ties)?;
            if new_ll > ll + 1e-14 {
                new_beta = cand;
                improved = true;
                break;
            }
            t *= 0.5;
        }
        if !improved {
            break; // likelihood has flattened; accept current beta
        }
        let max_disp = cand_max_disp(&beta, &new_beta);
        beta = new_beta;
        if max_disp < tol {
            break;
        }
    }

    let (ll, _, info) = cox_terms(spec.x, &risk_sets, &beta, spec.ties)?;
    let cov = invert_info(&info)?;
    let (null_ll, _, _) = cox_terms(spec.x, &risk_sets, &vec![0.0; p], spec.ties)?;

    let std_error: Vec<f64> = (0..p).map(|i| cov[i][i].max(0.0).sqrt()).collect();
    let hazard_ratio: Vec<f64> = beta.iter().map(|b| b.exp()).collect();
    let hr_ci_low: Vec<f64> = (0..p).map(|i| (beta[i] - Z_95 * std_error[i]).exp()).collect();
    let hr_ci_high: Vec<f64> = (0..p).map(|i| (beta[i] + Z_95 * std_error[i]).exp()).collect();
    let normal = Normal::new(0.0, 1.0).expect("standard normal is valid");
    let wald_z: Vec<f64> = (0..p).map(|i| beta[i] / std_error[i]).collect();
    let wald_p: Vec<f64> = wald_z
        .iter()
        .map(|&z| (2.0 * normal.cdf(-z.abs())).clamp(0.0, 1.0))
        .collect();

    let lr_stat = (2.0 * (ll - null_ll)).max(0.0);
    let chi2 = ChiSquared::new(p as f64).expect("p >= 1");
    let lr_p = (1.0 - chi2.cdf(lr_stat)).clamp(0.0, 1.0);

    // Harrell concordance.
    let eta: Vec<f64> = spec.x.iter().map(|xi| dot(xi, &beta)).collect();
    let mut concordant = 0.0;
    let mut comparable = 0usize;
    for i in 0..n {
        if !spec.event[i] {
            continue;
        }
        for j in 0..n {
            if spec.time[j] > spec.time[i] {
                comparable += 1;
                if eta[i] > eta[j] {
                    concordant += 1.0;
                } else if eta[i] == eta[j] {
                    concordant += 0.5;
                }
            }
        }
    }
    if comparable == 0 {
        return Err(LeapError::InsufficientData(
            "cox_ph: no comparable pairs for concordance C-index".to_string(),
        ));
    }
    let concordance = concordant / comparable as f64;

    // Breslow baseline cumulative hazard.
    let mut baseline_cum_hazard = Vec::with_capacity(risk_sets.len());
    let mut cum = 0.0;
    for rs in &risk_sets {
        let d = rs.events.len() as f64;
        let mut denom = 0.0;
        for &l in &rs.risk {
            denom += eta[l].exp();
        }
        cum += d / denom;
        baseline_cum_hazard.push(cum);
    }
    let baseline_times: Vec<f64> = risk_sets.iter().map(|rs| rs.time).collect();

    let names: Vec<String> = spec
        .x_names
        .map(|v| v.to_vec())
        .unwrap_or_else(|| (0..p).map(|j| format!("x{j}")).collect());

    Ok(CoxPhResult {
        coef: beta,
        std_error,
        hazard_ratio,
        hr_ci_low,
        hr_ci_high,
        wald_z,
        wald_p,
        log_likelihood: ll,
        null_log_likelihood: null_ll,
        likelihood_ratio: lr_stat,
        lr_p_value: lr_p,
        concordance,
        baseline_times,
        baseline_cum_hazard,
        x_names: names,
        iterations,
    })
}

fn cand_max_disp(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max)
}

// ---------------------------------------------------------------------------
// Accelerated Life Testing
// ---------------------------------------------------------------------------

/// ALT model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltModel {
    /// Thermal model: `ln scale = b0 + b1 * (11604.52 / T_K)`; Ea = b1 (eV).
    Arrhenius,
    /// Inverse Power Law: `ln scale = b0 - n * ln(stress)`; n = -b1.
    InversePowerLaw,
}

/// Lifetime distribution used in the ALT fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltDistribution {
    Weibull,
    Lognormal,
}

/// Specification of an ALT fit.
#[derive(Debug, Clone)]
pub struct AltSpec<'a> {
    /// Failure times (finite, > 0).
    pub lifetime: &'a [f64],
    /// `true` = uncensored failure; `false` = right-censored.
    pub event: &'a [bool],
    /// ALT model.
    pub model: AltModel,
    /// Lifetime distribution.
    pub distribution: AltDistribution,
    /// Temperature in Kelvin per row (required for `Arrhenius`).
    pub temperature_k: Option<&'a [f64]>,
    /// Stress per row (required for `InversePowerLaw`).
    pub stress: Option<&'a [f64]>,
    /// Test condition (Kelvin for Arrhenius; stress for IPL).
    pub test_condition: f64,
    /// Use condition (Kelvin for Arrhenius; stress for IPL).
    pub use_condition: f64,
    /// Maximum Newton-Raphson iterations (default 100).
    pub max_iter: usize,
    /// Convergence tolerance on the maximum absolute parameter step.
    pub tol: f64,
}

/// Result of an ALT fit.
#[derive(Debug, Clone, PartialEq)]
pub struct AltResult {
    pub model: AltModel,
    pub distribution: AltDistribution,
    /// b0: location on the ln scale.
    pub b0: f64,
    /// b1: Arrhenius activation energy in eV (or `-n` for IPL).
    pub b1: f64,
    /// Shape: Weibull shape k, or Lognormal sigma.
    pub shape: f64,
    pub b0_se: f64,
    pub b1_se: f64,
    pub shape_se: f64,
    /// Arrhenius: activation energy in eV (= b1).
    pub activation_energy_ev: Option<f64>,
    /// IPL: acceleration power n = -b1.
    pub acceleration_power: Option<f64>,
    /// 95% CI for b1 on the ln scale.
    pub b1_ci_low: f64,
    pub b1_ci_high: f64,
    /// Predicted scale at the use condition (lifetime units).
    pub predicted_scale_at_use: f64,
    /// SE of ln(scale) at the use condition.
    pub predicted_scale_log_se: f64,
    /// 10th percentile at the use condition.
    pub b10_at_use: f64,
    /// Median at the use condition.
    pub b50_at_use: f64,
    /// Acceleration factor `scale_use / scale_test`.
    pub acceleration_factor: f64,
    /// SE of ln(AF).
    pub acceleration_factor_log_se: f64,
    pub log_likelihood: f64,
    pub iterations: usize,
}

/// Regressor value per row (scaled per the model).
fn alt_regressor(spec: &AltSpec<'_>) -> Result<Vec<f64>, LeapError> {
    let n = spec.lifetime.len();
    match spec.model {
        AltModel::Arrhenius => {
            let temp = spec.temperature_k.ok_or_else(|| {
                LeapError::InvalidInput("fit_alt: temperature_k is required for Arrhenius".to_string())
            })?;
            if temp.len() != n {
                return Err(LeapError::InvalidInput("fit_alt: temperature_k length mismatch".to_string()));
            }
            let mut z = Vec::with_capacity(n);
            for (i, &t) in temp.iter().enumerate() {
                if !t.is_finite() || t <= 0.0 {
                    return Err(LeapError::InvalidInput(format!(
                        "fit_alt: temperature at row {i} must be finite and > 0 (Kelvin)"
                    )));
                }
                z.push(K_B_EV_INV / t);
            }
            Ok(z)
        }
        AltModel::InversePowerLaw => {
            let stress = spec.stress.ok_or_else(|| {
                LeapError::InvalidInput("fit_alt: stress is required for InversePowerLaw".to_string())
            })?;
            if stress.len() != n {
                return Err(LeapError::InvalidInput("fit_alt: stress length mismatch".to_string()));
            }
            let mut z = Vec::with_capacity(n);
            for (i, &s) in stress.iter().enumerate() {
                if !s.is_finite() || s <= 0.0 {
                    return Err(LeapError::InvalidInput(format!(
                        "fit_alt: stress at row {i} must be finite and > 0"
                    )));
                }
                z.push(s.ln());
            }
            Ok(z)
        }
    }
}

fn alt_regressor_scalar(model: AltModel, condition: f64) -> f64 {
    match model {
        AltModel::Arrhenius => K_B_EV_INV / condition,
        AltModel::InversePowerLaw => condition.ln(),
    }
}

/// Per-row log-likelihood contribution.
fn alt_loglik(
    b0: f64,
    b1: f64,
    kappa: f64, // log-shape: log k (Weibull) or log sigma (Lognormal)
    z: &[f64],
    lifetime: &[f64],
    event: &[bool],
    distribution: AltDistribution,
) -> f64 {
    let mut ll = 0.0;
    for i in 0..lifetime.len() {
        let m = b0 + b1 * z[i];
        let t = lifetime[i];
        let ln_t = t.ln();
        match distribution {
            AltDistribution::Lognormal => {
                let sigma = kappa.exp();
                if event[i] {
                    // log f(t) = log N(ln t; m, sigma) - ln t
                    let z_ln = (ln_t - m) / sigma;
                    ll += -0.5 * z_ln.powi(2) - 0.5 * (2.0 * std::f64::consts::PI).ln() - kappa - ln_t;
                } else {
                    let dist = LogNormal::new(m, sigma).expect("valid lognormal");
                    ll += dist.sf(t).max(1e-300).ln();
                }
            }
            AltDistribution::Weibull => {
                let k = kappa.exp();
                let ln_t_minus_m = ln_t - m;
                let ratio = (k * ln_t_minus_m).exp();
                if event[i] {
                    // log f(t) = log k - ln eta + (k-1)(ln t - ln eta) - (t/eta)^k; ln eta = m
                    ll += kappa - m + (k - 1.0) * ln_t_minus_m - ratio;
                } else {
                    // log S(t) = -(t/eta)^k
                    ll += -ratio;
                }
            }
        }
    }
    ll
}

fn numeric_grad(
    theta: &[f64],
    z: &[f64],
    lifetime: &[f64],
    event: &[bool],
    distribution: AltDistribution,
) -> Vec<f64> {
    let mut g = vec![0.0; 3];
    for j in 0..3 {
        let h = 1e-5 * (1.0 + theta[j].abs());
        let mut tp = theta.to_vec();
        let mut tm = theta.to_vec();
        tp[j] += h;
        tm[j] -= h;
        let lp = alt_loglik(tp[0], tp[1], tp[2], z, lifetime, event, distribution);
        let lm = alt_loglik(tm[0], tm[1], tm[2], z, lifetime, event, distribution);
        g[j] = (lp - lm) / (2.0 * h);
    }
    g
}

fn numeric_hess(
    theta: &[f64],
    z: &[f64],
    lifetime: &[f64],
    event: &[bool],
    distribution: AltDistribution,
) -> Vec<Vec<f64>> {
    let mut h = vec![vec![0.0; 3]; 3];
    for j in 0..3 {
        let hj = 1e-5 * (1.0 + theta[j].abs());
        let mut tp = theta.to_vec();
        let mut tm = theta.to_vec();
        tp[j] += hj;
        tm[j] -= hj;
        let gp = numeric_grad(&tp, z, lifetime, event, distribution);
        let gm = numeric_grad(&tm, z, lifetime, event, distribution);
        for i in 0..3 {
            h[i][j] = (gp[i] - gm[i]) / (2.0 * hj);
            h[j][i] = h[i][j];
        }
    }
    h
}


/// Nelder-Mead simplex over theta = (b0, b1, kappa) to maximize the ALT
/// log-likelihood (fallback when Newton-Raphson stalls).
fn nelder_mead(
    theta0: &[f64],
    z: &[f64],
    lifetime: &[f64],
    event: &[bool],
    distribution: AltDistribution,
    max_iter: usize,
    tol: f64,
) -> (Vec<f64>, f64, bool) {
    let n = theta0.len();
    let scale: Vec<f64> = theta0.iter().map(|t| t.abs().max(1.0)).collect();
    let mut simplex: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
    let mut values: Vec<f64> = Vec::with_capacity(n + 1);
    simplex.push(theta0.to_vec());
    values.push(-alt_loglik(theta0[0], theta0[1], theta0[2], z, lifetime, event, distribution));
    for j in 0..n {
        let mut p = theta0.to_vec();
        p[j] += 0.1 * scale[j];
        values.push(-alt_loglik(p[0], p[1], p[2], z, lifetime, event, distribution));
        simplex.push(p);
    }
    if values.iter().all(|v| !v.is_finite()) {
        return (theta0.to_vec(), -f64::INFINITY, false);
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
        let mut refl = vec![0.0; n];
        for j in 0..n {
            refl[j] = centroid[j] + (centroid[j] - worst_point[j]);
        }
        let f_refl = -alt_loglik(refl[0], refl[1], refl[2], z, lifetime, event, distribution);
        if f_refl < f_best {
            let mut exp_pt = vec![0.0; n];
            for j in 0..n {
                exp_pt[j] = centroid[j] + 2.0 * (centroid[j] - worst_point[j]);
            }
            let f_exp = -alt_loglik(exp_pt[0], exp_pt[1], exp_pt[2], z, lifetime, event, distribution);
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
        let mut conc = vec![0.0; n];
        for j in 0..n {
            conc[j] = centroid[j] + 0.5 * (worst_point[j] - centroid[j]);
        }
        let f_conc = -alt_loglik(conc[0], conc[1], conc[2], z, lifetime, event, distribution);
        if f_conc < f_worst {
            simplex[worst] = conc;
            values[worst] = f_conc;
            continue;
        }
        // shrink
        let best_point = simplex[best_idx].clone();
        let f_best2 = f_best;
        for i in 1..=n {
            for j in 0..n {
                simplex[i][j] = best_point[j] + 0.5 * (simplex[i][j] - best_point[j]);
            }
            values[i] = -alt_loglik(simplex[i][0], simplex[i][1], simplex[i][2], z, lifetime, event, distribution);
        }
        values[best_idx] = f_best2;
    }
    let mut idx: Vec<usize> = (0..simplex.len()).collect();
    idx.sort_by(|&a, &b| values[a].partial_cmp(&values[b]).unwrap_or(std::cmp::Ordering::Equal));
    (simplex[idx[0]].clone(), -values[idx[0]], true)
}

/// Fit an ALT model.
///
/// Returns b0, b1, shape, SEs, Ea (Arrhenius) / power n (IPL), predicted
/// scale and B10/B50 at the use condition, and the acceleration factor.
pub fn fit_alt(spec: &AltSpec<'_>) -> Result<AltResult, LeapError> {
    let n = spec.lifetime.len();
    if n == 0 {
        return Err(LeapError::InsufficientData("fit_alt: no observations".to_string()));
    }
    if spec.event.len() != n {
        return Err(LeapError::InvalidInput("fit_alt: event length mismatch".to_string()));
    }
    for (i, &t) in spec.lifetime.iter().enumerate() {
        if !t.is_finite() || t <= 0.0 {
            return Err(LeapError::InvalidInput(format!(
                "fit_alt: lifetime at row {i} must be finite and > 0"
            )));
        }
    }
    if !spec.test_condition.is_finite() || spec.test_condition <= 0.0 {
        return Err(LeapError::InvalidInput("fit_alt: test_condition must be finite and > 0".to_string()));
    }
    if !spec.use_condition.is_finite() || spec.use_condition <= 0.0 {
        return Err(LeapError::InvalidInput("fit_alt: use_condition must be finite and > 0".to_string()));
    }
    if !spec.event.iter().any(|&e| e) {
        return Err(LeapError::InsufficientData(
            "fit_alt: no events to fit; need >= 1 uncensored failure".to_string(),
        ));
    }

    let z = alt_regressor(spec)?;

    // theta-space: (b0, b1, kappa) with kappa = log shape.
    let mut sorted_ln: Vec<f64> = spec.lifetime.iter().map(|t| t.ln()).collect();
    sorted_ln.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_ln = {
        let m = sorted_ln.len() / 2;
        if sorted_ln.len() % 2 == 1 {
            sorted_ln[m]
        } else {
            (sorted_ln[m - 1] + sorted_ln[m]) / 2.0
        }
    };
    let mut theta = vec![median_ln, 0.0, 0.0];
    let mut ll = alt_loglik(theta[0], theta[1], theta[2], &z, spec.lifetime, spec.event, spec.distribution);

    let max_iter = if spec.max_iter == 0 { 100 } else { spec.max_iter };
    let tol = if spec.tol == 0.0 { 1e-8 } else { spec.tol };
    let mut iterations = 0;
    let mut converged = false;
    for iter in 1..=max_iter {
        iterations = iter;
        let g = numeric_grad(&theta, &z, spec.lifetime, spec.event, spec.distribution);
        let h = numeric_hess(&theta, &z, spec.lifetime, spec.event, spec.distribution);
        let step = match solve_small(&h, &g) {
            Some(x) => x,
            None => break,
        };
        // Newton direction for maximization: theta_new = theta - H^{-1} g
        let direction: Vec<f64> = step.iter().map(|v| -v).collect();
        let mut alpha = 1.0;
        let mut accepted = false;
        for _ in 0..40 {
            let mut theta_new = theta.clone();
            for (j, &d) in direction.iter().enumerate() {
                theta_new[j] += alpha * d;
            }
            let ll_new = alt_loglik(theta_new[0], theta_new[1], theta_new[2], &z, spec.lifetime, spec.event, spec.distribution);
            if ll_new > ll && ll_new.is_finite() {
                theta = theta_new;
                ll = ll_new;
                accepted = true;
                break;
            }
            alpha *= 0.5;
        }
        if !accepted {
            break; // likelihood flattened; accept current theta
        }
        let dir_norm: f64 = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        if alpha * dir_norm < tol {
            converged = true;
            break;
        }
    }
    // Fallback to Nelder-Mead if Newton stalls (e.g. Hessian indefinite away
    // from the optimum).
    if !converged {
        let (theta_nm, ll_nm, _) = nelder_mead(&theta, &z, spec.lifetime, spec.event, spec.distribution, 500, 1e-3);
        if ll_nm > ll {
            theta = theta_nm;
            ll = ll_nm;
        }
    }

    let b0 = theta[0];
    let b1 = theta[1];
    let shape = theta[2].exp();

    let z_test = alt_regressor_scalar(spec.model, spec.test_condition);
    let z_use = alt_regressor_scalar(spec.model, spec.use_condition);
    let m_test = b0 + b1 * z_test;
    let m_use = b0 + b1 * z_use;
    let scale_use = m_use.exp();
    let scale_test = m_test.exp();
    let af = scale_use / scale_test;

    // Observed Fisher information = -Hessian of the log-likelihood.
    let h = numeric_hess(&theta, &z, spec.lifetime, spec.event, spec.distribution);
    let info: Vec<Vec<f64>> = (0..3).map(|i| (0..3).map(|j| -h[i][j]).collect()).collect();
    let cov = invert_info(&info)?;
    let b0_se = cov[0][0].max(0.0).sqrt();
    let b1_se = cov[1][1].max(0.0).sqrt();
    let shape_se = cov[2][2].max(0.0).sqrt() * shape; // delta method

    let var_ln_scale_use = (0..3).fold(0.0, |acc, a| {
        let ca = if a == 0 { 1.0 } else if a == 1 { z_use } else { 0.0 };
        (0..3).fold(acc, |acc2, b| {
            let cb = if b == 0 { 1.0 } else if b == 1 { z_use } else { 0.0 };
            acc2 + ca * cov[a][b] * cb
        })
    });
    let predicted_scale_log_se = var_ln_scale_use.max(0.0).sqrt();

    let d = z_use - z_test;
    let var_ln_af = (0..3).fold(0.0, |acc, a| {
        let ca = if a == 1 { d } else { 0.0 };
        (0..3).fold(acc, |acc2, b| {
            let cb = if b == 1 { d } else { 0.0 };
            acc2 + ca * cov[a][b] * cb
        })
    });
    let acceleration_factor_log_se = var_ln_af.max(0.0).sqrt();

    // B10 / B50 at the use condition.
    let (b10, b50) = match spec.distribution {
        AltDistribution::Lognormal => {
            let dist = LogNormal::new(m_use, shape).expect("valid lognormal");
            (dist.inverse_cdf(0.10), dist.inverse_cdf(0.50))
        }
        AltDistribution::Weibull => {
            let dist = Weibull::new(shape, scale_use).expect("valid weibull");
            (dist.inverse_cdf(0.10), dist.inverse_cdf(0.50))
        }
    };

    let b1_ci_low = b1 - Z_95 * b1_se;
    let b1_ci_high = b1 + Z_95 * b1_se;

    let activation_energy_ev = match spec.model {
        AltModel::Arrhenius => Some(b1),
        AltModel::InversePowerLaw => None,
    };
    let acceleration_power = match spec.model {
        AltModel::Arrhenius => None,
        AltModel::InversePowerLaw => Some(-b1),
    };

    Ok(AltResult {
        model: spec.model,
        distribution: spec.distribution,
        b0,
        b1,
        shape,
        b0_se,
        b1_se,
        shape_se,
        activation_energy_ev,
        acceleration_power,
        b1_ci_low,
        b1_ci_high,
        predicted_scale_at_use: scale_use,
        predicted_scale_log_se,
        b10_at_use: b10,
        b50_at_use: b50,
        acceleration_factor: af,
        acceleration_factor_log_se,
        log_likelihood: ll,
        iterations,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic xorshift64 PRNG for tests (no rand dependency).
    struct XorShift(u64);
    impl XorShift {
        fn new(seed: u64) -> Self {
            XorShift(seed.max(1))
        }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn uniform(&mut self) -> f64 {
            (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            let u1 = self.uniform().max(1e-300);
            let u2 = self.uniform();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
    }

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    // ---- Cox helpers -----------------------------------------------------

    fn make_cox_data(seed: u64, n: usize, beta_true: [f64; 2]) -> (Vec<f64>, Vec<bool>, Vec<Vec<f64>>) {
        let mut rng = XorShift::new(seed);
        let mut time = Vec::new();
        let mut event = Vec::new();
        let mut x = Vec::new();
        for _ in 0..n {
            let x1 = rng.normal();
            let x2 = rng.uniform() * 2.0 - 1.0;
            let eta = beta_true[0] * x1 + beta_true[1] * x2;
            // hazard = exp(eta): exponential lifetimes.
            let t = (-rng.uniform().max(1e-300).ln()) / eta.exp();
            time.push(t.max(1e-6));
            event.push(true);
            x.push(vec![x1, x2]);
        }
        (time, event, x)
    }

    #[test]
    fn cox_recovers_coefficients_breslow_and_efron() {
        let (time, event, x) = make_cox_data(42, 600, [0.7, -0.4]);
        for tie in [TieHandling::Breslow, TieHandling::Efron] {
            let spec = CoxPhSpec {
                time: &time,
                event: &event,
                x: &x,
                ties: tie,
                x_names: None,
                max_iter: 300,
                tol: 1e-10,
            };
            let r = cox_ph(&spec).unwrap();
            assert!(approx(r.coef[0], 0.7, 0.25), "coef0 {:?}", r.coef);
            assert!(approx(r.coef[1], -0.4, 0.25), "coef1 {:?}", r.coef);
            assert!(r.std_error[0] > 0.0 && r.std_error[0] < 5.0);
            assert!(r.hazard_ratio[0] > 1.0);
            assert!(r.concordance > 0.65 && r.concordance <= 1.0);
            assert!(r.lr_p_value < 0.05);
            assert!(r.baseline_cum_hazard.len() == r.baseline_times.len());
            for w in r.baseline_cum_hazard.windows(2) {
                assert!(w[1] >= w[0] - 1e-12);
            }
        }
    }

    #[test]
    fn cox_baseline_matches_nelson_aalen_at_zero_beta() {
        // Binary group design with no signal: baseline ~ Nelson-Aalen.
        let mut rng = XorShift::new(7);
        let mut time = Vec::new();
        let mut event = Vec::new();
        let mut x = Vec::new();
        for i in 0..120 {
            let g = (i % 2) as f64;
            let t = -rng.uniform().max(1e-300).ln() / 1.2;
            time.push(t.max(1e-6));
            event.push(rng.uniform() < 0.9);
            x.push(vec![g]);
        }
        let spec = CoxPhSpec {
            time: &time,
            event: &event,
            x: &x,
            ties: TieHandling::Breslow,
            x_names: None,
            max_iter: 300,
            tol: 1e-12,
        };
        let r = cox_ph(&spec).unwrap();
        assert!(r.coef[0].abs() < 0.3, "coef {:?}", r.coef);
        let mut distinct: Vec<f64> = time.iter().zip(event.iter()).filter(|(_, e)| **e).map(|(t, _)| *t).collect();
        distinct.sort_by(|a, b| a.partial_cmp(b).unwrap());
        distinct.dedup();
        let mut cum = 0.0;
        let mut aalen = Vec::new();
        for &t in &distinct {
            let risk = time.iter().filter(|&&u| u >= t).count() as f64;
            let d = time.iter().zip(event.iter()).filter(|(u, e)| **u == t && **e).count() as f64;
            cum += d / risk;
            aalen.push(cum);
        }
        for (i, &a) in aalen.iter().enumerate() {
            assert!(
                approx(r.baseline_cum_hazard[i], a, 0.2),
                "baseline {:?} vs aalen {:?}",
                r.baseline_cum_hazard[i],
                a
            );
        }
    }

    #[test]
    fn cox_efron_differs_from_breslow_on_ties() {
        let mut rng = XorShift::new(11);
        let mut time = Vec::new();
        let mut event = Vec::new();
        let mut x = Vec::new();
        for _ in 0..80 {
            let t = (rng.uniform() * 6.0).round() + 0.5; // shared grid -> tied groups
            let e = rng.uniform() < 0.8;
            let g = rng.uniform();
            time.push(t);
            event.push(e);
            x.push(vec![g]);
        }
        let spec_b = CoxPhSpec {
            time: &time,
            event: &event,
            x: &x,
            ties: TieHandling::Breslow,
            x_names: None,
            max_iter: 200,
            tol: 1e-10,
        };
        let spec_e = CoxPhSpec { ties: TieHandling::Efron, ..spec_b.clone() };
        let rb = cox_ph(&spec_b).unwrap();
        let re = cox_ph(&spec_e).unwrap();
        assert!((rb.coef[0] - re.coef[0]).abs() > 1e-5 || (rb.log_likelihood - re.log_likelihood).abs() > 1e-5);
    }

    #[test]
    fn cox_efron_tie_terms_match_permutation_average() {
        // Two tied events plus two later-censored risk members. The Efron
        // denominator is the average over the 2! orderings of the tied events
        // of sum_{m=1..=2} -ln(sum of w over risk members not yet removed),
        // where at step m the first m events of the ordering are removed.
        // This pins the m = 1..=d enumeration (the old m = 0..d-1 variant
        // gives a different value here).
        let time = vec![1.0, 1.0, 2.0, 2.0];
        let event = vec![true, true, false, false];
        let x = vec![vec![0.2], vec![-0.5], vec![0.7], vec![-0.1]];
        let beta = vec![0.4];
        let rs = risk_sets(&time, &event);
        let (ll, grad, info) = cox_terms(&x, &rs, &beta, TieHandling::Efron).unwrap();

        let w: Vec<f64> = x.iter().map(|xi| dot(xi, &beta).exp()).collect();
        let events = [0usize, 1usize];
        let risk = [0usize, 1usize, 2usize, 3usize];
        let mut expected_den = 0.0;
        for perm in [[0usize, 1usize], [1usize, 0usize]] {
            for m in 1..=2usize {
                let removed = &perm[..m];
                let s: f64 = risk
                    .iter()
                    .filter(|l| !removed.contains(l))
                    .map(|&l| w[l])
                    .sum();
                expected_den += -s.ln();
            }
        }
        expected_den /= 2.0; // d! orderings
        let numerator: f64 = events.iter().map(|&i| dot(&x[i], &beta)).sum();
        assert!(
            approx(ll, numerator + expected_den, 1e-12),
            "efron ll {ll} vs expected {}",
            numerator + expected_den
        );

        // The analytic gradient and observed information must be consistent
        // with this same log-likelihood (finite-difference check).
        let h = 1e-5;
        let mut bp = beta.clone();
        bp[0] += h;
        let mut bm = beta.clone();
        bm[0] -= h;
        let (lp, _, _) = cox_terms(&x, &rs, &bp, TieHandling::Efron).unwrap();
        let (lm, _, _) = cox_terms(&x, &rs, &bm, TieHandling::Efron).unwrap();
        let num_grad = (lp - lm) / (2.0 * h);
        let num_info = -(lp - 2.0 * ll + lm) / (h * h);
        assert!(
            approx(grad[0], num_grad, 1e-5),
            "grad {} vs {}",
            grad[0],
            num_grad
        );
        assert!(
            approx(info[0][0], num_info, 1e-4),
            "info {} vs {}",
            info[0][0],
            num_info
        );
    }

    #[test]
    fn cox_error_cases() {
        // time not > 0
        let time = vec![0.0];
        let event = vec![true];
        let x = vec![vec![1.0]];
        let spec = CoxPhSpec {
            time: &time,
            event: &event,
            x: &x,
            ties: TieHandling::Breslow,
            x_names: None,
            max_iter: 10,
            tol: 1e-8,
        };
        assert!(cox_ph(&spec).is_err());

        // No events
        let time2 = vec![1.0];
        let event2 = vec![false];
        let spec2 = CoxPhSpec {
            time: &time2,
            event: &event2,
            x: &x,
            ties: TieHandling::Breslow,
            x_names: None,
            max_iter: 10,
            tol: 1e-8,
        };
        assert!(cox_ph(&spec2).is_err());
    }

    #[test]
    fn cox_perfect_concordance() {
        // Event time decreases strictly with the covariate -> C = 1.
        let x = vec![vec![0.0], vec![0.5], vec![1.0], vec![1.5], vec![2.0]];
        let time = vec![3.0, 2.5, 2.0, 1.5, 1.0];
        let event = vec![true, true, true, true, true];
        let spec = CoxPhSpec {
            time: &time,
            event: &event,
            x: &x,
            ties: TieHandling::Breslow,
            x_names: None,
            max_iter: 300,
            tol: 1e-12,
        };
        let r = cox_ph(&spec).unwrap();
        assert!(r.concordance > 0.99 && r.concordance <= 1.0);
    }

    // ---- ALT tests --------------------------------------------------------

    #[test]
    fn alt_arrhenius_lognormal_recovers_params_and_af() {
        let mut rng = XorShift::new(123);
        let n = 500;
        let temps: Vec<f64> = (0..n).map(|_| 350.0 + rng.uniform() * 200.0).collect();
        let z: Vec<f64> = temps.iter().map(|&t| K_B_EV_INV / t).collect();
        let b0_true = 3.0;
        let b1_true = 0.25; // eV
        let sigma = 0.35;
        let mut lifetime = Vec::new();
        for i in 0..n {
            let m = b0_true + b1_true * z[i];
            lifetime.push((m + sigma * rng.normal()).exp());
        }
        let event = vec![true; n];
        let spec = AltSpec {
            lifetime: &lifetime,
            event: &event,
            model: AltModel::Arrhenius,
            distribution: AltDistribution::Lognormal,
            temperature_k: Some(&temps),
            stress: None,
            test_condition: 500.0,
            use_condition: 400.0,
            max_iter: 500,
            tol: 1e-10,
        };
        let r = fit_alt(&spec).unwrap();
        assert!(approx(r.b0, b0_true, 0.15), "b0={:?}", r.b0);
        assert!(approx(r.b1, b1_true, 0.08), "b1={:?}", r.b1);
        assert!(approx(r.shape, sigma, 0.12), "shape={:?}", r.shape);
        assert_eq!(r.activation_energy_ev, Some(r.b1));
        assert!(r.b10_at_use < r.b50_at_use);
        assert!(r.acceleration_factor > 1.0, "AF={:?}", r.acceleration_factor);
        let expected_af = (b1_true * K_B_EV_INV * (1.0 / 400.0 - 1.0 / 500.0)).exp();
        assert!(approx(r.acceleration_factor, expected_af, 0.4 * expected_af));
    }

    #[test]
    fn alt_arrhenius_weibull_with_censoring() {
        let mut rng = XorShift::new(321);
        let n = 300;
        let temps: Vec<f64> = (0..n).map(|_| 350.0 + rng.uniform() * 150.0).collect();
        let z: Vec<f64> = temps.iter().map(|&t| K_B_EV_INV / t).collect();
        let b0_true = 2.5;
        let b1_true = 0.3; // eV
        let k_true = 1.8;
        let mut lifetime = Vec::new();
        let mut event = Vec::new();
        for i in 0..n {
            let m = b0_true + b1_true * z[i];
            let eta = m.exp();
            // inverse-CDF: eta * (-ln u)^(1/k)
            let t = eta * (-rng.uniform().max(1e-300).ln()).powf(1.0 / k_true);
            lifetime.push(t);
            event.push(rng.uniform() >= 0.3);
        }
        let spec = AltSpec {
            lifetime: &lifetime,
            event: &event,
            model: AltModel::Arrhenius,
            distribution: AltDistribution::Weibull,
            temperature_k: Some(&temps),
            stress: None,
            test_condition: 425.0,
            use_condition: 375.0,
            max_iter: 500,
            tol: 1e-10,
        };
        let r = fit_alt(&spec).unwrap();
        assert!(approx(r.b0, b0_true, 0.5), "b0={:?}", r.b0);
        assert!(approx(r.shape, k_true, 0.7), "shape={:?}", r.shape);
        assert!(r.acceleration_factor > 1.0);
        assert!(r.b10_at_use < r.b50_at_use);
        assert!(r.b50_at_use > 0.0);
    }

    #[test]
    fn alt_ipl_inverse_power_law() {
        let mut rng = XorShift::new(77);
        let n = 400;
        let stress: Vec<f64> = (0..n).map(|_| 0.5 + rng.uniform() * 2.0).collect();
        let z: Vec<f64> = stress.iter().map(|&s| s.ln()).collect();
        let b0_true = 5.0;
        let n_true = 1.4; // acceleration power
        let b1_true = -n_true;
        let sigma = 0.3;
        let mut lifetime = Vec::new();
        for i in 0..n {
            let m = b0_true + b1_true * z[i];
            lifetime.push((m + sigma * rng.normal()).exp());
        }
        let event = vec![true; n];
        let spec = AltSpec {
            lifetime: &lifetime,
            event: &event,
            model: AltModel::InversePowerLaw,
            distribution: AltDistribution::Lognormal,
            temperature_k: None,
            stress: Some(stress.as_slice()),
            test_condition: 1.5,
            use_condition: 0.8,
            max_iter: 500,
            tol: 1e-10,
        };
        let r = fit_alt(&spec).unwrap();
        assert!(approx(r.b0, b0_true, 0.2), "b0={:?}", r.b0);
        assert!(approx(r.acceleration_power.unwrap(), n_true, 0.4), "power={:?}", r.acceleration_power);
        let expected_af = (1.5f64 / 0.8f64).powf(n_true);
        assert!(approx(r.acceleration_factor, expected_af, 0.45 * expected_af), "AF={:?}", r.acceleration_factor);
        assert!(r.b10_at_use < r.b50_at_use);
    }

    #[test]
    fn alt_error_cases() {
        // All censored
        let lifetime = vec![1.0, 2.0];
        let event = vec![false, false];
        let temps = vec![400.0, 500.0];
        let spec = AltSpec {
            lifetime: &lifetime,
            event: &event,
            model: AltModel::Arrhenius,
            distribution: AltDistribution::Weibull,
            temperature_k: Some(&temps),
            stress: None,
            test_condition: 500.0,
            use_condition: 400.0,
            max_iter: 10,
            tol: 1e-8,
        };
        assert!(fit_alt(&spec).is_err());

        // Wrong regressor for the model (Arrhenius without temperature)
        let event2 = vec![true, false];
        let spec2 = AltSpec {
            lifetime: &lifetime,
            event: &event2,
            model: AltModel::Arrhenius,
            distribution: AltDistribution::Lognormal,
            temperature_k: None,
            stress: None,
            test_condition: 500.0,
            use_condition: 400.0,
            max_iter: 10,
            tol: 1e-8,
        };
        assert!(fit_alt(&spec2).is_err());
    }
}
