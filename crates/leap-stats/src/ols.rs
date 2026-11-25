//! Module ols.
//!
//! Production ordinary least squares regression. Centers and scales predictors
//! before a rank-checked Householder QR solve (faer), back-transforms
//! coefficients and standard errors exactly, and reports t-statistics,
//! two-tailed StudentsT p-values, R^2, adjusted R^2, residual SD, F-statistic
//! (with F p-value) and explicit accounting of excluded rows.
//!
//! Algorithms are adapted from the G2 research prototype `prototypes/r02-numerics`
//! (faer Householder QR + SVD-style rank checking). See ADR-0004 for provenance.
//!
//! Conventions:
//! - Rows are eligible only when they pass the selection mask and every entry in
//!   y and x is finite; all other rows are excluded and counted.
//! - With `intercept = true` (default) predictors are centered and scaled
//!   (`z_j = (x_j - mean_j) / sd_j`) before the factorization, and coefficients
//!   / covariance matrices are back-transformed exactly. Without an intercept,
//!   predictors are scaled but not centered, because centering would change the
//!   model (the constant would not be representable).
//! - `Basis::Polynomial(d)` requires a single raw predictor and `intercept = true`;
//!   the basis is the polynomial in z-space, back-transformed with binomial
//!   coefficients.
//! - Rank deficiency (some |R[ii]| below `eps * max(m,n) * max |R[ii]|`) is a
//!   structured error, never a silent pseudoinverse.

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::{householder, triangular_inverse, triangular_solve};
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::reborrow::*;
use faer::{Conj, Mat, Par};
use statrs::distribution::{ContinuousCDF, FisherSnedecor, StudentsT};

use leap_core::{CancelToken, LeapError};

/// Basis specification for the design matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// Raw predictor columns plus an intercept column (if requested).
    Linear,
    /// Polynomial basis in the centered/scaled predictor, degree `d`, including
    /// the intercept column. Requires exactly one raw predictor column.
    Polynomial(usize),
}

/// Specification of an OLS fit.
#[derive(Debug, Clone)]
pub struct OlsSpec<'a> {
    /// Response values (length `n`).
    pub y: &'a [f64],
    /// Design rows: `x[i]` has `p >= 1` raw predictor values (length `n`).
    pub x: &'a [Vec<f64>],
    /// Optional row mask: `selection[i] == true` marks eligible rows.
    /// `None` means every row is eligible.
    pub selection: Option<&'a [bool]>,
    /// Include an intercept column.
    pub intercept: bool,
    /// Design basis.
    pub basis: Basis,
    /// Optional names for the raw predictors (defaults to `x1..xp`).
    pub x_names: Option<&'a [String]>,
}

/// One fitted coefficient line.
#[derive(Debug, Clone, PartialEq)]
pub struct Coefficient {
    pub name: String,
    pub estimate: f64,
    pub std_error: f64,
    pub t_stat: f64,
    pub p_value: f64,
}

/// Result of an OLS fit on the eligible subset.
#[derive(Debug, Clone, PartialEq)]
pub struct OlsResult {
    pub n_used: usize,
    pub n_excluded_missing: usize,
    pub n_excluded_unselected: usize,
    pub coefficients: Vec<Coefficient>,
    pub r_squared: f64,
    pub adjusted_r_squared: f64,
    pub residual_sd: f64,
    pub rss: f64,
    pub tss: f64,
    pub f_stat: f64,
    pub f_p_value: f64,
    pub df_residual: usize,
    pub rank: usize,
    /// Covariance matrix of the coefficients in the (original) predictor basis.
    pub covariance: Vec<Vec<f64>>,
}

fn min_pairs<'a, T: Copy>(a: &'a [T], b: &'a [T]) -> impl Iterator<Item = (T, T)> + 'a {
    a.iter().copied().zip(b.iter().copied())
}

