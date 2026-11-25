//! Design of experiments and Response Surface Methodology (GPL-3.0-or-later).
//!
//! Supports:
//! - Central composite designs (CCC rotatable alpha=(2^k)^0.25, CCF face-
//!   centered alpha=1.0, CCI inscribed alpha=1/sqrt(k)): full factorial +
//!   2k axial + configurable center points. Runs are shuffled with a seeded
//!   SplitMix64 Fisher-Yates pass so the same seed always yields the same
//!   order and a different seed a different order (documented choice for the
//!   inscribed radius).
//! - Box-Behnken designs for k=3,4,5: for every factor pair, the four
//!   (+/-1, +/-1) sign combinations with the remaining factors at zero, plus
//!   configurable replicated center points. Seeded shuffle likewise.
//! - `fit_rsm_quadratic`: intercept + linear + two-factor interactions (2FI)
//!   + pure quadratic terms, fitted by rank-checked Householder QR (faer).
//!   ANOVA table, lack-of-fit F-test from replicated center points
//!   (pure error within center groups vs. lack-of-fit residual), R^2 / adj-R^2,
//!   coded and (when center/step provided) natural predictions.
//! - `canonical_analysis`: stationary point x_s = -0.5 B^{-1} b (B symmetric,
//!   diagonal = pure quadratic coefficients, off-diagonal = 2FI/2), symmetric
//!   eigendecomposition via faer, classification Maximum / Minimum /
//!   SaddlePoint / Ridge (flat direction when any eigenvalue is numerically
//!   zero).
//!
//! Conventions:
//! - All predictors are in coded units (-1..1 range for factoral/axial
//!   points). Natural conversions require an explicit center and step.
//! - Missing/non-finite rows are rejected, never silently dropped.
//! - Rank-deficient designs are a structured error, never a pseudoinverse.

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::householder;
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::triangular_solve;
use faer::reborrow::*;
use faer::{Conj, Mat, Par};
use statrs::distribution::{ContinuousCDF, FisherSnedecor};

use leap_core::LeapError;

// ---------------------------------------------------------------------------
// Seeded RNG (SplitMix64) — deterministic, no external dependency.

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform f64 in [0, 1).
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

/// Deterministic Fisher-Yates shuffle driven by SplitMix64.
fn seeded_shuffle(rows: &mut Vec<Vec<f64>>, seed: u64) {
    let mut rng = SplitMix64::new(seed);
    for i in (1..rows.len()).rev() {
        let j = (rng.next_f64() * (i + 1) as f64) as usize;
        let j = j.min(i);
        rows.swap(i, j);
    }
}

// ---------------------------------------------------------------------------
// Central composite designs

/// Central composite design variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CcdType {
    /// Rotatable: alpha = (2^k)^0.25 (the orthogonal-rotation convention).
    Rotatable,
    /// Face-centered: alpha = 1.0 (all points inside the fractional cube).
    FaceCentered,
    /// Inscribed: alpha = 1/sqrt(k) (axial points strictly inside the cube).
    Inscribed,
}

/// A generated central composite design.
#[derive(Debug, Clone, PartialEq)]
pub struct CcdDesign {
    /// Coded run points, one row per run (after seeded shuffle).
    pub points: Vec<Vec<f64>>,
    /// Axial radius alpha used.
    pub alpha: f64,
    /// Variant used.
    pub kind: CcdType,
}

/// Axial radius for the rotatable convention.
pub fn rotatable_alpha(k: usize) -> f64 {
    (2f64.powi(k as i32)).powf(0.25)
}

/// Axial radius for an inscribed design (documented convention: 1/sqrt(k)).
pub fn inscribed_alpha(k: usize) -> f64 {
    1.0 / (k as f64).sqrt()
}

/// Build a central composite design with seeded run-order shuffling.
///
/// `center_points` is the number of replicate coded-origin runs. `seed`
/// drives the deterministic Fisher-Yates shuffle of the run order; the same
/// seed always yields the same design, a different seed a different order
/// (the set of points is invariant).
///
/// # Errors
/// `InvalidInput` if `k < 1` or `center_points` is inconsistent with `k`.
pub fn central_composite_design(
    k: usize,
    kind: CcdType,
    center_points: usize,
    seed: u64,
) -> Result<CcdDesign, LeapError> {
    if k < 1 {
        return Err(LeapError::InvalidInput("k must be >= 1".to_string()));
    }
    let alpha = match kind {
        CcdType::Rotatable => rotatable_alpha(k),
        CcdType::FaceCentered => 1.0,
        CcdType::Inscribed => inscribed_alpha(k),
    };

    let mut rows: Vec<Vec<f64>> = Vec::with_capacity((1 << k) + 2 * k + center_points);
    // Full 2^k factorial at +/-1.
    for i in 0..(1usize << k) {
        let mut row = vec![0.0; k];
        for (j, v) in row.iter_mut().enumerate() {
            *v = if (i >> j) & 1 == 1 { 1.0 } else { -1.0 };
        }
        rows.push(row);
    }
    // 2k axial points.
    for j in 0..k {
        for sign in [1.0_f64, -1.0_f64] {
            let mut row = vec![0.0; k];
            row[j] = sign * alpha;
            rows.push(row);
        }
    }
    // Center points.
    for _ in 0..center_points {
        rows.push(vec![0.0; k]);
    }

    seeded_shuffle(&mut rows, seed);

    Ok(CcdDesign {
        points: rows,
        alpha,
        kind,
    })
}

