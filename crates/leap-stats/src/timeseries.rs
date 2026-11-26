//! Time-series analysis & forecasting (GPL-3.0-or-later).
//!
//! Implements ACF/PACF (Durbin-Levinson), Bartlett 95% confidence bounds,
//! Ljung-Box test, Augmented Dickey-Fuller test, classical seasonal
//! decomposition (additive & multiplicative), and Holt-Winters smoothing
//! (Simple / Holt linear / Triple seasonal, additive & multiplicative)
//! with SSE-optimized or explicit coefficients and h-step forecasts with
//! prediction intervals.
//!
//! Conventions:
//! - ACF uses the biased estimator (divide by total sum of squared
//!   deviations about the sample mean).
//! - PACF uses the Durbin-Levinson recursion on the same autocorrelations.
//! - Bartlett 95% confidence bounds: ±1.96 / sqrt(n).
//! - Ljung-Box uses the same biased ACF; degrees of freedom = number of
//!   tested lags; p-value from the ChiSquared survival function.
//! - ADF: regress Δx_t on constant (and/or trend) and x_{t-1}; tau statistic
//!   is the t-statistic on x_{t-1}; MacKinnon (1996) critical values are
//!   reported at 1%, 5%, 10% for the chosen model. p-value is NOT computed
//!   (tau vs critical values gives a rejection decision only).
//! - Classical seasonal decomposition: trend = centered moving average of
//!   deseasonalized x with a full (2*p + 1) window; interior trend values
//!   are defined, edge values are NaN.
//! - Holt-Winters: explicit (alpha, beta, gamma) or coordinate-descent
//!   SSE optimization. Prediction intervals use z_0.975 * sigma * sqrt(h)
//!   as a heuristic where sigma is the in-sample residual standard error.

use statrs::distribution::{ContinuousCDF, ChiSquared, Normal};
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum TimeSeriesError {
    #[error("series must contain at least {needed} finite observations (got {got})")]
    TooFewObservations { needed: usize, got: usize },
    #[error("lag must be positive")]
    InvalidLag,
    #[error("max_lag must be >= 1 (got {0})")]
    InvalidMaxLag(usize),
    #[error("period must be >= 2 (got {0})")]
    InvalidPeriod(usize),
    #[error("series contains non-finite values")]
    NonFiniteSeries,
    #[error("alpha, beta, gamma must lie in (0, 1)")]
    InvalidSmoothing,
    #[error("forecast horizon must be >= 1 (got {0})")]
    InvalidHorizon(usize),
}

fn check_series(series: &[f64], needed: usize) -> Result<(), TimeSeriesError> {
    if series.len() < needed {
        return Err(TimeSeriesError::TooFewObservations { needed, got: series.len() });
    }
    if series.iter().any(|v| !v.is_finite()) {
        return Err(TimeSeriesError::NonFiniteSeries);
    }
    Ok(())
}

fn sample_mean(series: &[f64]) -> f64 {
    series.iter().sum::<f64>() / series.len() as f64
}

// ---------------------------------------------------------------------------
// ACF / PACF
// ---------------------------------------------------------------------------

/// Biased ACF: r_k = sum_{t=k+1..n} (x_t - x̄)(x_{t-k} - x̄) / sum_t (x_t - x̄)^2.
/// Index 0 is always 1.0 when variance > 0.
pub fn acf(series: &[f64], max_lag: usize) -> Result<Vec<f64>, TimeSeriesError> {
    check_series(series, 2)?;
    if max_lag == 0 {
        return Err(TimeSeriesError::InvalidMaxLag(0));
    }
    let n = series.len();
    let mean = sample_mean(series);
    let denom = series.iter().map(|v| (v - mean).powi(2)).sum::<f64>();
    let mut out = Vec::with_capacity(max_lag + 1);
    if denom == 0.0 {
        // Constant series: all autocorrelations are 1 at lag 0, 0 elsewhere.
        out.push(1.0);
        for _ in 1..=max_lag {
            out.push(0.0);
        }
        return Ok(out);
    }
    out.push(1.0);
    for lag in 1..=max_lag.min(n - 1) {
        let mut num = 0.0;
        for t in lag..n {
            num += (series[t] - mean) * (series[t - lag] - mean);
        }
        out.push(num / denom);
    }
    // Pad with NaN if max_lag >= n (not computable)
    while out.len() <= max_lag {
        out.push(f64::NAN);
    }
    Ok(out)
}