/// Fit OLS per `spec`. Honors `token`; missing rows are dropped (and counted).
pub fn fit_ols(spec: &OlsSpec, token: &CancelToken) -> Result<OlsResult, LeapError> {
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
    if let Basis::Polynomial(_) = spec.basis {
        if p_raw != 1 {
            return Err(LeapError::InvalidInput(
                "polynomial basis requires exactly one raw predictor column".to_string(),
            ));
        }
        if !spec.intercept {
            return Err(LeapError::InvalidInput(
                "polynomial basis requires an intercept".to_string(),
            ));
        }
    }
    if let Some(names) = spec.x_names {
        if names.len() != p_raw {
            return Err(LeapError::InvalidInput(format!(
                "expected {} predictor names, got {}",
                p_raw,
                names.len()
            )));
        }
    }
    if let Some(sel) = spec.selection {
        if sel.len() != n_total {
            return Err(LeapError::InvalidInput(format!(
                "selection mask length {} does not match n {}",
                sel.len(),
                n_total
            )));
        }
    }
    if spec.x.iter().any(|row| row.len() != p_raw) {
        return Err(LeapError::InvalidInput(
            "all design rows must have the same predictor count".to_string(),
        ));
    }

    // Eligibility mask: finite row (y and all x entries) AND selected.
    let mut eligible = vec![false; n_total];
    let mut n_missing = 0usize;
    let mut n_unselected = 0usize;
    for (i, (&y, row)) in spec.y.iter().zip(spec.x.iter()).enumerate() {
        let selected = spec.selection.map(|s| s[i]).unwrap_or(true);
        let finite = y.is_finite() && row.iter().all(|v| v.is_finite());
        if !finite {
            n_missing += 1;
            continue;
        }
        if !selected {
            n_unselected += 1;
            continue;
        }
        eligible[i] = true;
    }
    let n_used = eligible.iter().filter(|&&e| e).count();

    // Parameter count: intercept column if requested, plus polynomial basis size.
    let basis_size = match spec.basis {
        Basis::Linear => p_raw + if spec.intercept { 1 } else { 0 },
        Basis::Polynomial(d) => {
            if d == 0 {
                return Err(LeapError::InvalidInput(
                    "polynomial degree must be >= 1".to_string(),
                ));
            }
            d + 1 // includes intercept column
        }
    };

    if n_used <= basis_size {
        return Err(LeapError::InsufficientData(format!(
            "only {} eligible row(s) for {} parameter(s) (with intercept {})",
            n_used,
            basis_size,
            spec.intercept
        )));
    }

    // Means/scales over eligible rows.
    let mut mean = vec![0.0; p_raw];
    for i in 0..n_total {
        if !eligible[i] {
            continue;
        }
        for (j, v) in spec.x[i].iter().enumerate() {
            mean[j] += v;
        }
    }
    for m in mean.iter_mut() {
        *m /= n_used as f64;
    }
    let mut scale = vec![0.0; p_raw];
    for j in 0..p_raw {
        let mut var = 0.0;
        for i in 0..n_total {
            if !eligible[i] {
                continue;
            }
            let d = spec.x[i][j] - mean[j];
            var += d * d;
        }
        var /= n_used as f64;
        scale[j] = var.sqrt();
        if scale[j] <= 0.0 {
            return Err(LeapError::InvalidInput(format!(
                "predictor column {} has zero variance",
                j
            )));
        }
    }

    // Build the scaled design matrix over eligible rows.
    let p = basis_size;
    let mut design = vec![vec![0.0; p]; n_used];
    {
        let mut idx = 0usize;
        for i in 0..n_total {
            if !eligible[i] {
                continue;
            }
            match spec.basis {
                Basis::Linear => {
                    let mut col = 0usize;
                    if spec.intercept {
                        design[idx][col] = 1.0;
                        col += 1;
                    }
                    if spec.intercept {
                        for j in 0..p_raw {
                            let z = (spec.x[i][j] - mean[j]) / scale[j];
                            design[idx][col + j] = z;
                        }
                    } else {
                        for j in 0..p_raw {
                            design[idx][col + j] = spec.x[i][j] / scale[j];
                        }
                    }
                }
                Basis::Polynomial(d) => {
                    let z = (spec.x[i][0] - mean[0]) / scale[0];
                    let mut power = 1.0;
                    for j in 0..=d {
                        design[idx][j] = power;
                        power *= z;
                    }
                }
            }
            idx += 1;
        }
    }
    let y: Vec<f64> = (0..n_total).filter(|&i| eligible[i]).map(|i| spec.y[i]).collect();

    // Householder QR.
    let m = n_used;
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

    token.check()?;

    // Rank check on R's diagonal.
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

    // Solve for beta_z via triangular solve.
    let mut rhs = Mat::zeros(m, 1);
    for (i, &v) in y.iter().enumerate() {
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
    let beta_z: Vec<f64> = (0..p).map(|i| if i < rank { rhs[(i, 0)] } else { 0.0 }).collect();

    // Residuals and fitted values.
    let mut rss = 0.0;
    for i in 0..m {
        let pred: f64 = min_pairs(&design[i], &beta_z).map(|(a, b)| a * b).sum();
        let r = y[i] - pred;
        rss += r * r;
    }
    let ybar = y.iter().sum::<f64>() / m as f64;
    let tss: f64 = y.iter().map(|&v| (v - ybar).powi(2)).sum();

    let dof_res = m - p;
    let dof_res_usize = dof_res;
    let s2 = rss / dof_res as f64;
    let residual_sd = s2.max(0.0).sqrt();

    // Covariance in z-space: (X'X)^{-1} = R^{-1} R^{-T}.
    let mut r_inv = Mat::zeros(rank, rank);
    triangular_inverse::invert_upper_triangular(
        r_inv.as_mut(),
        qr.as_ref().split_at_row(rank).0,
        Par::Seq,
    );
    let mut cov_z = vec![vec![0.0; p]; p];
    for j in 0..p {
        for k in 0..p {
            let mut acc = 0.0;
            for i in j.max(k)..rank {
                acc += r_inv[(j, i)] * r_inv[(k, i)];
            }
            cov_z[j][k] = s2 * acc;
        }
    }

    // Back-transform coefficients and covariance to the original basis.
    let (beta, cov, se) = back_transform(
        &beta_z,
        &cov_z,
        &mean,
        &scale,
        spec.intercept,
        &spec.basis,
    );

    let names = coefficient_names(spec, p_raw, &spec.basis);
        
    let r_squared = if tss > 0.0 { (1.0 - rss / tss).max(0.0) } else { if rss <= 0.0 { 1.0 } else { 0.0 } };
    let adjusted_r_squared = if tss > 0.0 && m >= 2 {
        1.0 - (rss / dof_res as f64) / (tss / (m - 1) as f64)
    } else {
        f64::NAN
    };

    // t-stats and two-tailed p-values (StudentsT, df = residual df).
    let mut coefficients = Vec::with_capacity(names.len());
    for (j, name) in names.iter().enumerate() {
        let se_j = se.get(j).copied().unwrap_or(f64::NAN);
        let beta_j = beta.get(j).copied().unwrap_or(f64::NAN);
        let (t_stat, p_value) = if se_j > 0.0 {
            let t = beta_j / se_j;
            let t_dist = StudentsT::new(0.0, 1.0, dof_res as f64)
                .map_err(|e| LeapError::Numerical(format!("StudentsT distribution: {e}")))?;
            let p = 2.0 * t_dist.sf(t.abs());
            (t, p.min(1.0))
        } else if beta_j == 0.0 {
            (0.0, 1.0)
        } else {
            (f64::INFINITY, 0.0)
        };
        coefficients.push(Coefficient {
            name: name.clone(),
            estimate: beta_j,
            std_error: se_j,
            t_stat,
            p_value,
        });
    }

    // F-statistic = MS_regression / MS_residual.
    let ms_reg = (tss - rss) / (p as f64);
    let ms_res = s2;
    let f_stat = if ms_res > 0.0 { ms_reg / ms_res } else if ms_reg > 0.0 { f64::INFINITY } else { 0.0 };
    let f_p_value = if f_stat.is_infinite() {
        0.0
    } else if ms_res > 0.0 {
        let f_dist = FisherSnedecor::new(p as f64, dof_res as f64)
            .map_err(|e| LeapError::Numerical(format!("FisherSnedecor distribution: {e}")))?;
        f_dist.sf(f_stat).min(1.0)
    } else {
        1.0
    };

    Ok(OlsResult {
        n_used,
        n_excluded_missing: n_missing,
        n_excluded_unselected: n_unselected,
        coefficients,
        r_squared,
        adjusted_r_squared,
        residual_sd,
        rss,
        tss,
        f_stat,
        f_p_value,
        df_residual: dof_res_usize,
        rank: eff_rank,
        covariance: cov,
    })
}

fn coefficient_names(
    spec: &OlsSpec,
    p_raw: usize,
    basis: &Basis,
) -> Vec<String> {
    let mut names = Vec::new();
    let x_names: Vec<String> = spec
        .x_names
        .map(|s| s.to_vec())
        .unwrap_or_else(|| (1..=p_raw).map(|j| format!("x{j}")).collect());
    match basis {
        Basis::Linear => {
            if spec.intercept {
                names.push("(Intercept)".to_string());
            }
            for n in &x_names {
                names.push(n.clone());
            }
        }
        Basis::Polynomial(d) => {
            let raw = &x_names[0];
            for j in 0..=*d {
                if j == 0 {
                    names.push("(Intercept)".to_string());
                } else if j == 1 {
                    names.push(raw.clone());
                } else {
                    names.push(format!("{raw}^{j}"));
                }
            }
        }
    }
    names
}

fn back_transform(
    beta_z: &[f64],
    cov_z: &[Vec<f64>],
    mean: &[f64],
    scale: &[f64],
    intercept: bool,
    basis: &Basis,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<f64>) {
    match basis {
        Basis::Linear => back_transform_linear(beta_z, cov_z, mean, scale, intercept),
        Basis::Polynomial(d) => {
            back_transform_polynomial(beta_z, cov_z, mean[0], scale[0], *d)
        }
    }
}

/// Linear basis: design [1?, z_1..z_p], z_j = (x_j - mean_j)/scale_j (if intercept)
/// or z_j = x_j / scale_j (no intercept). y = sum_k beta_k x_k (x_0 = 1).
fn back_transform_linear(
    beta_z: &[f64],
    cov_z: &[Vec<f64>],
    mean: &[f64],
    scale: &[f64],
    intercept: bool,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<f64>) {
    let p_raw = mean.len();
    if !intercept {
        // z_j = x_j / scale_j  =>  y = sum_j beta_{j+1}... beta_j = beta_z[j] / scale_j
        let mut beta = Vec::with_capacity(p_raw);
        for j in 0..p_raw {
            beta.push(beta_z[j] / scale[j]);
        }
        let mut cov = vec![vec![0.0; p_raw]; p_raw];
        for j in 0..p_raw {
            for k in 0..p_raw {
                cov[j][k] = cov_z[j][k] / (scale[j] * scale[k]);
            }
        }
        let se: Vec<f64> = (0..p_raw).map(|j| cov[j][j].max(0.0).sqrt()).collect();
        return (beta, cov, se);
    }

    // z_j = (x_j - mean_j)/scale_j, design [1 | z_1..z_p]
    // y = b_0 + sum_j b_{j+1} z_j
    //   = (b_0 - sum_j b_{j+1} mean_j/scale_j) + sum_j (b_{j+1}/scale_j) x_j
    let n_beta = p_raw + 1;
    let mut a = vec![vec![0.0; n_beta]; n_beta]; // a[k][i]: beta_k = sum_i a[k][i] b_i
    for j in 0..p_raw {
        a[0][1 + j] = -mean[j] / scale[j];
        a[1 + j][1 + j] = 1.0 / scale[j];
    }
    a[0][0] = 1.0;

    let mut beta = vec![0.0; n_beta];
    for k in 0..n_beta {
        let mut acc = 0.0;
        for i in 0..n_beta {
            acc += a[k][i] * beta_z[i];
        }
        beta[k] = acc;
    }

    let mut cov = vec![vec![0.0; n_beta]; n_beta];
    for k in 0..n_beta {
        for l in 0..n_beta {
            let mut acc = 0.0;
            for i in 0..n_beta {
                for j in 0..n_beta {
                    acc += a[k][i] * cov_z[i][j] * a[l][j];
                }
            }
            cov[k][l] = acc;
        }
    }
    let se: Vec<f64> = (0..n_beta).map(|k| cov[k][k].max(0.0).sqrt()).collect();
    (beta, cov, se)
}

/// Polynomial basis: design [1, z, z^2, ..., z^d], z = (x - mean)/scale,
/// y = sum_j b_j z^j; back-transform to original x^j with binomial coefficients.
fn back_transform_polynomial(
    beta_z: &[f64],
    cov_z: &[Vec<f64>],
    mean: f64,
    scale: f64,
    degree: usize,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<f64>) {
    let d = degree;
    // a[k][j] = C(j,k) (-mean)^(j-k) / scale^j  (k <= j)
    let mut a = vec![vec![0.0; d + 1]; d + 1];
    for j in 0..=d {
        for k in 0..=j {
            a[k][j] = binomial_coeff(j as u64, k as u64) as f64 * (-mean).powi((j - k) as i32)
                / scale.powi(j as i32);
        }
    }

    let mut beta = vec![0.0; d + 1];
    for k in 0..=d {
        let mut acc = 0.0;
        for j in 0..=d {
            acc += a[k][j] * beta_z[j];
        }
        beta[k] = acc;
    }
    let mut cov = vec![vec![0.0; d + 1]; d + 1];
    for k in 0..=d {
        for l in 0..=d {
            let mut acc = 0.0;
            for j in 0..=d {
                for m in 0..=d {
                    acc += a[k][j] * cov_z[j][m] * a[l][m];
                }
            }
            cov[k][l] = acc;
        }
    }
    let se: Vec<f64> = (0..=d).map(|k| cov[k][k].max(0.0).sqrt()).collect();
    (beta, cov, se)
}

fn binomial_coeff(n: u64, k: u64) -> u64 {
    if k > n {
        return 0;
    }
    let k = k.min(n - k);
    let mut acc = 1u64;
    for i in 1..=k {
        acc = acc * (n - k + i) / i;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::CancelToken;

    fn spec_linear<'a>(
        y: &'a [f64],
        x: &'a [Vec<f64>],
        intercept: bool,
        basis: Basis,
        selection: Option<&'a [bool]>,
    ) -> OlsSpec<'a> {
        OlsSpec {
            y,
            x,
            selection,
            intercept,
            basis,
            x_names: None,
        }
    }

    #[test]
    fn exact_line_recovers_coefficients() {
        // y = 2 + 3x, exact fit.
        let y = vec![2.0, 5.0, 8.0, 11.0, 14.0];
        let x: Vec<Vec<f64>> = (0..5).map(|i| vec![i as f64]).collect();
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.coefficients.len(), 2);
        assert!((fit.coefficients[0].estimate - 2.0).abs() < 1e-10);
        assert!((fit.coefficients[1].estimate - 3.0).abs() < 1e-10);
        assert!(fit.residual_sd.abs() < 1e-12);
        assert!((fit.r_squared - 1.0).abs() < 1e-12);
        assert!((fit.adjusted_r_squared - 1.0).abs() < 1e-12);
        assert!(fit.rss < 1e-18);
        assert_eq!(fit.n_used, 5);
        assert_eq!(fit.n_excluded_missing, 0);
        assert_eq!(fit.n_excluded_unselected, 0);
    }

    #[test]
    fn ill_conditioned_polynomial_regression_recovers_coefficients() {
        // Centering/scaling must recover coefficients for an ill-conditioned
        // design (degree 10) where the uncentered design is hopeless.
        let n = 60;
        let degree = 10;
        let mut y = Vec::with_capacity(n);
        let mut x = Vec::with_capacity(n);
        for i in 0..n {
            let xi = -1.0 + 2.0 * (i as f64) / (n - 1) as f64;
            let mut v = 1.5;
            let mut p = xi;
            for j in 1..=degree {
                v += [0.3, -1.2, 0.8, -0.5, 0.4, -0.3, 0.2, -0.15, 0.1, -0.08][j - 1] * p;
                p *= xi;
            }
            y.push(v);
            x.push(vec![xi]);
        }
        let true_beta = [
            1.5, 0.3, -1.2, 0.8, -0.5, 0.4, -0.3, 0.2, -0.15, 0.1, -0.08,
        ];
        let spec = spec_linear(&y, &x, true, Basis::Polynomial(degree), None);
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.coefficients.len(), degree + 1);
        for (j, beta) in fit.coefficients.iter().enumerate() {
            let tol = 1e-6;
            assert!(
                (beta.estimate - true_beta[j]).abs() < tol,
                "coef {j}: got {:.12} expected {:.12}",
                beta.estimate,
                true_beta[j]
            );
        }
        assert!((fit.r_squared - 1.0).abs() < 1e-10);
        assert!(fit.rss < 1e-20);
    }

    #[test]
    fn subset_selection_selects_and_counts() {
        let y: Vec<f64> = vec![2.0, 5.0, 8.0, 11.0, 14.0, 17.0, 20.0, 23.0, 26.0, 29.0];
        let mut x: Vec<Vec<f64>> = Vec::new();
        for i in 0..10 {
            x.push(vec![i as f64]);
        }
        // select rows 2..7 (0-indexed)
        let mut mask = vec![false; 10];
        for i in 2..7 {
            mask[i] = true;
        }
        // remove a selected row (row 4) and compare against direct fit
        mask[4] = false;
        let spec = spec_linear(&y, &x, true, Basis::Linear, Some(&mask));
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.n_used, 4);
        assert_eq!(fit.n_excluded_unselected, 6);

        let sel_y: Vec<f64> = [2usize, 3, 5, 6].iter().map(|&i| y[i]).collect();
        let sel_x: Vec<Vec<f64>> = [2usize, 3, 5, 6].iter().map(|&i| x[i].clone()).collect();
        let direct = fit_ols(&spec_linear(&sel_y, &sel_x, true, Basis::Linear, None), &CancelToken::new()).unwrap();
        for (a, b) in fit.coefficients.iter().zip(direct.coefficients.iter()) {
            assert!((a.estimate - b.estimate).abs() < 1e-12);
        }
    }

    #[test]
    fn missing_rows_are_excluded_and_counted() {
        let y = vec![2.0, f64::NAN, 8.0, f64::INFINITY, 14.0];
        let mut x = vec![vec![0.0], vec![1.0], vec![2.0], vec![3.0], vec![4.0]];
        x[1] = vec![f64::NAN];
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        assert_eq!(fit.n_used, 3); // rows 0, 2 and 4
        assert_eq!(fit.n_excluded_missing, 2); // rows 1 (NaN y and x) and 3 (inf y)
        assert!((fit.coefficients[0].estimate - 2.0).abs() < 1e-10);
        assert!((fit.coefficients[1].estimate - 3.0).abs() < 1e-10);
    }

    #[test]
    fn collinear_design_returns_rank_deficiency() {
        let y = vec![1.0, 2.0, 3.0, 4.0];
        let x: Vec<Vec<f64>> = vec![vec![1.0, 2.0], vec![2.0, 4.0], vec![3.0, 6.0], vec![4.0, 8.0]];
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let err = fit_ols(&spec, &CancelToken::new()).unwrap_err();
        assert!(matches!(err, LeapError::Numerical(_)));
        let msg = err.to_string();
        assert!(msg.contains("rank"), "unexpected error: {msg}");
    }

    #[test]
    fn insufficient_rows_returns_error() {
        let y = vec![1.0, 2.0];
        let x = vec![vec![1.0], vec![2.0]];
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        // 2 rows, 2 params (intercept + x): insufficient
        let err = fit_ols(&spec, &CancelToken::new()).unwrap_err();
        assert!(matches!(err, LeapError::InsufficientData(_)));
    }

    #[test]
    fn empty_selection_returns_error() {
        let y = vec![1.0, 2.0, 3.0];
        let x = vec![vec![1.0], vec![2.0], vec![3.0]];
        let mask = vec![false, false, false];
        let spec = spec_linear(&y, &x, true, Basis::Linear, Some(&mask));
        let err = fit_ols(&spec, &CancelToken::new()).unwrap_err();
        assert!(matches!(err, LeapError::InsufficientData(_)));
    }

    #[test]
    fn cancellation_is_honored() {
        let y = vec![1.0, 2.0, 3.0];
        let x = vec![vec![1.0], vec![2.0], vec![3.0]];
        let token = CancelToken::new();
        token.cancel();
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let err = fit_ols(&spec, &token).unwrap_err();
        assert!(matches!(err, LeapError::Cancelled));
    }

    #[test]
    fn t_stats_and_p_values_are_finite_and_symmetric() {
        let y = vec![2.1, 4.9, 8.2, 11.1, 14.0];
        let x: Vec<Vec<f64>> = (0..5).map(|i| vec![i as f64]).collect();
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        assert!((fit.coefficients[0].estimate - 2.0).abs() < 0.2);
        for c in &fit.coefficients {
            assert!(c.t_stat.is_finite() || c.t_stat.is_infinite());
            assert!(c.p_value >= 0.0 && c.p_value <= 1.0);
            assert!(c.std_error >= 0.0);
        }
        // t = estimate / se
        for (est, row) in [(fit.coefficients[0].estimate, &fit.coefficients[0]), (fit.coefficients[1].estimate, &fit.coefficients[1])] {
            let _ = est;
            assert!((row.t_stat - row.estimate / row.std_error).abs() < 1e-12);
        }
        // residual df and F consistency
        assert_eq!(fit.df_residual, 3);
        assert!(fit.f_stat.is_finite());
        assert!(fit.f_p_value >= 0.0 && fit.f_p_value <= 1.0);
    }

    #[test]
    fn linear_back_transform_matches_direct_uncentered_fit() {
        // Same data, fit with centering/scaling must match a naive fit.
        let y = vec![1.0, 2.5, 3.0, 4.5, 5.0, 6.5];
        let x: Vec<Vec<f64>> = (0..6).map(|i| vec![100.0 + 10.0 * i as f64]).collect();
        let spec = spec_linear(&y, &x, true, Basis::Linear, None);
        let fit = fit_ols(&spec, &CancelToken::new()).unwrap();
        // naive normal-equation solve for comparison
        let n = y.len() as f64;
        let xbar: f64 = x.iter().map(|r| r[0]).sum::<f64>() / n;
        let ybar: f64 = y.iter().sum::<f64>() / n;
        let sxx: f64 = x.iter().map(|r| (r[0] - xbar).powi(2)).sum();
        let sxy: f64 = x.iter().zip(y.iter()).map(|(r, &v)| (r[0] - xbar) * (v - ybar)).sum();
        let slope = sxy / sxx;
        let intercept = ybar - slope * xbar;
        assert!((fit.coefficients[0].estimate - intercept).abs() < 1e-10);
        assert!((fit.coefficients[1].estimate - slope).abs() < 1e-10);
    }
}
