//! OLS residual diagnostics (GPL-3.0-or-later).
//!
//! Computes per-row fitted values, raw residuals, hat-matrix diagonal
//! leverage, standardized residuals, externally studentized residuals,
//! Cook's distance and normal Q-Q theoretical quantiles for an OLS fit.
//! Every diagnostic row carries its `RowId`; no implicit reordering is
//! applied to per-row diagnostics. Q-Q points are sorted by observed
//! standardized residual (rank order) and carry the `RowId` of the row
//! they came from.
//!
//! Definitions (n = observations, p = parameters, dof = n - p,
//! s^2 = RSS / dof):
//! - leverage `h_ii = x_i^T (X^T X)^{-1} x_i`
//! - standardized residual `r_i / sqrt(s^2 * (1 - h_ii))`
//! - externally studentized residual `r_i / sqrt((RSS - r_i^2/(1 - h_ii)) / dof)`
//! - Cook's distance `D_i = (r_i^2 / (p * s^2)) * (h_ii / (1 - h_ii)^2)`
//! - Q-Q theoretical quantile `Phi^{-1}((i - 0.5) / n)` for the sorted
//!   standardized residuals `r_(1) <= ... <= r_(n)`

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::householder;
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::triangular_solve;
use faer::reborrow::*;
use faer::{Conj, Mat, Par};
use leap_core::{LeapError, RowId};
use statrs::distribution::{ContinuousCDF, Normal};

/// Input to the diagnostics routine: one observation per `row_ids` entry.
#[derive(Debug, Clone)]
pub struct DiagnosticsInput {
    /// Stable logical row identity for each observation (length n).
    pub row_ids: Vec<RowId>,
    /// Response values (length n).
    pub y: Vec<f64>,
    /// Design matrix, n rows x p columns (intercept column included as needed).
    pub design: Vec<Vec<f64>>,
}

/// One per-row diagnostic record.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticRow {
    pub row_id: RowId,
    /// Predicted response `x_i^T beta`.
    pub fitted: f64,
    /// Raw residual `y_i - fitted_i`.
    pub raw_residual: f64,
    /// Hat-matrix diagonal element `h_ii`.
    pub leverage: f64,
    /// `raw / sqrt(s^2 * (1 - h_ii))`.
    pub standardized_residual: f64,
    /// Externally studentized residual (see module docs).
    pub studentized_residual: f64,
    /// Cook's distance for this row.
    pub cooks_distance: f64,
}

/// One normal Q-Q point. `theoretical` is the standard normal quantile at
/// rank `i` (`(i - 0.5) / n`); points are ordered by the observed
/// standardized residual, ascending.
#[derive(Debug, Clone, PartialEq)]
pub struct QqPoint {
    pub row_id: RowId,
    pub theoretical: f64,
    pub standardized_residual: f64,
}

/// Full per-row and aggregate diagnostics output.
#[derive(Debug, Clone, PartialEq)]
pub struct ResidualDiagnostics {
    /// Number of observations used.
    pub n_used: usize,
    /// Number of model parameters (columns of the design).
    pub p: usize,
    /// Residual sum of squares.
    pub rss: f64,
    /// Residual standard error `sqrt(rss / (n - p))`.
    pub residual_sd: f64,
    /// Total leverage trace, `sum_i h_ii` (equals p for a full-rank fit).
    pub leverage_trace: f64,
    /// Per-row diagnostics, aligned with the input order.
    pub rows: Vec<DiagnosticRow>,
    /// Q-Q points in sorted standardized-residual order.
    pub q_q: Vec<QqPoint>,
}