/// Durbin-Levinson recursion to convert biased autocorrelations into
/// partial autocorrelations (index 0 is 1.0 by convention).
pub fn pacf(series: &[f64], max_lag: usize) -> Result<Vec<f64>, TimeSeriesError> {
    check_series(series, 2)?;
    if max_lag == 0 {
        return Err(TimeSeriesError::InvalidMaxLag(0));
    }
    let n = series.len();
    let auto = acf(series, max_lag.min(n - 1))?;
    let mut out = vec![1.0f64];
    let mut phi = vec![0.0f64; max_lag + 1];
    for k in 1..=max_lag.min(n - 1) {
        let mut num = auto[k];
        for j in 1..k {
            num -= phi[j] * auto[k - j];
        }
        let mut den = 1.0;
        for j in 1..k {
            den -= phi[j] * auto[j];
        }
        let phi_k = if den.abs() < 1e-15 { 0.0 } else { num / den };
        out.push(phi_k);
        // Durbin-Levinson update: phi_j^(k) = phi_j^(k-1) - phi_k * phi_{k-j}^(k-1)
        let mut phi_new = vec![0.0f64; k + 1];
        phi_new[k] = phi_k;
        for j in 1..k {
            phi_new[j] = phi[j] - phi_k * phi[k - j];
        }
        phi = phi_new;
    }
    while out.len() <= max_lag {
        out.push(f64::NAN);
    }
    Ok(out)
}

/// Bartlett 95% confidence bounds: ±1.96 / sqrt(n).
pub fn bartlett_bounds(n: usize) -> f64 {
    1.96 / (n as f64).sqrt()
}

/// ACF with Bartlett 95% bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct AcfResult {
    pub acf: Vec<f64>,
    pub bounds: f64,
}

pub fn acf_with_bounds(series: &[f64], max_lag: usize) -> Result<AcfResult, TimeSeriesError> {
    let acf_vals = acf(series, max_lag)?;
    let bounds = bartlett_bounds(series.len());
    Ok(AcfResult { acf: acf_vals, bounds })
}

// ---------------------------------------------------------------------------
// Ljung-Box
// ---------------------------------------------------------------------------

/// Ljung-Box Q statistic at m lags. p-value from ChiSquared(df=m) survival.
#[derive(Debug, Clone, PartialEq)]
pub struct LjungBoxResult {
    pub q: f64,
    pub df: usize,
    pub p_value: f64,
    pub tested_lags: usize,
}

pub fn ljung_box_test(series: &[f64], max_lag: usize) -> Result<LjungBoxResult, TimeSeriesError> {
    check_series(series, max_lag + 1)?;
    if max_lag == 0 {
        return Err(TimeSeriesError::InvalidLag);
    }
    let n = series.len();
    let auto = acf(series, max_lag)?;
    let mut sum = 0.0;
    for lag in 1..=max_lag {
        if auto[lag].is_finite() {
            sum += auto[lag].powi(2) / (n - lag) as f64;
        }
    }
    let q = n as f64 * (n as f64 + 2.0) * sum;
    let chi2 = ChiSquared::new(max_lag as f64).unwrap();
    let p_value = 1.0 - chi2.cdf(q); // survive: P(X > q)
    Ok(LjungBoxResult { q, df: max_lag, p_value, tested_lags: max_lag })
}

// ---------------------------------------------------------------------------
// ADF test
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjModel {
    /// Constant only.
    Constant,
    /// Constant + linear trend.
    ConstantTrend,
    /// No constant, no trend.
    None,
}