// ---------------------------------------------------------------------------
// Box-Behnken designs

/// Box-Behnken design for k = 3, 4 or 5 factors with center points.
///
/// Each non-center point has exactly two coordinates at +/-1 and the rest at
/// zero (one point per sign combination per factor pair: 4 * C(k, 2) points).
/// Runs are shuffled with `seed` for determinism.
///
/// # Errors
/// `InvalidInput` if `k` is not in {3, 4, 5}.
pub fn box_behnken_design(k: usize, center_points: usize, seed: u64) -> Result<Vec<Vec<f64>>, LeapError> {
    if !matches!(k, 3 | 4 | 5) {
        return Err(LeapError::InvalidInput(format!(
            "box-behnken design supports k = 3, 4 or 5, got {k}"
        )));
    }
    let mut rows: Vec<Vec<f64>> = Vec::new();
    for i in 0..k {
        for j in (i + 1)..k {
            for sign_i in [1.0_f64, -1.0_f64] {
                for sign_j in [1.0_f64, -1.0_f64] {
                    let mut row = vec![0.0; k];
                    row[i] = sign_i;
                    row[j] = sign_j;
                    rows.push(row);
                }
            }
        }
    }
    for _ in 0..center_points {
        rows.push(vec![0.0; k]);
    }
    seeded_shuffle(&mut rows, seed);
    Ok(rows)
}

// ---------------------------------------------------------------------------
// RSM quadratic fit

/// Terms in the quadratic RSM model (fixed order): intercept, k linear,
/// C(k,2) two-factor interactions, k pure quadratics.
/// `n_terms(k) = 1 + k + C(k,2) + k`.
pub fn term_names(k: usize) -> Vec<String> {
    let mut names = vec!["Intercept".to_string()];
    for j in 0..k {
        names.push(format!("x{}", j + 1));
    }
    for i in 0..k {
        for j in (i + 1)..k {
            names.push(format!("x{}x{}", i + 1, j + 1));
        }
    }
    for j in 0..k {
        names.push(format!("x{}^2", j + 1));
    }
    names
}

pub fn n_terms(k: usize) -> usize {
    1 + k + k * (k - 1) / 2 + k
}

/// Build the quadratic design matrix (coded units).
fn quadratic_matrix(x: &[Vec<f64>]) -> (Vec<Vec<f64>>, usize) {
    let k = x[0].len();
    let p = 1 + k + k * (k - 1) / 2 + k;
    let mut m = vec![vec![0.0; p]; x.len()];
    for (i, row) in x.iter().enumerate() {
        m[i][0] = 1.0;
        for j in 0..k {
            m[i][1 + j] = row[j];
        }
        let mut col = 1 + k;
        for a in 0..k {
            for b in (a + 1)..k {
                m[i][col] = row[a] * row[b];
                col += 1;
            }
        }
        for j in 0..k {
            m[i][1 + k + k * (k - 1) / 2 + j] = row[j].powi(2);
        }
    }
    (m, p)
}

/// ANOVA summary for the full quadratic model.
#[derive(Debug, Clone, PartialEq)]
pub struct AnovaTable {
    /// Sum of squares attributable to the full model.
    pub ss_regression: f64,
    pub df_regression: usize,
    pub ms_regression: f64,
    /// F-statistic for the model.
    pub f_stat: f64,
    /// Right-tail p-value for the F-statistic.
    pub p_value: f64,
    pub ss_residual: f64,
    pub df_residual: usize,
    pub ms_residual: f64,
    pub ss_total: f64,
    pub df_total: usize,
    pub r_squared: f64,
    pub adjusted_r_squared: f64,
}

/// Lack-of-fit comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct LackOfFit {
    /// SS for lack of fit.
    pub ss_lof: f64,
    pub df_lof: usize,
    pub ms_lof: f64,
    /// Pure error SS from replicated center points.
    pub ss_pure_error: f64,
    pub df_pure_error: usize,
    pub ms_pure_error: f64,
    /// F statistic for lack of fit.
    pub f_stat: f64,
    /// Right-tail p-value.
    pub p_value: f64,
}

/// Input for the quadratic RSM fit.
#[derive(Debug, Clone)]
pub struct QuadraticSpec<'a> {
    /// Coded predictor rows (length n, each of length k).
    pub x: &'a [Vec<f64>],
    /// Response values (length n).
    pub y: &'a [f64],
    /// Natural-scale center per factor (length k). Required for natural
    /// predictions; `None` skips natural predictions.
    pub center: Option<&'a [f64]>,
    /// Natural-scale step (delta) per factor (length k). Required for natural
    /// predictions.
    pub step: Option<&'a [f64]>,
}