/// Compute OLS residual diagnostics.
///
/// # Errors
/// Returns `LeapError::InvalidInput` for inconsistent or non-finite inputs,
/// `LeapError::InsufficientData` for degenerate inputs, and `LeapError::Numerical`
/// for rank-deficient designs or zero residual variance.
pub fn residual_diagnostics(input: &DiagnosticsInput) -> Result<ResidualDiagnostics, LeapError> {
    let n = input.y.len();
    if input.row_ids.len() != n || input.design.len() != n {
        return Err(LeapError::InvalidInput(
            "row_ids, y and design must have equal length".to_string(),
        ));
    }
    if n < 2 {
        return Err(LeapError::InsufficientData(
            "need at least 2 observations".to_string(),
        ));
    }
    if input.design.iter().any(|r| r.is_empty()) {
        return Err(LeapError::InvalidInput(
            "design rows must not be empty".to_string(),
        ));
    }
    let p = input.design[0].len();
    if input.design.iter().any(|r| r.len() != p) {
        return Err(LeapError::InvalidInput(
            "design rows must all have the same width".to_string(),
        ));
    }
    if n <= p {
        return Err(LeapError::InsufficientData(
            "need more observations than parameters (n > p)".to_string(),
        ));
    }
    if input.y.iter().any(|v| !v.is_finite())
        || input.design.iter().flatten().any(|v| !v.is_finite())
    {
        return Err(LeapError::InvalidInput(
            "non-finite values in inputs".to_string(),
        ));
    }

    let rank = n.min(p);
    let blocksize = qr_factor::recommended_blocksize::<f64>(n, p);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(n, p, blocksize, Par::Seq, Default::default()),
        householder::apply_block_householder_sequence_transpose_on_the_left_in_place_scratch::<f64>(
            n,
            blocksize,
            1,
        ),
    ]));
    let mut stack = MemStack::new(&mut mem);

    let mut qr = Mat::from_fn(n, p, |i, j| input.design[i][j]);
    let mut h_factor = Mat::zeros(blocksize, rank);
    qr_factor::qr_in_place(
        qr.as_mut(),
        h_factor.as_mut(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    );

    // Check full column rank: diagonal of R (top p rows) must be nonzero.
    let tol = f64::EPSILON * (p as f64).max(1.0);
    for j in 0..p {
        if qr[(j, j)].abs() <= tol {
            return Err(LeapError::Numerical(format!(
                "design matrix is rank deficient (diagonal element R[{j},{j}] = {})",
                qr[(j, j)]
            )));
        }
    }

    // Solve for beta: apply H^T to y, then triangular solve on R.
    let mut rhs = Mat::from_fn(n, 1, |i, _| input.y[i]);
    householder::apply_block_householder_sequence_transpose_on_the_left_in_place_with_conj(
        qr.as_ref(),
        h_factor.as_ref(),
        Conj::Yes,
        rhs.as_mut(),
        Par::Seq,
        stack.rb_mut(),
    );
    rhs.truncate(rank, 1);
    triangular_solve::solve_upper_triangular_in_place(
        qr.as_ref().split_at_row(rank).0,
        rhs.as_mut(),
        Par::Seq,
    );

    let beta: Vec<f64> = (0..p)
        .map(|j| if j < rank { rhs[(j, 0)] } else { 0.0 })
        .collect();

    // Fitted values, raw residuals and RSS.
    let mut rss = 0.0;
    let mut fitted = Vec::with_capacity(n);
    let mut raw = Vec::with_capacity(n);
    for i in 0..n {
        let f: f64 = (0..p).map(|j| input.design[i][j] * beta[j]).sum();
        let r = input.y[i] - f;
        fitted.push(f);
        raw.push(r);
        rss += r * r;
    }

    let dof = (n - p) as f64;
    let s2 = rss / dof;
    if s2 <= 0.0 || !s2.is_finite() {
        return Err(LeapError::Numerical(
            "residual variance is degenerate (zero or non-finite)".to_string(),
        ));
    }
    let residual_sd = s2.sqrt();

    // Leverage: h_ii = ||R^{-T} x_i||^2 (full rank). R^T is lower triangular.
    let r_upper = Mat::from_fn(p, p, |i, j| if j >= i { qr[(i, j)] } else { 0.0 });
    let r_transpose = Mat::from_fn(p, p, |i, j| if j <= i { r_upper[(j, i)] } else { 0.0 });
    let leverage: Vec<f64> = (0..n)
        .map(|i| {
            let mut h_rhs = Mat::from_fn(p, 1, |j, _| input.design[i][j]);
            triangular_solve::solve_lower_triangular_in_place(
                r_transpose.as_ref(),
                h_rhs.as_mut(),
                Par::Seq,
            );
            (0..p).map(|j| h_rhs[(j, 0)] * h_rhs[(j, 0)]).sum::<f64>()
        })
        .collect();
    let leverage_trace = leverage.iter().sum::<f64>();

    let mut rows = Vec::with_capacity(n);
    for i in 0..n {
        let h = leverage[i];
        let (standardized, studentized, cooks) = if h < 1.0 && (1.0 - h).is_finite() {
            let denom_sq = s2 * (1.0 - h);
            let std_resid = if denom_sq > 0.0 {
                raw[i] / denom_sq.sqrt()
            } else {
                f64::NAN
            };
            let rss_i = rss - raw[i] * raw[i] / (1.0 - h);
            let ext = if rss_i > 0.0 {
                raw[i] / (rss_i / dof).sqrt()
            } else {
                f64::NAN
            };
            let d = (raw[i] * raw[i] / (p as f64 * s2)) * (h / (1.0 - h).powi(2));
            (std_resid, ext, d)
        } else {
            (f64::NAN, f64::NAN, f64::NAN)
        };
        rows.push(DiagnosticRow {
            row_id: input.row_ids[i],
            fitted: fitted[i],
            raw_residual: raw[i],
            leverage: h,
            standardized_residual: standardized,
            studentized_residual: studentized,
            cooks_distance: cooks,
        });
    }

    // Normal Q-Q: sort by observed standardized residual ascending,
    // keeping the RowId alignment.
    let normal = Normal::new(0.0, 1.0).expect("standard normal parameters are valid");
    let mut sorted: Vec<(usize, f64)> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (i, r.standardized_residual))
        .filter(|(_, s)| s.is_finite())
        .collect();
    sorted.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let mq = sorted.len();
    let q_q: Vec<QqPoint> = sorted
        .into_iter()
        .enumerate()
        .map(|(rank, (i, s))| QqPoint {
            row_id: rows[i].row_id,
            theoretical: normal.inverse_cdf((rank as f64 + 0.5) / mq as f64),
            standardized_residual: s,
        })
        .collect();

    Ok(ResidualDiagnostics {
        n_used: n,
        p,
        rss,
        residual_sd,
        leverage_trace,
        rows,
        q_q,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic synthetic design: intercept + single predictor.
    fn make_input(ys: &[f64]) -> DiagnosticsInput {
        let n = ys.len();
        let mut row_ids = Vec::new();
        let mut design = Vec::new();
        for i in 0..n {
            let x = (i as f64) - (n as f64 - 1.0) / 2.0;
            row_ids.push(RowId(i as u64 + 1));
            design.push(vec![1.0, x]);
        }
        DiagnosticsInput {
            row_ids,
            y: ys.to_vec(),
            design,
        }
    }

    #[test]
    fn trace_of_hat_is_p_with_intercept() {
        // y = 2 + 3x + small deterministic "noise"
        let n = 25;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                2.0 + 3.0 * x + 0.5 * (x * 1.7).sin()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        assert!((out.leverage_trace - 2.0).abs() < 1e-10);
        assert!((out.p as f64 - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn sum_of_residuals_zero_with_intercept() {
        let n = 20;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                1.5 + 0.8 * x + 0.3 * (x * 0.9 + 1.0).cos()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        let sum_r: f64 = out.rows.iter().map(|r| r.raw_residual).sum();
        assert!(sum_r.abs() < 1e-10);
    }

    #[test]
    fn leverage_bounded_in_unit_interval() {
        let n = 30;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                2.0 + 3.0 * x + 0.4 * (x * 0.7).cos()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        for r in &out.rows {
            assert!(r.leverage >= 0.0 - 1e-10 && r.leverage <= 1.0 + 1e-10,
                "leverage {} out of bounds", r.leverage);
        }
    }

    #[test]
    fn row_id_alignment_preserved() {
        let n = 12;
        let ys: Vec<f64> = (0..n).map(|i| 2.0 + 0.5 * (i as f64) + 0.1 * (i as f64).sin()).collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        assert_eq!(out.rows.len(), n);
        for (i, r) in out.rows.iter().enumerate() {
            assert_eq!(r.row_id, input.row_ids[i]);
        }
        // Q-Q points carry valid row ids, sorted by observed residual.
        assert_eq!(out.q_q.len(), n);
        for w in out.q_q.windows(2) {
            assert!(w[0].standardized_residual <= w[1].standardized_residual + 1e-12);
        }
        let set: std::collections::BTreeSet<RowId> = out.rows.iter().map(|r| r.row_id).collect();
        for p in &out.q_q {
            assert!(set.contains(&p.row_id));
        }
    }

    #[test]
    fn cooks_distance_flags_high_leverage_outlier() {
        // Base data with one high-leverage outlier at the far end.
        let n = 30;
        let mut ys = Vec::new();
        for i in 0..n {
            let x = (i as f64) - (n as f64 - 1.0) / 2.0;
            let noise = 0.05 * (x * 1.3 + 0.7).sin();
            ys.push(2.0 + 3.0 * x + noise);
        }
        // Outlier: far right, anomalous y.
        let outlier_idx = n - 1;
        ys[outlier_idx] += 12.0;

        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        let mut max_d = 0.0_f64;
        let mut max_idx = 0usize;
        for (i, r) in out.rows.iter().enumerate() {
            if r.cooks_distance > max_d {
                max_d = r.cooks_distance;
                max_idx = i;
            }
        }
        assert_eq!(max_idx, outlier_idx);
        assert!(max_d > 1.0, "expected influential outlier, got D={max_d}");
    }

    #[test]
    fn q_q_theoretical_normal_quantiles() {
        let n = 25;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                1.0 + 2.0 * x + 0.2 * (x * 1.1).sin()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        assert_eq!(out.q_q.len(), n);
        // Theoretical quantiles are symmetric: min theoretical < 0, max > 0.
        assert!(out.q_q[0].theoretical < 0.0);
        assert!(out.q_q[n - 1].theoretical > 0.0);
        // First and last should be roughly -1.96-ish for n=25? Just check range.
        assert!(out.q_q[0].theoretical > -4.0);
        assert!(out.q_q[n - 1].theoretical < 4.0);
        // Sorted standardized residuals are non-decreasing.
        for w in out.q_q.windows(2) {
            assert!(w[0].standardized_residual <= w[1].standardized_residual + 1e-12);
        }
    }

    #[test]
    fn exact_line_gives_numerically_zero_residuals() {
        let n = 6;
        let ys: Vec<f64> = (0..n).map(|i| 1.0 + 2.0 * (i as f64)).collect();
        let input = make_input(&ys);
        let result = residual_diagnostics(&input).unwrap();
        assert!(result.rss < 1e-12);
        assert!(result.rows.iter().all(|r| r.raw_residual.abs() < 1e-6));
    }

    #[test]
    fn rank_deficient_design_rejected() {
        // Duplicate column -> rank deficient
        let row_ids = vec![RowId(1), RowId(2), RowId(3), RowId(4), RowId(5)];
        let y = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let design = vec![
            vec![1.0, 2.0, 4.0],
            vec![1.0, 2.0, 4.0],
            vec![1.0, 1.0, 2.0],
            vec![1.0, 1.0, 2.0],
            vec![1.0, 0.5, 1.0],
        ];
        // col3 == 2 * col2 exactly for all rows -> rank deficient
        let result = residual_diagnostics(&DiagnosticsInput { row_ids, y, design });
        assert!(result.is_err());
    }

    #[test]
    fn rss_and_residual_sd_match_definition() {
        let n = 15;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                1.0 + 1.5 * x + 0.3 * (x * 0.8).cos() + 0.1 * (i as f64).sin()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        let rss_check: f64 = out.rows.iter().map(|r| r.raw_residual.powi(2)).sum();
        assert!((out.rss - rss_check).abs() < 1e-10);
        let dof = (15 - 2) as f64;
        assert!((out.residual_sd - (out.rss / dof).sqrt()).abs() < 1e-12);
    }

    #[test]
    fn cooks_distance_is_nonnegative_for_normal_data() {
        let n = 20;
        let ys: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i as f64) - (n as f64 - 1.0) / 2.0;
                1.0 + 2.0 * x + 0.25 * (x * 0.6).sin()
            })
            .collect();
        let input = make_input(&ys);
        let out = residual_diagnostics(&input).unwrap();
        for r in &out.rows {
            assert!(r.cooks_distance >= 0.0);
        }
    }
}