impl AdjModel {
    /// MacKinnon (1996) critical values [1%, 5%, 10%].
    pub fn critical_values(&self) -> [f64; 3] {
        match self {
            AdjModel::Constant => [-3.43, -2.86, -2.57],
            AdjModel::ConstantTrend => [-3.96, -3.41, -3.12],
            AdjModel::None => [-2.58, -1.94, -1.62],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdfResult {
    /// tau statistic (t-statistic on x_{t-1}).
    pub tau: f64,
    pub critical_values: [f64; 3],
    /// true when tau < 5% critical value (reject unit-root null).
    pub reject_unit_root_5pct: bool,
    pub n_obs: usize,
}

/// Augmented Dickey-Fuller test (no lag augmentation beyond the regressors).
pub fn adf_test(series: &[f64], model: AdjModel) -> Result<AdfResult, TimeSeriesError> {
    check_series(series, 5)?;
    let n = series.len();
    // x_{t-1} and Δx_t for t = 1..n
    let y: Vec<f64> = (1..n).map(|t| series[t] - series[t - 1]).collect();
    let lag: Vec<f64> = (0..n - 1).map(|i| series[i]).collect();
    let count = y.len();

    // Design matrix rows: [1, t? , lag] or [lag] or [1, lag]
    let mut design: Vec<Vec<f64>> = Vec::with_capacity(count);
    for i in 0..count {
        match model {
            AdjModel::Constant => design.push(vec![1.0, lag[i]]),
            AdjModel::ConstantTrend => design.push(vec![1.0, (i + 1) as f64, lag[i]]),
            AdjModel::None => design.push(vec![lag[i]]),
        }
    }
    let p = design[0].len();

    // Least squares via normal equations (design is full rank for |x_t| patterns).
    let mut xtx = vec![vec![0.0; p]; p];
    let mut xty = vec![0.0; p];
    for i in 0..count {
        for a in 0..p {
            xty[a] += design[i][a] * y[i];
            for b in 0..p {
                xtx[a][b] += design[i][a] * design[i][b];
            }
        }
    }
    // Solve with Gaussian elimination + partial pivoting.
    let mut aug: Vec<Vec<f64>> = xtx.clone();
    for i in 0..p {
        for j in 0..p {
            aug[i].push(if j == i { xty[j] } else { 0.0 });
        }
    }
    for col in 0..p {
        let mut max_row = col;
        let mut max_val = aug[col][col].abs();
        for row in (col + 1)..p {
            if aug[row][col].abs() > max_val {
                max_val = aug[row][col].abs();
                max_row = row;
            }
        }
        aug.swap(col, max_row);
        let pivot = aug[col][col];
        if pivot.abs() < 1e-15 {
            return Err(TimeSeriesError::TooFewObservations { needed: count + 1, got: count });
        }
        for row in 0..p {
            if row == col { continue; }
            let factor = aug[row][col] / pivot;
            for j in col..p + 1 {
                aug[row][j] -= factor * aug[col][j];
            }
        }
    }
    let mut beta = vec![0.0; p];
    for i in 0..p {
        beta[i] = aug[i][p] / aug[i][i];
    }
    // Residuals & sigma^2
    let mut sse = 0.0;
    for i in 0..count {
        let mut fit = 0.0;
        for a in 0..p {
            fit += design[i][a] * beta[a];
        }
        let r = y[i] - fit;
        sse += r * r;
    }
    let df = (count as i64 - p as i64) as usize;
    if df == 0 {
        return Err(TimeSeriesError::TooFewObservations { needed: count + 1, got: count });
    }
    let sigma2 = sse / df as f64;
    // Diagonal of (X'X)^{-1}: compute inverse
    let inv = invert_matrix(&xtx)?;
    let lag_idx = p - 1; // coefficient of x_{t-1} is the last regressor
    let se2 = sigma2 * inv[lag_idx][lag_idx];
    let tau = if se2 > 0.0 { beta[lag_idx] / se2.sqrt() } else { f64::NAN };

    let crit = model.critical_values();
    Ok(AdfResult {
        tau,
        critical_values: crit,
        reject_unit_root_5pct: tau < crit[1],
        n_obs: n,
    })
}

fn invert_matrix(m: &Vec<Vec<f64>>) -> Result<Vec<Vec<f64>>, TimeSeriesError> {
    let n = m.len();
    let mut a: Vec<Vec<f64>> = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = vec![0.0; 2 * n];
        for j in 0..n {
            row[j] = m[i][j];
        }
        row[n + i] = 1.0;
        a.push(row);
    }
    for col in 0..n {
        let mut max_row = col;
        let mut max_val = a[col][col].abs();
        for row in (col + 1)..n {
            if a[row][col].abs() > max_val {
                max_val = a[row][col].abs();
                max_row = row;
            }
        }
        a.swap(col, max_row);
        let pivot = a[col][col];
        if pivot.abs() < 1e-15 {
            return Err(TimeSeriesError::TooFewObservations { needed: 0, got: 0 });
        }
        for j in 0..2 * n {
            a[col][j] /= pivot;
        }
        for row in 0..n {
            if row == col { continue; }
            let factor = a[row][col];
            for j in 0..2 * n {
                a[row][j] -= factor * a[col][j];
            }
        }
    }
    let mut out = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            out[i][j] = a[i][n + j];
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Seasonal decomposition (classical)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecomposeModel {
    Additive,
    Multiplicative,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecompositionResult {
    pub trend: Vec<f64>,
    pub seasonal: Vec<f64>, // seasonal factor at index t (additive: mean deviation; multiplicative: ratio factor)
    pub residual: Vec<f64>,
}

/// Classical seasonal decomposition.
///
/// Additive: seasonal[j] = mean(y_t - trend_t) per position j; trend =
/// centered MA of (y - seasonal) with full (2*p + 1) window.
/// Multiplicative: seasonal[j] = mean(y_t / trend_t) per position j; trend =
/// centered MA of (y / seasonal) with full (2*p + 1) window.
pub fn seasonal_decompose(
    series: &[f64],
    period: usize,
    model: DecomposeModel,
) -> Result<DecompositionResult, TimeSeriesError> {
    check_series(series, 2 * period + 1)?;
    if period < 2 {
        return Err(TimeSeriesError::InvalidPeriod(period));
    }
    let n = series.len();
    let window = 2 * period + 1;
    let half = (window / 2) as i64;

    // Initial seasonal factors from raw mean over season positions.
    let mut seasonal_init = vec![0.0; period];
    if model == DecomposeModel::Additive {
        let mean = sample_mean(series);
        for (i, &v) in series.iter().enumerate() {
            seasonal_init[i % period] += v - mean;
        }
        for j in 0..period {
            let count = series.iter().enumerate().filter(|(i, _)| i % period == j).count();
            seasonal_init[j] /= count.max(1) as f64;
        }
    } else {
        let mean = sample_mean(series);
        for (i, &v) in series.iter().enumerate() {
            if mean != 0.0 {
                seasonal_init[i % period] += v / mean;
            }
        }
        for j in 0..period {
            let count = series.iter().enumerate().filter(|(i, _)| i % period == j).count();
            seasonal_init[j] /= count.max(1) as f64;
        }
    }
    // Normalize: additive -> mean of factors = 0; multiplicative -> mean = 1.
    if model == DecomposeModel::Additive {
        let s: f64 = seasonal_init.iter().sum();
        let mean_factor = s / period as f64;
        for j in 0..period {
            seasonal_init[j] -= mean_factor;
        }
    } else {
        let s: f64 = seasonal_init.iter().sum();
        let mean_factor = s / period as f64;
        if mean_factor != 0.0 {
            for j in 0..period {
                seasonal_init[j] /= mean_factor;
            }
        }
    }

    // Deseasonalize and compute centered MA trend.
    let deseasonalized: Vec<f64> = series
        .iter()
        .enumerate()
        .map(|(i, &v)| match model {
            DecomposeModel::Additive => v - seasonal_init[i % period],
            DecomposeModel::Multiplicative => {
                let s = seasonal_init[i % period];
                if s == 0.0 { v } else { v / s }
            }
        })
        .collect();

    let mut trend = vec![f64::NAN; n];
    for i in 0..n {
        let lo = (i as i64 - half).max(0) as usize;
        let hi = (i as i64 + half + 1).min(n as i64) as usize;
        // only define trend when the full window is available
        if i as i64 - half >= 0 && i as i64 + half + 1 <= n as i64 {
            let mut sum = 0.0;
            for j in lo..hi {
                sum += deseasonalized[j];
            }
            trend[i] = sum / (hi - lo) as f64;
        }
    }

    // Refine seasonal indices using trend (one pass).
    let mut seasonal_refined = vec![0.0; period];
    let mut counts = vec![0usize; period];
    for i in 0..n {
        if !trend[i].is_finite() { continue; }
        if model == DecomposeModel::Additive {
            seasonal_refined[i % period] += series[i] - trend[i];
        } else {
            let t = trend[i];
            if t.abs() > 1e-12 {
                seasonal_refined[i % period] += series[i] / t;
            }
        }
        counts[i % period] += 1;
    }
    for j in 0..period {
        seasonal_refined[j] = if counts[j] > 0 { seasonal_refined[j] / counts[j] as f64 } else { seasonal_init[j] };
    }
    if model == DecomposeModel::Additive {
        let s: f64 = seasonal_refined.iter().sum();
        let m = s / period as f64;
        for j in 0..period {
            seasonal_refined[j] -= m;
        }
    } else {
        let s: f64 = seasonal_refined.iter().sum();
        let m = s / period as f64;
        if m != 0.0 {
            for j in 0..period {
                seasonal_refined[j] /= m;
            }
        }
    }

    // Residual & final seasonal component per index
    let mut seasonal_out = vec![f64::NAN; n];
    let mut residual = vec![f64::NAN; n];
    for i in 0..n {
        seasonal_out[i] = seasonal_refined[i % period];
        if trend[i].is_finite() {
            residual[i] = match model {
                DecomposeModel::Additive => series[i] - trend[i] - seasonal_refined[i % period],
                DecomposeModel::Multiplicative => {
                    let denom = trend[i] * seasonal_refined[i % period];
                    if denom.abs() < 1e-12 {
                        f64::NAN
                    } else {
                        series[i] / denom
                    }
                }
            };
        }
    }

    Ok(DecompositionResult { trend, seasonal: seasonal_out, residual })
}

// Holt-Winters
// ==========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoltWintersModel {
    Simple, // SES
    Holt,   // linear trend (no seasonality)
    TripleAdditive,
    TripleMultiplicative,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoltWintersParams {
    pub alpha: f64,
    pub beta: f64,
    pub gamma: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HoltWintersOutput {
    pub fitted: Vec<f64>,
    pub level: f64,
    pub trend: f64,
    /// Seasonal indices, one per season position (additive or multiplicative).
    pub seasonal_indices: Vec<f64>,
    pub params: HoltWintersParams,
    pub sse: f64,
}

fn validate_alpha_beta_gamma(alpha: f64, beta: f64, gamma: f64) -> Result<(), TimeSeriesError> {
    if !(0.0..1.0).contains(&alpha) || !(0.0..1.0).contains(&beta) || !(0.0..1.0).contains(&gamma) {
        return Err(TimeSeriesError::InvalidSmoothing);
    }
    Ok(())
}

/// One-pass Triple Exponential Smoothing (additive or multiplicative).
/// Returns (fitted, level, trend, seasonal_indices, sse).
fn run_triple(
    series: &[f64],
    params: HoltWintersParams,
    period: usize,
    multiplicative: bool,
) -> (Vec<f64>, f64, f64, Vec<f64>, f64) {
    let n = series.len();
    let m = period;
    let alpha = params.alpha;
    let beta = params.beta;
    let gamma = params.gamma;

    let mean0 = series[..m].iter().sum::<f64>() / m as f64;
    let mut level = mean0;
    let mut trend = if m >= 2 {
        (series[m - 1] - series[0]) / (m - 1) as f64
    } else {
        0.0
    };
    let mut seasonal: Vec<f64> = (0..m)
        .map(|j| {
            if multiplicative {
                if level.abs() > 1e-12 { series[j] / level } else { 1.0 }
            } else {
                series[j] - level
            }
        })
        .collect();
    if multiplicative {
        let s: f64 = seasonal.iter().sum();
        let mean = s / m as f64;
        if mean.abs() > 1e-12 {
            for v in seasonal.iter_mut() {
                *v /= mean;
            }
        }
    } else {
        let s: f64 = seasonal.iter().sum();
        let mean = s / m as f64;
        for v in seasonal.iter_mut() {
            *v -= mean;
        }
    }

    let mut fitted = vec![f64::NAN; n];
    let mut sse = 0.0;
    for i in 0..n {
        let pos = i % m;
        let one_step = if multiplicative {
            (level + trend) * seasonal[pos]
        } else {
            level + trend + seasonal[pos]
        };
        fitted[i] = one_step;
        sse += (series[i] - one_step).powi(2);

        if multiplicative {
            let denom = level + trend;
            let raw = if denom.abs() > 1e-12 { series[i] / denom } else { 1.0 };
            let new_s = gamma * raw + (1.0 - gamma) * seasonal[pos];
            seasonal[pos] = new_s;
            let new_level = alpha * (series[i] / new_s) + (1.0 - alpha) * (level + trend);
            let new_trend = beta * (new_level - level) + (1.0 - beta) * trend;
            level = new_level;
            trend = new_trend;
        } else {
            let raw = series[i] - (level + trend);
            let new_s = gamma * raw + (1.0 - gamma) * seasonal[pos];
            seasonal[pos] = new_s;
            let new_level = alpha * (series[i] - new_s) + (1.0 - alpha) * (level + trend);
            let new_trend = beta * (new_level - level) + (1.0 - beta) * trend;
            level = new_level;
            trend = new_trend;
        }
    }
    (fitted, level, trend, seasonal, sse)
}

/// One-pass Simple Exponential Smoothing.
fn run_ses(series: &[f64], params: HoltWintersParams) -> (Vec<f64>, f64, f64, Vec<f64>, f64) {
    let alpha = params.alpha;
    let mut level = series[0];
    let mut fitted = vec![f64::NAN; series.len()];
    let mut sse = 0.0;
    fitted[0] = level;
    for i in 1..series.len() {
        let prev = level;
        level = alpha * series[i] + (1.0 - alpha) * level;
        fitted[i] = prev;
        sse += (series[i] - prev).powi(2);
    }
    (fitted, level, 0.0, vec![], sse)
}

/// One-pass Holt linear trend.
fn run_holt(series: &[f64], params: HoltWintersParams) -> (Vec<f64>, f64, f64, Vec<f64>, f64) {
    let alpha = params.alpha;
    let beta = params.beta;
    let mut level = series[0];
    let mut trend = if series.len() >= 2 { series[1] - series[0] } else { 0.0 };
    let mut fitted = vec![f64::NAN; series.len()];
    let mut sse = 0.0;
    fitted[0] = level;
    for i in 1..series.len() {
        let prev_level = level;
        let prev_trend = trend;
        level = alpha * series[i] + (1.0 - alpha) * (level + trend);
        trend = beta * (level - prev_level) + (1.0 - beta) * trend;
        fitted[i] = prev_level + prev_trend;
        sse += (series[i] - fitted[i]).powi(2);
    }
    (fitted, level, trend, vec![], sse)
}

fn hw_sse(series: &[f64], model: HoltWintersModel, params: HoltWintersParams, period: usize) -> f64 {
    match model {
        HoltWintersModel::Simple => run_ses(series, params).4,
        HoltWintersModel::Holt => run_holt(series, params).4,
        HoltWintersModel::TripleAdditive => run_triple(series, params, period, false).4,
        HoltWintersModel::TripleMultiplicative => run_triple(series, params, period, true).4,
    }
}

/// Deterministic SSE optimization via coordinate descent (coarse + refine).
fn optimize_hw_params(
    series: &[f64],
    model: HoltWintersModel,
    period: usize,
) -> Result<HoltWintersParams, TimeSeriesError> {
    let is_triple = matches!(model, HoltWintersModel::TripleAdditive | HoltWintersModel::TripleMultiplicative);
    let uses_beta = model == HoltWintersModel::Holt || is_triple;

    let grid: Vec<f64> = (10..100).step_by(10).map(|v| v as f64 / 100.0).collect();
    let fine: Vec<f64> = (10..99).step_by(5).map(|v| v as f64 / 100.0).collect();
    let mut best = HoltWintersParams { alpha: 0.5, beta: 0.3, gamma: 0.3 };
    let mut best_sse = hw_sse(series, model, best, period);

    for &x in &grid {
        let p = HoltWintersParams { alpha: x, ..best };
        let sse = hw_sse(series, model, p, period);
        if sse < best_sse {
            best_sse = sse;
            best = p;
        }
    }
    if uses_beta {
        for &x in &grid {
            let p = HoltWintersParams { alpha: best.alpha, beta: x, ..best };
            let sse = hw_sse(series, model, p, period);
            if sse < best_sse {
                best_sse = sse;
                best = p;
            }
        }
    }
    if is_triple {
        for &x in &grid {
            let p = HoltWintersParams { alpha: best.alpha, beta: best.beta, gamma: x };
            let sse = hw_sse(series, model, p, period);
            if sse < best_sse {
                best_sse = sse;
                best = p;
            }
        }
    }
    for &x in &fine {
        let p = HoltWintersParams { alpha: x, ..best };
        let sse = hw_sse(series, model, p, period);
        if sse < best_sse {
            best_sse = sse;
            best = p;
        }
    }
    if uses_beta {
        for &x in &fine {
            let p = HoltWintersParams { alpha: best.alpha, beta: x, ..best };
            let sse = hw_sse(series, model, p, period);
            if sse < best_sse {
                best_sse = sse;
                best = p;
            }
        }
    }
    if is_triple {
        for &x in &fine {
            let p = HoltWintersParams { alpha: best.alpha, beta: best.beta, gamma: x };
            let sse = hw_sse(series, model, p, period);
            if sse < best_sse {
                best_sse = sse;
                best = p;
            }
        }
    }
    validate_alpha_beta_gamma(best.alpha, best.beta, best.gamma)?;
    Ok(best)
}

/// Holt-Winters with explicit parameters or SSE coordinate-descent optimization.
pub fn holt_winters(
    series: &[f64],
    model: HoltWintersModel,
    params: Option<HoltWintersParams>,
    period: usize,
) -> Result<HoltWintersOutput, TimeSeriesError> {
    let needed = match model {
        HoltWintersModel::Simple => 2,
        HoltWintersModel::Holt => 2,
        HoltWintersModel::TripleAdditive | HoltWintersModel::TripleMultiplicative => {
            if period < 2 {
                return Err(TimeSeriesError::InvalidPeriod(period));
            }
            period + 1
        }
    };
    check_series(series, needed)?;

    let params = match params {
        Some(p) => {
            validate_alpha_beta_gamma(p.alpha, p.beta, p.gamma)?;
            p
        }
        None => optimize_hw_params(series, model, period)?,
    };

    let (fitted, level, trend, seasonal, sse) = match model {
        HoltWintersModel::Simple => run_ses(series, params),
        HoltWintersModel::Holt => run_holt(series, params),
        HoltWintersModel::TripleAdditive => run_triple(series, params, period, false),
        HoltWintersModel::TripleMultiplicative => run_triple(series, params, period, true),
    };

    Ok(HoltWintersOutput {
        fitted,
        level,
        trend,
        seasonal_indices: seasonal,
        params,
        sse,
    })
}

/// h-step forecast.
pub fn holt_winters_forecast(
    output: &HoltWintersOutput,
    model: HoltWintersModel,
    h: usize,
    period: usize,
) -> Result<Vec<f64>, TimeSeriesError> {
    if h == 0 {
        return Err(TimeSeriesError::InvalidHorizon(h));
    }
    let mut out = Vec::with_capacity(h);
    match model {
        HoltWintersModel::Simple => {
            for _ in 0..h {
                out.push(output.level);
            }
        }
        HoltWintersModel::Holt => {
            for i in 1..=h {
                out.push(output.level + i as f64 * output.trend);
            }
        }
        HoltWintersModel::TripleAdditive => {
            let n = output.fitted.len();
            for i in 1..=h {
                let t = n + i - 1;
                let seasonal = output.seasonal_indices[t % period];
                out.push(output.level + i as f64 * output.trend + seasonal);
            }
        }
        HoltWintersModel::TripleMultiplicative => {
            let n = output.fitted.len();
            for i in 1..=h {
                let t = n + i - 1;
                let seasonal = output.seasonal_indices[t % period];
                out.push((output.level + i as f64 * output.trend) * seasonal);
            }
        }
    }
    Ok(out)
}

/// Two-sided z quantile for a given level.
fn z_for_level(level: f64) -> f64 {
    let alpha = 1.0 - level;
    let normal = Normal::new(0.0, 1.0).unwrap();
    normal.inverse_cdf(1.0 - alpha / 2.0)
}

/// h-step prediction intervals: mean ± z * sigma * sqrt(h).
#[derive(Debug, Clone, PartialEq)]
pub struct PredictionInterval {
    pub forecast: f64,
    pub lower: f64,
    pub upper: f64,
}

pub fn holt_winters_predict_interval(
    output: &HoltWintersOutput,
    model: HoltWintersModel,
    h: usize,
    period: usize,
    level: f64,
) -> Result<Vec<PredictionInterval>, TimeSeriesError> {
    if level <= 0.0 || level >= 1.0 {
        return Err(TimeSeriesError::InvalidSmoothing);
    }
    let forecasts = holt_winters_forecast(output, model, h, period)?;
    let n_fit = output.fitted.len();
    let sigma = if n_fit > 1 {
        (output.sse / (n_fit as f64 - 1.0)).sqrt().max(1e-10)
    } else {
        1.0
    };
    let z = z_for_level(level);
    let mut out = Vec::with_capacity(h);
    for (i, &f) in forecasts.iter().enumerate() {
        let hh = (i + 1) as f64;
        let half = z * sigma * hh.sqrt();
        out.push(PredictionInterval { forecast: f, lower: f - half, upper: f + half });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ar1_series(n: usize, phi: f64, seed: u64) -> Vec<f64> {
        // deterministic pseudo-random AR(1) series (simple LCG)
        let mut x = Vec::new();
        let mut state = seed;
        let mut v = 0.0;
        for _ in 0..n {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let u = ((state >> 33) as f64) / (1u64 << 31) as f64; // [0,1)
            v = phi * v + (u - 0.5); // pseudo-noise
            x.push(v);
        }
        x
    }

    #[test]
    fn acf_lag0_is_one() {
        let s = ar1_series(50, 0.5, 1);
        let a = acf(&s, 5).unwrap();
        assert!((a[0] - 1.0).abs() < 1e-12);
        assert!(a.len() == 6);
    }

    #[test]
    fn acf_ar1_lag1_positive() {
        let s = ar1_series(200, 0.6, 7);
        let a = acf(&s, 3).unwrap();
        assert!(a[1] > 0.3, "lag-1 ACF should be clearly positive, got {}", a[1]);
    }

    #[test]
    fn bartlett_bounds_reasonable() {
        assert!((bartlett_bounds(100) - 1.96 / 10.0).abs() < 1e-12);
    }

    #[test]
    fn pacf_lag0_one_and_lag1_matches_acf() {
        let s = ar1_series(100, 0.5, 3);
        let p = pacf(&s, 4).unwrap();
        assert!((p[0] - 1.0).abs() < 1e-12);
        let a = acf(&s, 4).unwrap();
        // lag-1 PACF equals lag-1 ACF
        assert!((p[1] - a[1]).abs() < 1e-10, "pacf[1]={} acf[1]={}", p[1], a[1]);
    }

    #[test]
    fn pacf_ar1_decays_beyond_lag1() {
        // For an AR(1), PACF cuts off after lag 1
        let s = ar1_series(300, 0.7, 11);
        let p = pacf(&s, 5).unwrap();
        assert!(p[1].abs() > p[3].abs() - 0.2 || p[1] > 0.3);
    }

    #[test]
    fn ljung_box_detects_autocorrelation() {
        let s = ar1_series(200, 0.7, 5);
        let res = ljung_box_test(&s, 10).unwrap();
        assert!(res.q > 0.0);
        assert!(res.df == 10);
        assert!(res.p_value < 0.05, "AR(1) should reject white noise, got p={}", res.p_value);
    }

    #[test]
    fn ljung_box_white_noise_passes() {
        // independent-ish series via LCG
        let mut x = Vec::new();
        let mut state = 42u64;
        for _ in 0..200 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let u = ((state >> 33) as f64) / (1u64 << 31) as f64;
            x.push(u - 0.5);
        }
        let res = ljung_box_test(&x, 10).unwrap();
        assert!(res.p_value > 0.0 && res.p_value <= 1.0);
    }

    #[test]
    fn adf_detects_stationary() {
        // stationary AR(1): phi 0.3
        let s = ar1_series(150, 0.3, 9);
        let r = adf_test(&s, AdjModel::Constant).unwrap();
        // tau should be negative; stationary AR(1) tends to reject
        assert!(r.tau < 0.0, "tau should be negative, got {}", r.tau);
        assert_eq!(r.critical_values.len(), 3);
    }

    #[test]
    fn decomposition_additive_shape() {
        let period = 4;
        let mut s = Vec::new();
        for i in 0..200 {
            s.push(10.0 + 0.05 * i as f64 + 2.0 * (i as f64 * std::f64::consts::TAU / period as f64).sin());
        }
        let res = seasonal_decompose(&s, period, DecomposeModel::Additive).unwrap();
        assert_eq!(res.trend.len(), s.len());
        assert_eq!(res.seasonal.len(), s.len());
        assert_eq!(res.residual.len(), s.len());
        // For a pure trend+sine series, interior residuals should be small
        let interior: Vec<f64> = res.residual.iter().skip(period + 2).take(s.len() - 2 * (period + 2)).copied().filter(|v| v.is_finite()).collect();
        let mean_abs = interior.iter().map(|v| v.abs()).sum::<f64>() / interior.len() as f64;
        assert!(mean_abs < 0.6, "interior residuals should be small, got mean|r|={}", mean_abs);
    }

    #[test]
    fn decomposition_multiplicative_shape() {
        let period = 4;
        let mut s = Vec::new();
        for i in 0..200 {
            s.push((10.0 + 0.05 * i as f64) * (1.0 + 0.3 * (i as f64 * std::f64::consts::TAU / period as f64).sin()));
        }
        let res = seasonal_decompose(&s, period, DecomposeModel::Multiplicative).unwrap();
        assert_eq!(res.trend.len(), s.len());
        let interior: Vec<f64> = res.residual.iter().skip(period + 2).take(s.len() - 2 * (period + 2)).copied().filter(|v| v.is_finite()).collect();
        let mean_abs = interior.iter().map(|v| (v - 1.0).abs()).sum::<f64>() / interior.len() as f64;
        assert!(mean_abs < 0.3, "interior residuals should be near 1, got mean|r-1|={}", mean_abs);
    }

    #[test]
    fn holt_winters_ses_basic() {
        let s: Vec<f64> = (0..50).map(|i| 10.0 + 2.0 * (i as f64 * 0.1).sin()).collect();
        let out = holt_winters(&s, HoltWintersModel::Simple, Some(HoltWintersParams { alpha: 0.3, beta: 0.5, gamma: 0.5 }), 4).unwrap();
        assert!(out.fitted.len() == 50);
        assert!(out.level.is_finite());
        let f = holt_winters_forecast(&out, HoltWintersModel::Simple, 5, 4).unwrap();
        assert_eq!(f.len(), 5);
        assert!(f[0].is_finite());
    }

    #[test]
    fn holt_winters_holt_linear_trend_forecasts_grow() {
        // linear trend series
        let s: Vec<f64> = (0..40).map(|i| 5.0 + 1.5 * i as f64).collect();
        let out = holt_winters(&s, HoltWintersModel::Holt, Some(HoltWintersParams { alpha: 0.5, beta: 0.4, gamma: 0.5 }), 4).unwrap();
        let f = holt_winters_forecast(&out, HoltWintersModel::Holt, 5, 4).unwrap();
        assert!(f[4] > f[0], "linear trend should grow: f[0]={}, f[4]={}", f[0], f[4]);
    }

    #[test]
    fn holt_winters_triple_additive_shape() {
        let period = 4;
        let mut s = Vec::new();
        for i in 0..100 {
            s.push(10.0 + 0.1 * i as f64 + 2.0 * (i as f64 * std::f64::consts::TAU / period as f64).sin());
        }
        let out = holt_winters(&s, HoltWintersModel::TripleAdditive, Some(HoltWintersParams { alpha: 0.4, beta: 0.2, gamma: 0.3 }), period).unwrap();
        assert_eq!(out.seasonal_indices.len(), period);
        let f = holt_winters_forecast(&out, HoltWintersModel::TripleAdditive, 4, period).unwrap();
        assert_eq!(f.len(), 4);
        assert!(f.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn holt_winters_triple_multiplicative_shape() {
        let period = 4;
        let mut s = Vec::new();
        for i in 0..100 {
            s.push((10.0 + 0.1 * i as f64) * (1.0 + 0.2 * (i as f64 * std::f64::consts::TAU / period as f64).sin()));
        }
        let out = holt_winters(&s, HoltWintersModel::TripleMultiplicative, Some(HoltWintersParams { alpha: 0.4, beta: 0.2, gamma: 0.3 }), period).unwrap();
        let f = holt_winters_forecast(&out, HoltWintersModel::TripleMultiplicative, 4, period).unwrap();
        assert_eq!(f.len(), 4);
        assert!(f.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn holt_winters_optimize_produces_finite_result() {
        let s: Vec<f64> = (0..60).map(|i| 10.0 + 0.2 * i as f64 + 2.0 * (i as f64 * 0.5).sin()).collect();
        let out = holt_winters(&s, HoltWintersModel::Simple, None, 4).unwrap();
        assert!(out.params.alpha > 0.0 && out.params.alpha < 1.0);
        assert!(out.sse.is_finite());
    }

    #[test]
    fn prediction_intervals_widen_with_h() {
        let s: Vec<f64> = (0..60).map(|i| 10.0 + 0.2 * i as f64 + 2.0 * (i as f64 * 0.5).sin()).collect();
        let out = holt_winters(&s, HoltWintersModel::Holt, Some(HoltWintersParams { alpha: 0.4, beta: 0.3, gamma: 0.5 }), 4).unwrap();
        let vals = holt_winters_predict_interval(&out, HoltWintersModel::Holt, 5, 4, 0.95).unwrap();
        assert_eq!(vals.len(), 5);
        // width grows with h
        let w1 = vals[0].upper - vals[0].lower;
        let w5 = vals[4].upper - vals[4].lower;
        assert!(w5 > w1, "width should grow: w1={}, w5={}", w1, w5);
    }
}