/// Result of a quadratic RSM fit.
#[derive(Debug, Clone, PartialEq)]
pub struct QuadraticFitResult {
    /// Term names in fixed order (see `term_names`).
    pub term_names: Vec<String>,
    /// Coefficients in the same order as `term_names`.
    pub coefficients: Vec<f64>,
    pub n_used: usize,
    pub p_params: usize,
    pub anova: AnovaTable,
    /// `None` when there are no replicated center points (df_pure == 0).
    pub lack_of_fit: Option<LackOfFit>,
    /// Residual standard error sqrt(RSS / (n - p)).
    pub residual_sd: f64,
    /// Coded-space predictions, aligned with `x`.
    pub predicted_coded: Vec<f64>,
    /// Natural-space predictions when center/step were provided (aligned
    /// with `x`). Null otherwise.
    pub predicted_natural: Option<Vec<f64>>,
}

/// Pointwise evaluation of the fitted quadratic at coded coordinates.
pub fn evaluate_quadratic(coefficients: &[f64], x: &[f64]) -> f64 {
    let k = x.len();
    let mut pred = coefficients[0];
    for j in 0..k {
        pred += coefficients[1 + j] * x[j];
    }
    let mut col = 1 + k;
    for a in 0..k {
        for b in (a + 1)..k {
            pred += coefficients[col] * x[a] * x[b];
            col += 1;
        }
    }
    let pure_start = 1 + k + k * (k - 1) / 2;
    for j in 0..k {
        pred += coefficients[pure_start + j] * x[j] * x[j];
    }
    pred
}

/// Fit intercept + linear + 2FI + pure quadratic terms via QR.
///
/// # Errors
/// `InvalidInput` for shape/finiteness problems; `InsufficientData` if n <= p;
/// `Numerical` for a rank-deficient design.
pub fn fit_rsm_quadratic(spec: &QuadraticSpec) -> Result<QuadraticFitResult, LeapError> {
    let n = spec.y.len();
    if n == 0 {
        return Err(LeapError::InsufficientData("no rows".to_string()));
    }
    if spec.x.len() != n {
        return Err(LeapError::InvalidInput("x and y length mismatch".to_string()));
    }
    let k = spec.x[0].len();
    if k < 1 {
        return Err(LeapError::InvalidInput("no factors".to_string()));
    }
    if spec.x.iter().any(|row| row.len() != k) {
        return Err(LeapError::InvalidInput(
            "all design rows must have the same factor count".to_string(),
        ));
    }
    if let Some(c) = spec.center {
        if c.len() != k {
            return Err(LeapError::InvalidInput(
                "center length must match factor count".to_string(),
            ));
        }
    }
    if let Some(s) = spec.step {
        if s.len() != k {
            return Err(LeapError::InvalidInput(
                "step length must match factor count".to_string(),
            ));
        }
        if s.iter().any(|&v| !v.is_finite() || v <= 0.0) {
            return Err(LeapError::InvalidInput(
                "step values must be finite and positive".to_string(),
            ));
        }
    }
    if (spec.center.is_some()) != (spec.step.is_some()) {
        return Err(LeapError::InvalidInput(
            "center and step must be provided together for natural predictions".to_string(),
        ));
    }
    if let Some(c) = spec.center {
        if !c.iter().all(|v| v.is_finite()) {
            return Err(LeapError::InvalidInput("center values must be finite".to_string()));
        }
    }
    let finite = spec.y.iter().all(|v| v.is_finite())
        && spec.x.iter().all(|row| row.iter().all(|v| v.is_finite()));
    if !finite {
        return Err(LeapError::InvalidInput(
            "y and all design entries must be finite".to_string(),
        ));
    }

    let p = n_terms(k);
    if n <= p {
        return Err(LeapError::InsufficientData(format!(
            "only {} rows for {} parameters",
            n, p
        )));
    }

    let (design, _) = quadratic_matrix(spec.x);

    // Householder QR solve (mirrors ols.rs rank-checking approach).
    let m = n;
    let rank = m.min(p);
    let blocksize = qr_factor::recommended_blocksize::<f64>(m, p);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(m, p, blocksize, Par::Seq, Default::default()),
        householder::apply_block_householder_sequence_transpose_on_the_left_in_place_scratch::<f64>(
            m,
            blocksize,
            1,
        ),
    ]));
    let mut stack = MemStack::new(&mut mem);

    let mut qr = Mat::from_fn(m, p, |i, j| design[i][j]);
    let mut h_factor = Mat::zeros(blocksize, rank);
    qr_factor::qr_in_place(
        qr.as_mut(),
        h_factor.as_mut(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    );

    let mut diag_r = vec![0.0f64; rank];
    for i in 0..rank {
        diag_r[i] = qr[(i, i)].abs();
    }
    let s_max = diag_r.iter().copied().fold(0.0f64, f64::max);
    if s_max <= 0.0 {
        return Err(LeapError::Numerical("zero-rank design matrix".to_string()));
    }
    let tol = f64::EPSILON * (m.max(p) as f64) * s_max;
    let eff_rank = diag_r.iter().filter(|&&d| d > tol).count();
    if eff_rank < p {
        return Err(LeapError::Numerical(format!(
            "rank deficient design matrix: effective rank {} < {} parameters",
            eff_rank, p
        )));
    }

    let mut rhs = Mat::zeros(m, 1);
    for (i, &v) in spec.y.iter().enumerate() {
        rhs[(i, 0)] = v;
    }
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
    let beta: Vec<f64> = (0..p).map(|i| if i < rank { rhs[(i, 0)] } else { 0.0 }).collect();

    // Fitted values, residuals.
    let mut fitted = vec![0.0; n];
    let mut rss = 0.0;
    for i in 0..n {
        let pred = (0..p).map(|j| design[i][j] * beta[j]).sum::<f64>();
        fitted[i] = pred;
        rss += (spec.y[i] - pred).powi(2);
    }

    let ybar = spec.y.iter().sum::<f64>() / n as f64;
    let tss: f64 = spec.y.iter().map(|&v| (v - ybar).powi(2)).sum();
    let ss_reg = tss - rss;
    let df_reg = p - 1;
    let df_resid = n - p;
    let ms_reg = ss_reg / df_reg as f64;
    let ms_resid = rss / df_resid as f64;

    let (f_stat, p_value) = if ms_resid == 0.0 {
        if ms_reg == 0.0 { (0.0, 1.0) } else { (f64::INFINITY, 0.0) }
    } else {
        let f = ms_reg / ms_resid;
        let dist = FisherSnedecor::new(df_reg as f64, df_resid as f64)
            .expect("degrees of freedom are positive");
        (f, dist.sf(f))
    };

    let r_squared = if tss > 0.0 { ss_reg / tss } else { 0.0 };
    let adj_r_squared = 1.0 - (1.0 - r_squared) * (n - 1) as f64 / df_resid as f64;

    let anova = AnovaTable {
        ss_regression: ss_reg,
        df_regression: df_reg,
        ms_regression: ms_reg,
        f_stat,
        p_value,
        ss_residual: rss,
        df_residual: df_resid,
        ms_residual: ms_resid,
        ss_total: tss,
        df_total: n - 1,
        r_squared,
        adjusted_r_squared: adj_r_squared,
    };

    // Lack of fit from replicated center points (coded-origin rows).
    // One group: every coded-origin row. Within-group sums of squares are the
    // pure error; the rest of the residual is lack of fit.
    let center_rows: Vec<usize> = (0..n)
        .filter(|&i| spec.x[i].iter().all(|&v| v.abs() < 1e-12))
        .collect();

    let lack_of_fit = if center_rows.len() < 2 {
        None
    } else {
        let gmean = center_rows.iter().map(|&i| spec.y[i]).sum::<f64>() / center_rows.len() as f64;
        let mut ss_pure = 0.0;
        for &i in &center_rows {
            ss_pure += (spec.y[i] - gmean).powi(2);
        }
        let df_pure = center_rows.len() - 1;
        let ss_lof = (rss - ss_pure).max(0.0);
        let df_lof = df_resid.saturating_sub(df_pure);
        if df_pure == 0 || df_lof == 0 {
            None
        } else {
            let ms_lof = ss_lof / df_lof as f64;
            let ms_pure = ss_pure / df_pure as f64;
            let (f_lof, p_lof) = if ms_pure == 0.0 {
                if ms_lof == 0.0 {
                    (0.0, 1.0)
                } else {
                    (f64::INFINITY, 0.0)
                }
            } else {
                let f = ms_lof / ms_pure;
                let dist = FisherSnedecor::new(df_lof as f64, df_pure as f64)
                    .expect("degrees of freedom are positive");
                (f, dist.sf(f))
            };
            Some(LackOfFit {
                ss_lof,
                df_lof,
                ms_lof,
                ss_pure_error: ss_pure,
                df_pure_error: df_pure,
                ms_pure_error: ms_pure,
                f_stat: f_lof,
                p_value: p_lof,
            })
        }
    };

    // Natural predictions: the model is only defined in coded units, so a
    // natural prediction evaluated at the natural coordinate of a row
    // (z = center + step * x_coded, then z back-transformed as (z - center)/step
    // == x_coded) equals the coded prediction. We still exercise the full
    // conversion path so the relationship is documented and tested.
    let predicted_natural = match (spec.center, spec.step) {
        (Some(center), Some(step)) => Some(
            spec
                .x
                .iter()
                .map(|row| {
                    let nat: Vec<f64> = row
                        .iter()
                        .zip(center.iter())
                        .zip(step.iter())
                        .map(|((&x, &c), &s)| c + x * s)
                        .collect();
                    let coded_back: Vec<f64> = nat
                        .iter()
                        .zip(center.iter())
                        .zip(step.iter())
                        .map(|((&z, &c), &s)| (z - c) / s)
                        .collect();
                    evaluate_quadratic(&beta, &coded_back)
                })
                .collect(),
        ),
        _ => None,
    };

    Ok(QuadraticFitResult {
        term_names: term_names(k),
        coefficients: beta,
        n_used: n,
        p_params: p,
        anova,
        lack_of_fit,
        residual_sd: (rss / df_resid as f64).max(0.0).sqrt(),
        predicted_coded: fitted,
        predicted_natural,
    })
}

// ---------------------------------------------------------------------------
// Canonical analysis

/// Classification of the stationary point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    /// All eigenvalues < 0 (negative definite).
    Maximum,
    /// All eigenvalues > 0 (positive definite).
    Minimum,
    /// Strictly mixed signs.
    SaddlePoint,
    /// At least one numerically zero eigenvalue (flat direction).
    Ridge,
}

/// Result of the canonical (stationary-point) analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalAnalysisResult {
    /// Stationary point in coded coordinates (x_s = -0.5 B^{-1} b). For Ridge
    /// classifications this is the least-norm (minimum-norm) stationary
    /// point along the range of B.
    pub stationary_point: Vec<f64>,
    /// Eigenvalues of B (faer convention: ascending).
    pub eigenvalues: Vec<f64>,
    /// Eigenvectors of B: `eigenvectors[j]` is the eigenvector associated
    /// with `eigenvalues[j]` (the j-th column of faer's eigenvector matrix).
    pub eigenvectors: Vec<Vec<f64>>,
    pub classification: Classification,
    /// Functional value at the stationary point.
    pub f_stationary: f64,
}

/// Assemble the symmetric quadratic-form matrix B from fitted coefficients.
///
/// f(x) = c0 + b^T x + x^T B x where B_ii = pure quadratic coefficient and
/// B_ij = 2FI coefficient / 2 (i != j). Returns (B matrix, linear-gradient vector b).
fn quadratic_form_matrix(coefficients: &[f64], k: usize) -> (Vec<Vec<f64>>, Vec<f64>) {
    let mut b = vec![0.0; k];
    for j in 0..k {
        b[j] = coefficients[1 + j];
    }
    let mut bmat = vec![vec![0.0; k]; k];
    let mut col = 1 + k;
    for a in 0..k {
        for bcol in (a + 1)..k {
            bmat[a][bcol] = 0.5 * coefficients[col];
            bmat[bcol][a] = 0.5 * coefficients[col];
            col += 1;
        }
    }
    let pure_start = 1 + k + k * (k - 1) / 2;
    for j in 0..k {
        bmat[j][j] = coefficients[pure_start + j];
    }
    (bmat, b)
}

/// Canonical analysis of a fitted quadratic RSM model.
///
/// The stationary point solves B x_s = -0.5 b. The symmetric matrix B is
/// diagonalized via faer's self-adjoint EVD (lower triangular half of the
/// matrix is accessed). Eigenvalues and their eigenvectors are returned in
/// faer's original (ascending) order.
///
/// Classification:
/// - every |λ| > tol: Minimum (all λ > 0) / Maximum (all λ < 0) / SaddlePoint
///   (mixed).
/// - any |λ| <= tol: Ridge (flat direction; stationary point reported is the
///   least-norm solution along the range of B).
///
/// # Errors
/// `InvalidInput` for inconsistent `coefficients`/`k` or non-finite values;
/// `Numerical` if the eigendecomposition fails.
pub fn canonical_analysis(
    coefficients: &[f64],
    k: usize,
) -> Result<CanonicalAnalysisResult, LeapError> {
    if k < 1 {
        return Err(LeapError::InvalidInput("k must be >= 1".to_string()));
    }
    if coefficients.len() != n_terms(k) {
        return Err(LeapError::InvalidInput(format!(
            "expected {} coefficients for k={}, got {}",
            n_terms(k),
            k,
            coefficients.len()
        )));
    }
    if coefficients.iter().any(|v| !v.is_finite()) {
        return Err(LeapError::InvalidInput(
            "coefficients must be finite".to_string(),
        ));
    }

    let (bmat, b) = quadratic_form_matrix(coefficients, k);

    use faer::linalg::evd::{self, ComputeEigenvectors};

    let params = faer::Spec::default();
    let par = Par::Seq;
    let mut scratch_buf = MemBuffer::new(evd::self_adjoint_evd_scratch::<f64>(
        k,
        ComputeEigenvectors::Yes,
        par,
        params,
    ));
    let mut stack = MemStack::new(&mut scratch_buf);

    let mut s_mat = Mat::zeros(k, k);
    let mut u_mat = Mat::zeros(k, k);
    let mut a_mat = Mat::zeros(k, k);
    for i in 0..k {
        for j in 0..k {
            a_mat[(i, j)] = bmat[i][j];
        }
    }
    evd::self_adjoint_evd(
        a_mat.as_ref(),
        s_mat.as_mut().diagonal_mut(),
        Some(u_mat.as_mut()),
        par,
        stack.rb_mut(),
        params,
    )
    .map_err(|e| LeapError::Numerical(format!("eigendecomposition failed: {e:?}")))?;

    let mut eigenvalues: Vec<f64> = (0..k).map(|i| s_mat[(i, i)]).collect();
    eigenvalues.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let s_max = eigenvalues.iter().copied().fold(0.0f64, f64::max);
    let tol = f64::EPSILON * 10.0 * s_max.max(1.0);

    // Reorder (eigenvectors must stay paired with their eigenvalues).
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|&a, &b| {
        s_mat[(a, a)]
            .partial_cmp(&s_mat[(b, b)])
            .unwrap()
    });
    let mut eig_sorted = vec![0.0; k];
    let mut u_sorted = vec![vec![0.0; k]; k];
    for (slot, &src) in order.iter().enumerate() {
        eig_sorted[slot] = s_mat[(src, src)];
        for i in 0..k {
            u_sorted[slot][i] = u_mat[(i, src)];
        }
    }
    eigenvalues = eig_sorted;

    // Stationary point: x_s = sum_j (-0.5 * (b^T v_j) / λ_j) * v_j
    // over the nonzero-eigenvalue (range-of-B) directions; flat directions
    // get coefficient zero (least-norm solution).
    let mut stationary = vec![0.0; k];
    let mut zero_count = 0usize;
    for j in 0..k {
        let lam = eigenvalues[j];
        if lam.abs() <= tol {
            zero_count += 1;
            continue;
        }
        let mut b_j = 0.0;
        for i in 0..k {
            b_j += b[i] * u_sorted[j][i];
        }
        let coef = -0.5 * b_j / lam;
        for i in 0..k {
            stationary[i] += coef * u_sorted[j][i];
        }
    }

    let classification = if zero_count > 0 {
        Classification::Ridge
    } else {
        let mut pos = 0usize;
        let mut neg = 0usize;
        for &lam in &eigenvalues {
            if lam > tol {
                pos += 1;
            } else {
                neg += 1;
            }
        }
        if pos == k {
            Classification::Minimum
        } else if neg == k {
            Classification::Maximum
        } else {
            Classification::SaddlePoint
        }
    };

    let mut f_stationary = coefficients[0];
    for j in 0..k {
        f_stationary += coefficients[1 + j] * stationary[j];
    }
    let mut col = 1 + k;
    for a in 0..k {
        for b_ in (a + 1)..k {
            f_stationary += coefficients[col] * stationary[a] * stationary[b_];
            col += 1;
        }
    }
    let pure_start = 1 + k + k * (k - 1) / 2;
    for j in 0..k {
        f_stationary += coefficients[pure_start + j] * stationary[j] * stationary[j];
    }

    Ok(CanonicalAnalysisResult {
        stationary_point: stationary,
        eigenvalues,
        eigenvectors: u_sorted,
        classification,
        f_stationary,
    })
}

// ---------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;

    fn tol(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps
    }

    // --- CCD ---

    #[test]
    fn ccd_rotatable_counts_and_alpha() {
        let d = central_composite_design(3, CcdType::Rotatable, 5, 42).unwrap();
        let alpha = rotatable_alpha(3);
        assert!(tol(d.alpha, alpha, 1e-12));
        assert!(tol(d.alpha, 8f64.powf(0.25), 1e-12));
        // 2^3 factorial + 6 axial + 5 centers.
        assert_eq!(d.points.len(), 8 + 6 + 5);
        let mut axial = 0;
        let mut centers = 0;
        let mut factorial = 0;
        for row in &d.points {
            let nz = row.iter().filter(|&&v| v.abs() > 1e-12).count();
            if row.iter().all(|&v| v == 0.0) {
                centers += 1;
            } else if nz == 1 {
                axial += 1;
                assert!(tol(row.iter().find(|&&v| v.abs() > 1e-12).unwrap().abs(), alpha, 1e-12));
            } else {
                factorial += 1;
                assert!(row.iter().all(|&v| v.abs() == 1.0));
            }
        }
        assert_eq!(factorial, 8);
        assert_eq!(axial, 6);
        assert_eq!(centers, 5);
    }

    #[test]
    fn ccd_fcc_and_inscribed_radii() {
        let ccf = central_composite_design(2, CcdType::FaceCentered, 3, 7).unwrap();
        assert!(tol(ccf.alpha, 1.0, 1e-15));
        assert_eq!(ccf.points.len(), 4 + 4 + 3);

        let cci = central_composite_design(4, CcdType::Inscribed, 2, 7).unwrap();
        assert!(tol(cci.alpha, 1.0 / 4f64.sqrt(), 1e-12));
        assert_eq!(cci.points.len(), 16 + 8 + 2);
    }

    #[test]
    fn ccd_seed_determinism() {
        let a = central_composite_design(3, CcdType::Rotatable, 4, 123).unwrap();
        let b = central_composite_design(3, CcdType::Rotatable, 4, 123).unwrap();
        assert_eq!(a.points, b.points);
        // Point sets identical (order may differ across seeds).
        let key = |row: &Vec<f64>| {
            row.iter()
                .map(|v| format!("{v:.12}"))
                .collect::<Vec<_>>()
                .join("|")
        };
        let mut pts_a: Vec<String> = a.points.iter().map(key).collect();
        let mut pts_b: Vec<String> = central_composite_design(3, CcdType::Rotatable, 4, 999)
            .unwrap()
            .points
            .iter()
            .map(key)
            .collect();
        pts_a.sort();
        pts_b.sort();
        assert_eq!(pts_a, pts_b);
    }

    #[test]
    fn ccd_invalid_k() {
        assert!(central_composite_design(0, CcdType::Rotatable, 1, 1).is_err());
    }

    // --- Box-Behnken ---

    #[test]
    fn box_behnken_counts() {
        // k=3: 4 * C(3,2) = 12 + 3 centers.
        let rows = box_behnken_design(3, 3, 5).unwrap();
        assert_eq!(rows.len(), 15);
        // k=4: 24 + 5 = 29.
        assert_eq!(box_behnken_design(4, 5, 5).unwrap().len(), 29);
        // k=5: 40 + 4 = 44.
        let rows5 = box_behnken_design(5, 4, 5).unwrap();
        assert_eq!(rows5.len(), 44);
    }

    #[test]
    fn box_behnken_structure() {
        let rows = box_behnken_design(3, 2, 11).unwrap();
        let mut non_center = 0;
        for row in &rows {
            let nz: Vec<usize> = (0..3).filter(|&j| row[j].abs() > 1e-12).collect();
            if nz.len() == 0 {
                continue;
            }
            non_center += 1;
            assert_eq!(nz.len(), 2);
            for &j in &nz {
                assert!(row[j].abs() == 1.0);
            }
        }
        assert_eq!(non_center, 12);
    }

    #[test]
    fn box_behnken_rejects_other_k() {
        assert!(box_behnken_design(2, 1, 1).is_err());
        assert!(box_behnken_design(6, 1, 1).is_err());
    }

    // --- RSM fit ---

    fn synthetic_quadratic(k: usize, n: usize) -> (Vec<Vec<f64>>, Vec<f64>, Vec<f64>) {
        // Deterministic pseudo-random coded points in [-1, 1]^k.
        let mut rng = SplitMix64::new(2024);
        let mut x = Vec::new();
        for _ in 0..n {
            let mut row = vec![0.0; k];
            for v in row.iter_mut() {
                *v = 2.0 * rng.next_f64() - 1.0;
            }
            x.push(row);
        }
        let mut coefs = vec![3.5]; // intercept
        let linear = (0..k).map(|j| 0.7 * (j as f64 + 1.0)).collect::<Vec<_>>();
        coefs.extend(linear.iter());
        let mut rng2 = SplitMix64::new(99);
        for a in 0..k {
            for _b in (a + 1)..k {
                coefs.push(rng2.next_f64() - 0.5);
            }
        }
        for j in 0..k {
            coefs.push(0.5 * (j as f64 + 1.0));
        }
        let y: Vec<f64> = x
            .iter()
            .map(|row| evaluate_quadratic(&coefs, row))
            .collect();
        (x, y, coefs)
    }

    #[test]
    fn quadratic_fit_recovers_coefficients() {
        let k = 3;
        let (x, y, coefs) = synthetic_quadratic(k, 60);
        let spec = QuadraticSpec { x: &x, y: &y, center: None, step: None };
        let fit = fit_rsm_quadratic(&spec).unwrap();
        for (j, (&c_est, &c_true)) in fit.coefficients.iter().zip(coefs.iter()).enumerate() {
            assert!(
                tol(c_est, c_true, 1e-6),
                "coefficient {} differs: est={} true={}",
                j, c_est, c_true
            );
        }
        assert!(fit.anova.r_squared > 0.999);
        assert!(fit.anova.adjusted_r_squared > 0.999);
        assert!(fit.predicted_coded.len() == 60);
    }

    #[test]
    fn quadratic_fit_natural_predictions_match_coded() {
        let k = 2;
        let (x, y, _) = synthetic_quadratic(k, 20);
        let center = [10.0, -2.0];
        let step = [0.5, 2.0];
        let spec = QuadraticSpec {
            x: &x,
            y: &y,
            center: Some(&center),
            step: Some(&step),
        };
        let fit = fit_rsm_quadratic(&spec).unwrap();
        let nat = fit.predicted_natural.as_ref().unwrap();
        assert_eq!(nat.len(), x.len());
        for (a, b) in nat.iter().zip(fit.predicted_coded.iter()) {
            assert!(tol(*a, *b, 1e-8));
        }
    }

    #[test]
    fn quadratic_fit_lack_of_fit_present_with_replicated_centers() {
        let k = 2;
        let (x, y, _) = synthetic_quadratic(k, 12);
        // Add replicated center rows: (0,0) with a little spread.
        let mut x2 = x.clone();
        let mut y2 = y.clone();
        for i in 0..4 {
            x2.push(vec![0.0, 0.0]);
            y2.push(y[0] + 0.01 * (i as f64 - 1.5));
        }
        let spec = QuadraticSpec { x: &x2, y: &y2, center: None, step: None };
        let fit = fit_rsm_quadratic(&spec).unwrap();
        let lof = fit.lack_of_fit.expect("lack-of-fit should be available");
        assert_eq!(lof.df_pure_error, 3);
        assert_eq!(lof.df_lof, fit.anova.df_residual - 3);
        assert!(lof.f_stat >= 0.0);
        assert!((0.0..=1.0).contains(&lof.p_value));
    }

    #[test]
    fn quadratic_fit_lack_of_fit_absent_without_replicates() {
        let k = 2;
        let (x, y, _) = synthetic_quadratic(k, 20);
        let spec = QuadraticSpec { x: &x, y: &y, center: None, step: None };
        let fit = fit_rsm_quadratic(&spec).unwrap();
        assert!(fit.lack_of_fit.is_none());
    }

    #[test]
    fn quadratic_fit_rejects_rank_deficient() {
        // All rows identical -> rank deficient.
        let x = vec![vec![1.0, 1.0], vec![1.0, 1.0], vec![1.0, 1.0], vec![1.0, 1.0]];
        let y = vec![1.0, 2.0, 1.5, 2.5];
        let spec = QuadraticSpec { x: &x, y: &y, center: None, step: None };
        assert!(fit_rsm_quadratic(&spec).is_err());
    }

    // --- Canonical analysis ---

    /// Build a known quadratic coefficient vector from (intercept, linear, pure, interactions).
    fn known_coefs(_k: usize, intercept: f64, linear: Vec<f64>, pure: Vec<f64>, interactions: Vec<f64>) -> Vec<f64> {
        let mut c = vec![intercept];
        c.extend(linear);
        c.extend(interactions);
        c.extend(pure);
        c
    }

    #[test]
    fn canonical_maximum() {
        // f = 5 - x1^2 - x2^2  -> Maximum at (0,0), value 5.
        let coeffs = known_coefs(2, 5.0, vec![0.0, 0.0], vec![-1.0, -1.0], vec![0.0]);
        let r = canonical_analysis(&coeffs, 2).unwrap();
        assert_eq!(r.classification, Classification::Maximum);
        assert!(tol(r.stationary_point[0], 0.0, 1e-8));
        assert!(tol(r.stationary_point[1], 0.0, 1e-8));
        assert!(tol(r.f_stationary, 5.0, 1e-8));
        assert_eq!(r.eigenvalues.len(), 2);
        assert!(r.eigenvalues.iter().all(|&l| l < 0.0));
    }

    #[test]
    fn canonical_minimum_with_linear_terms() {
        // f = -5 + x1^2 + x2^2 + 2*x1?  Actually: f = -4 + x1^2 + x2^2 + 2*x1
        // gradient: (2*x1 + 2, 2*x2) = 0 -> x_s = (-1, 0), value = -4+1-2 = -5.
        let coeffs = known_coefs(2, -4.0, vec![2.0, 0.0], vec![1.0, 1.0], vec![0.0]);
        let r = canonical_analysis(&coeffs, 2).unwrap();
        assert_eq!(r.classification, Classification::Minimum);
        assert!(tol(r.stationary_point[0], -1.0, 1e-8));
        assert!(tol(r.stationary_point[1], 0.0, 1e-8));
        assert!(tol(r.f_stationary, -5.0, 1e-6));
    }

    #[test]
    fn canonical_saddle_point() {
        // f = x1^2 - x2^2 -> SaddlePoint at origin.
        let coeffs = known_coefs(2, 0.5, vec![0.0, 0.0], vec![1.0, -1.0], vec![0.0]);
        let r = canonical_analysis(&coeffs, 2).unwrap();
        assert_eq!(r.classification, Classification::SaddlePoint);
        assert!(tol(r.stationary_point[0], 0.0, 1e-8));
        assert!(tol(r.stationary_point[1], 0.0, 1e-8));
    }

    #[test]
    fn canonical_ridge_flat_direction() {
        // f = x1^2 + x2^2 (+ 0*x3) -> flat along x3, i.e. Ridge.
        let coeffs = known_coefs(3, 1.0, vec![0.0, 0.0, 0.0], vec![1.0, 1.0, 0.0], vec![0.0, 0.0, 0.0]);
        let r = canonical_analysis(&coeffs, 3).unwrap();
        assert_eq!(r.classification, Classification::Ridge);
        assert!(tol(r.stationary_point[0], 0.0, 1e-8));
        assert!(tol(r.stationary_point[1], 0.0, 1e-8));
        assert!(tol(r.stationary_point[2], 0.0, 1e-8));
    }

    #[test]
    fn canonical_two_factor_interaction() {
        // f = 2.0 + 3.0*x1 + x1*x2 + x1^2 + x2^2? Check stationary.
        // gradient: 3 + x2 + 2x1, x1 + 2x2 -> solve.
        let coeffs = known_coefs(2, 2.0, vec![3.0, 0.0], vec![1.0, 1.0], vec![1.0]);
        let r = canonical_analysis(&coeffs, 2).unwrap();
        // fx = 3 + x2 + 2x1 = 0; fy = x1 + 2x2 = 0 -> x2 = -x1/2 -> 3 - x1/2 + 2x1 = 0 -> 1.5 x1 = -3 -> x1 = -2, x2 = 1
        assert!(tol(r.stationary_point[0], -2.0, 1e-6));
        assert!(tol(r.stationary_point[1], 1.0, 1e-6));
        assert_eq!(r.classification, Classification::Minimum);
        // f(-2,1) = 2 + 3*(-2) + 1*(-2) + 1*(4) + 1*(1) = 2 - 6 - 2 + 4 + 1 = -1
        assert!(tol(r.f_stationary, -1.0, 1e-6));
    }
}
