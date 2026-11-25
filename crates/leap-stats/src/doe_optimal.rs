//! Algorithmic optimal experimental design (GPL-3.0-or-later).
//!
//! Coordinate-exchange generator for D-optimal (maximize det(X'X)^(1/p)) and
//! I-optimal (minimize average prediction variance over [-1,1]^k) designs.
//! Model orders: MainEffects, MainAndTwoFactor and Quadratic. Designs support
//! an explicit run count N >= p, linear inequality constraints `a'x <= b`
//! and deterministic multi-start seeds. All linear algebra is done with faer.
//!
//! Diagnostics provide D-efficiency, G-efficiency (both relative to an optional
//! reference design), average prediction variance, per-term VIF, the
//! correlation matrix of coefficient estimates and a power calculation for a
//! given signal-to-noise ratio `delta / sigma`.
//!
//! Conventions:
//! - Factors are in [-1, 1]. Points violating a constraint (or the box) are
//!   rejected at generation time.
//! - Average prediction variance uses the uniform second-moment tensor over
//!   [-1,1]^k under the model's monomial basis. No design data is required.
//! - Power assumes a planned effect of size `delta` (response units) detected
//!   by a two-sided level-`alpha` test whose statistic variance proxy is the
//!   average prediction variance times `sigma^2`; see `design_diagnostics`.

use faer::dyn_stack::{MemBuffer, MemStack};
use faer::reborrow::*;
use faer::{Mat, Par};
use leap_core::{CancelToken, LeapError};
use statrs::distribution::{ContinuousCDF, Normal};

/// Model orders supported by the generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelOrder {
    /// Intercept + main effects.
    MainEffects,
    /// Intercept + main effects + two-factor interactions.
    MainAndTwoFactor,
    /// Intercept + main effects + pure quadratics + two-factor interactions.
    Quadratic,
}

/// Optimality criteria.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Criterion {
    /// D-optimal: maximize det(X'X)^(1/p) (maximize log det(X'X)).
    D,
    /// I-optimal: minimize average prediction variance over [-1,1]^k.
    I,
}

/// Linear inequality constraint `a'x <= b` on a factor point.
#[derive(Debug, Clone, PartialEq)]
pub struct Inequality {
    /// Coefficient vector (length k, one entry per factor).
    pub a: Vec<f64>,
    /// Right-hand side.
    pub b: f64,
}

/// Specification of an optimal design run.
#[derive(Debug, Clone)]
pub struct DesignSpec {
    /// Number of factors k.
    pub k: usize,
    /// Number of runs N (must be >= number of basis columns p).
    pub n_runs: usize,
    /// Model order.
    pub model: ModelOrder,
    /// Linear inequality constraints.
    pub constraints: Vec<Inequality>,
    /// Optimality criterion.
    pub criterion: Criterion,
    /// Deterministic multi-start count (>= 1).
    pub n_starts: usize,
    /// Maximum coordinate-exchange passes per start.
    pub max_iterations: usize,
    /// Absolute objective improvement required to accept a candidate.
    pub tolerance: f64,
    /// Base deterministic seed.
    pub seed: u64,
}

impl DesignSpec {
    /// Constructor with sensible defaults (4 starts, 100 passes, tol 1e-12).
    pub fn new(k: usize, n_runs: usize, model: ModelOrder, criterion: Criterion) -> Self {
        Self {
            k,
            n_runs,
            model,
            constraints: Vec::new(),
            criterion,
            n_starts: 4,
            max_iterations: 100,
            tolerance: 1e-12,
            seed: 0x9E3779B97F4A7C15,
        }
    }
}

/// Result of an optimal design run.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimalDesign {
    /// Points: `points[i]` is one run's `k` factor values in [-1, 1]^k.
    pub points: Vec<Vec<f64>>,
    /// Criterion used.
    pub criterion: Criterion,
    /// Final objective: `log det(X'X)` for D, `trace((X'X)^-1 G)` for I.
    pub objective: f64,
    /// Basis column names.
    pub column_names: Vec<String>,
    /// Number of exchange passes used by the winning start.
    pub iterations: usize,
    /// Number of feasibility-checked starts that completed.
    pub n_starts_completed: usize,
}

// ---------------------------------------------------------------------------
// Basis / moment tensor
// ---------------------------------------------------------------------------

/// Monomial basis for a model order: Vec of exponent vectors + names.
fn basis_columns(model: ModelOrder, k: usize) -> Vec<(Vec<usize>, String)> {
    let mut cols: Vec<(Vec<usize>, String)> = Vec::new();
    cols.push((vec![0usize; k], "1".to_string()));
    for j in 0..k {
        let mut e = vec![0usize; k];
        e[j] = 1;
        cols.push((e.clone(), format!("x{}", j + 1)));
    }
    let push_quadratic = |cols: &mut Vec<(Vec<usize>, String)>| {
        for j in 0..k {
            let mut e = vec![0usize; k];
            e[j] = 2;
            cols.push((e.clone(), format!("x{}^2", j + 1)));
        }
    };
    match model {
        ModelOrder::MainEffects => {}
        ModelOrder::MainAndTwoFactor => {}
        ModelOrder::Quadratic => push_quadratic(&mut cols),
    }
    if matches!(model, ModelOrder::MainAndTwoFactor | ModelOrder::Quadratic) {
        for i in 0..k {
            for j in (i + 1)..k {
                let mut e = vec![0usize; k];
                e[i] = 1;
                e[j] = 1;
                cols.push((e.clone(), format!("x{}x{}", i + 1, j + 1)));
            }
        }
    }
    cols
}

/// Uniform expectation of `x^e` on [-1,1] for one factor.
fn moment_even(e: usize) -> f64 {
    if e % 2 == 1 {
        0.0
    } else {
        1.0 / (e as f64 + 1.0)
    }
}

/// Second-moment tensor `G[a][b] = E[f_a(x) f_b(x)]` over [-1,1]^k.
fn second_moment_tensor(cols: &[(Vec<usize>, String)], k: usize) -> Vec<Vec<f64>> {
    let p = cols.len();
    let mut g = vec![vec![0.0; p]; p];
    for a in 0..p {
        for b in 0..p {
            let mut m = 1.0;
            for j in 0..k {
                let e = cols[a].0[j] + cols[b].0[j];
                m *= moment_even(e);
            }
            g[a][b] = m;
        }
    }
    g
}

/// Basis evaluation for one point.
fn basis_eval(cols: &[(Vec<usize>, String)], x: &[f64]) -> Vec<f64> {
    cols.iter()
        .map(|(e, _)| {
            let mut v = 1.0;
            for j in 0..x.len() {
                if e[j] > 0 {
                    v *= x[j].powi(e[j] as i32);
                }
            }
            v
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Deterministic PRNG (xorshift64*)
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Uniform in [-1, 1].
    fn f64_signed(&mut self) -> f64 {
        2.0 * self.f64() - 1.0
    }
}

// ---------------------------------------------------------------------------
// Core helpers
// ---------------------------------------------------------------------------

fn basis_columns_for(spec: &DesignSpec) -> Vec<(Vec<usize>, String)> {
    basis_columns(spec.model, spec.k)
}

fn feasible(x: &[f64], constraints: &[Inequality]) -> bool {
    if x.iter().any(|v| !v.is_finite() || v.abs() > 1.0 + 1e-12) {
        return false;
    }
    constraints.iter().all(|c| {
        let lhs: f64 = c.a.iter().zip(x.iter()).map(|(ai, xi)| ai * xi).sum();
        lhs <= c.b + 1e-9
    })
}

/// Build X'X (p x p) and check it is positive definite via faer Cholesky.
/// Returns (M, inverse, logdet).
fn factor_mx(points: &[Vec<f64>], spec: &DesignSpec) -> Option<(Vec<Vec<f64>>, Vec<Vec<f64>>, f64)> {
    let cols = basis_columns_for(spec);
    let p = cols.len();
    let n = points.len();
    let mut xmat = Vec::with_capacity(n);
    let mut m = vec![vec![0.0; p]; p];
    for pt in points {
        let xv = basis_eval(&cols, pt);
        xmat.push(xv);
    }
    for row in &xmat {
        for a in 0..p {
            for b in 0..p {
                m[a][b] += row[a] * row[b];
            }
        }
    }
    // Cholesky via faer: A = L L^T
    let mut m_faer = Mat::from_fn(p, p, |i, j| m[i][j]);
    let mut mem = MemBuffer::new(
        faer::linalg::cholesky::llt::factor::cholesky_in_place_scratch::<f64>(
            p,
            Par::Seq,
            Default::default(),
        ),
    );
    let mut stack = MemStack::new(&mut mem);
    let ok = faer::linalg::cholesky::llt::factor::cholesky_in_place(
        m_faer.as_mut(),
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
    for i in 0..p {
        let d = m_faer[(i, i)];
        if d <= 0.0 || !d.is_finite() {
            return None;
        }
        logdet += 2.0 * d.ln();
    }
    // Inverse via faer triangular inverse.
    let mut mem2 = MemBuffer::new(faer::linalg::cholesky::llt::inverse::inverse_scratch::<f64>(
        p,
        Par::Seq,
    ));
    let mut stack2 = MemStack::new(&mut mem2);
    let mut minv = Mat::zeros(p, p);
    faer::linalg::cholesky::llt::inverse::inverse(
        minv.as_mut(),
        m_faer.as_ref(),
        Par::Seq,
        stack2.rb_mut(),
    );
    let mut inv: Vec<Vec<f64>> = (0..p)
        .map(|i| (0..p).map(|j| minv[(i, j)]).collect())
        .collect();
    // Symmetrize for floating-point noise.
    for i in 0..p {
        for j in 0..i {
            let v = 0.5 * (inv[i][j] + inv[j][i]);
            inv[i][j] = v;
            inv[j][i] = v;
        }
    }
    let m_out: Vec<Vec<f64>> = (0..p).map(|i| (0..p).map(|j| m[i][j]).collect()).collect();
    Some((m_out, inv, logdet))
}

/// Objective value for the given criteria; `None` if M is not positive definite.
fn objective(points: &[Vec<f64>], spec: &DesignSpec) -> Option<f64> {
    let (_m, inv, logdet) = factor_mx(points, spec)?;
    match spec.criterion {
        Criterion::D => Some(logdet),
        Criterion::I => {
            let cols = basis_columns_for(spec);
            let g = second_moment_tensor(&cols, spec.k);
            let p = cols.len();
            let mut trace = 0.0;
            for i in 0..p {
                for j in 0..p {
                    trace += inv[i][j] * g[j][i];
                }
            }
            Some(trace)
        }
    }
}

fn is_better(a: f64, b: f64, criterion: Criterion, tol: f64) -> bool {
    match criterion {
        // maximize
        Criterion::D => a > b + tol,
        // minimize
        Criterion::I => a < b - tol,
    }
}

/// Accept a candidate if it passes feasibility and improves the objective.
fn best_candidate_for_row(
    points: &[Vec<f64>],
    row: usize,
    current_obj: f64,
    spec: &DesignSpec,
) -> Option<(Vec<f64>, f64)> {
    let current = points[row].clone();
    let mut candidates: Vec<Vec<f64>> = Vec::new();
    candidates.push(current.clone());
    for j in 0..spec.k {
        for &lv in &[-1.0f64, -0.5, 0.0, 0.5, 1.0] {
            let mut c = current.clone();
            c[j] = lv;
            candidates.push(c);
        }
    }
    let mut best: Option<(Vec<f64>, f64)> = None;
    for cand in &candidates {
        if !feasible(cand, &spec.constraints) {
            continue;
        }
        let mut trial = points.to_vec();
        trial[row] = cand.clone();
        if let Some(obj) = objective(&trial, spec) {
            let better = match &best {
                None => true,
                Some((_, bo)) => is_better(obj, *bo, spec.criterion, 0.0),
            };
            if better {
                best = Some((cand.clone(), obj));
            }
        }
    }
    match best {
        Some((c, obj)) => {
            if is_better(obj, current_obj, spec.criterion, spec.tolerance) {
                Some((c, obj))
            } else {
                None
            }
        }
        None => None,
    }
}

/// Single multi-start pass through coordinate exchange.
fn exchange(mut points: Vec<Vec<f64>>, spec: &DesignSpec, token: &CancelToken) -> (Vec<Vec<f64>>, f64, usize, bool) {
    let mut current_obj = match objective(&points, spec) {
        Some(o) => o,
        None => return (points, f64::NEG_INFINITY, 0, false),
    };
    let mut iters = 0;
    for pass in 0..spec.max_iterations {
        token.check().ok();
        let mut changed = false;
        for row in 0..points.len() {
            if let Some((cand, obj)) = best_candidate_for_row(&points, row, current_obj, spec) {
                points[row] = cand;
                current_obj = obj;
                changed = true;
            }
        }
        iters = pass + 1;
        if !changed {
            break;
        }
    }
    (points, current_obj, iters, true)
}

/// Generate a feasible starting design for a start index.
fn random_start(spec: &DesignSpec, rng: &mut Rng) -> Option<Vec<Vec<f64>>> {
    let mut pts: Vec<Vec<f64>> = Vec::with_capacity(spec.n_runs);
    for _ in 0..spec.n_runs {
        let mut placed = false;
        for _ in 0..200 {
            let mut x = Vec::with_capacity(spec.k);
            for _ in 0..spec.k {
                x.push(rng.f64_signed());
            }
            if feasible(&x, &spec.constraints) {
                pts.push(x);
                placed = true;
                break;
            }
        }
        if !placed {
            // Fallback: center point (may still fail constraints -> give up).
            let center = vec![0.0; spec.k];
            if !feasible(&center, &spec.constraints) {
                return None;
            }
            pts.push(center);
        }
    }
    Some(pts)
}

/// Generate the optimal design.
pub fn generate_optimal_design(
    spec: &DesignSpec,
    token: &CancelToken,
) -> Result<OptimalDesign, LeapError> {
    token.check()?;
    if spec.k < 1 {
        return Err(LeapError::InvalidInput("k must be >= 1".to_string()));
    }
    if spec.n_runs < 1 {
        return Err(LeapError::InvalidInput("n_runs must be >= 1".to_string()));
    }
    if spec.n_starts < 1 {
        return Err(LeapError::InvalidInput("n_starts must be >= 1".to_string()));
    }
    for c in &spec.constraints {
        if c.a.len() != spec.k {
            return Err(LeapError::InvalidInput(format!(
                "constraint a has length {} but k = {}",
                c.a.len(),
                spec.k
            )));
        }
        if !c.b.is_finite() || c.a.iter().any(|v| !v.is_finite()) {
            return Err(LeapError::InvalidInput("non-finite constraint".to_string()));
        }
    }
    let cols = basis_columns_for(spec);
    let p = cols.len();
    if spec.n_runs < p {
        return Err(LeapError::InsufficientData(format!(
            "n_runs ({}) must be >= p ({})",
            spec.n_runs, p
        )));
    }

    let mut best: Option<OptimalDesign> = None;
    let mut n_completed = 0;
    for start_idx in 0..spec.n_starts {
        token.check()?;
        let mut rng = Rng::new(spec.seed ^ (start_idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1));
        let Some(start) = random_start(spec, &mut rng) else {
            continue;
        };
        let (points, obj, iters, ok) = exchange(start, spec, token);
        if !ok {
            continue;
        }
        n_completed += 1;
        let better = match &best {
            Some(b) => is_better(obj, b.objective, spec.criterion, 0.0),
            None => true,
        };
        if better {
            best = Some(OptimalDesign {
                points,
                criterion: spec.criterion,
                objective: obj,
                column_names: cols.iter().map(|(_, n)| n.clone()).collect(),
                iterations: iters,
                n_starts_completed: 0, // patched below
            });
        }
    }
    let Some(mut result) = best else {
        return Err(LeapError::ConvergenceFailure(
            "no feasible start completed a coordinate-exchange pass".to_string(),
        ));
    };
    result.n_starts_completed = n_completed;
    Ok(result)
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Inputs for `design_diagnostics`.
#[derive(Debug, Clone)]
pub struct DiagnosticsInput<'a> {
    /// Design points (n_runs x k).
    pub points: &'a [Vec<f64>],
    /// Model order used to build the basis.
    pub model: ModelOrder,
    /// Signal size delta (response units).
    pub delta: f64,
    /// Noise level sigma (response units).
    pub sigma: f64,
    /// Two-sided alpha (default 0.05).
    pub alpha: f64,
    /// Optional reference design (same model + k) for D/G efficiencies.
    pub reference: Option<&'a [Vec<f64>]>,
}

/// Computed diagnostics for a design.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignDiagnostics {
    /// Number of runs used.
    pub n_used: usize,
    /// Number of basis terms.
    pub p: usize,
    /// p-th root determinant: (det M)^(1/p).
    pub det_root: f64,
    /// D-efficiency relative to the reference design (1.0 if none given).
    pub d_efficiency: Option<f64>,
    /// Average prediction variance sigma^2 * tr(M^-1 G).
    pub avg_prediction_variance: f64,
    /// Approximate maximum prediction variance over [-1,1]^k (deterministic grid).
    pub max_prediction_variance: f64,
    /// G-efficiency relative to the reference design (1.0 if none given).
    pub g_efficiency: Option<f64>,
    /// Per-term VIF (per basis column).
    pub vif: Vec<f64>,
    /// Correlation matrix of the coefficient estimates (unscaled, sigma^2 cancels).
    pub correlation: Vec<Vec<f64>>,
    /// Power for a planed effect of size delta at level alpha (see module docs).
    pub power: f64,
    /// Column names (basis order).
    pub column_names: Vec<String>,
}

/// Approximate max of `f(x)'M^-1 f(x)` over [-1,1]^k via deterministic grid.
fn max_prediction_variance(
    cols: &[(Vec<usize>, String)],
    inv: &[Vec<f64>],
    k: usize,
    sigma: f64,
    grid_per_factor: usize,
) -> f64 {
    let g = grid_per_factor.max(2);
    let mut best: f64 = 0.0;
    // Iterate over the tensor grid.
    let total = g.pow(k as u32);
    let mut idx = 0usize;
    for _ in 0..total {
        let mut rem = idx;
        let mut x = vec![0.0; k];
        for j in (0..k).rev() {
            x[j] = -1.0 + 2.0 * (rem % g) as f64 / (g - 1) as f64;
            rem /= g;
        }
        let fx = basis_eval(cols, &x);
        let mut v = 0.0;
        for a in 0..fx.len() {
            for b in 0..fx.len() {
                v += fx[a] * inv[a][b] * fx[b];
            }
        }
        best = best.max(v);
        idx += 1;
    }
    sigma * sigma * best
}

/// Compute design diagnostics.
pub fn design_diagnostics(input: &DiagnosticsInput<'_>) -> Result<DesignDiagnostics, LeapError> {
    let k = input.points.first().map(|p| p.len()).unwrap_or(0);
    if k < 1 {
        return Err(LeapError::InvalidInput("design points must have k >= 1 columns".to_string()));
    }
    if input.points.is_empty() {
        return Err(LeapError::InvalidInput("design has no points".to_string()));
    }
    if input.points.iter().any(|p| p.len() != k) {
        return Err(LeapError::InvalidInput("design points must all have equal width".to_string()));
    }
    if !input.delta.is_finite() || !input.sigma.is_finite() || input.sigma <= 0.0 {
        return Err(LeapError::InvalidInput("sigma must be finite and > 0".to_string()));
    }
    if !input.alpha.is_finite() || input.alpha <= 0.0 || input.alpha >= 1.0 {
        return Err(LeapError::InvalidInput("alpha must be in (0, 1)".to_string()));
    }

    let spec = DesignSpec {
        k,
        n_runs: input.points.len(),
        model: input.model,
        constraints: Vec::new(),
        criterion: Criterion::D, // unused for diagnostics
        n_starts: 1,
        max_iterations: 1,
        tolerance: 0.0,
        seed: 0,
    };

    let cols = basis_columns_for(&spec);
    let p = cols.len();
    let (_m, inv, logdet) = factor_mx(input.points, &spec).ok_or_else(|| {
        LeapError::Numerical("design matrix is rank deficient".to_string())
    })?;
    let det_root = (logdet / p as f64).exp();

    // Average prediction variance.
    let g = second_moment_tensor(&cols, k);
    let mut trace = 0.0;
    for i in 0..p {
        for j in 0..p {
            trace += inv[i][j] * g[j][i];
        }
    }
    let avg_var = input.sigma * input.sigma * trace;

    // Max prediction variance (deterministic grid).
    let max_var = max_prediction_variance(&cols, &inv, k, input.sigma, 21);

    // Efficiencies (relative to reference if provided).
    let (d_efficiency, g_efficiency) = match input.reference {
        Some(ref_points) => {
            if ref_points.is_empty() {
                return Err(LeapError::InvalidInput("reference design is empty".to_string()));
            }
            let ref_spec = DesignSpec {
                k,
                n_runs: ref_points.len(),
                model: input.model,
                ..spec.clone()
            };
            let (_rm, rinv, rlogdet) = factor_mx(ref_points, &ref_spec).ok_or_else(|| {
                LeapError::Numerical("reference design is rank deficient".to_string())
            })?;
            let ref_det_root = (rlogdet / p as f64).exp();
            let d_eff = det_root / ref_det_root;
            let ref_cols = basis_columns_for(&ref_spec);
            let ref_max = max_prediction_variance(&ref_cols, &rinv, k, input.sigma, 21);
            let g_eff = ref_max / max_var;
            (Some(d_eff), Some(g_eff))
        }
        None => (None, None),
    };

    // Per-term VIF via regressing column j on the others.
    let mut vif = Vec::with_capacity(p);
    let xmat: Vec<Vec<f64>> = input.points.iter().map(|pt| basis_eval(&cols, pt)).collect();
    for j in 0..p {
        let mut others: Vec<usize> = Vec::new();
        for l in 0..p {
            if l != j {
                others.push(l);
            }
        }
        // Sub-block M[others, others] and vector x_{others}' x_j.
        let m_others = others.len();
        let mut sub = vec![vec![0.0; m_others]; m_others];
        let mut rhs = vec![0.0; m_others];
        for row in &xmat {
            for a in 0..m_others {
                for b in 0..m_others {
                    sub[a][b] += row[others[a]] * row[others[b]];
                }
                rhs[a] += row[others[a]] * row[j];
            }
        }
        // Solve via faer Cholesky (small, dense).
        let mut sub_faer = Mat::from_fn(m_others, m_others, |i, jj| sub[i][jj]);
        let mut mem = MemBuffer::new(
            faer::linalg::cholesky::llt::factor::cholesky_in_place_scratch::<f64>(
                m_others,
                Par::Seq,
                Default::default(),
            ),
        );
        let mut stack = MemStack::new(&mut mem);
        if m_others > 0 {
            let ok = faer::linalg::cholesky::llt::factor::cholesky_in_place(
                sub_faer.as_mut(),
                Default::default(),
                Par::Seq,
                stack.rb_mut(),
                Default::default(),
            )
            .is_ok();
            if !ok {
                return Err(LeapError::Numerical(format!(
                    "VIF: sub-block for column {j} is not positive definite"
                )));
            }
        }
        // beta_j = sub^-1 rhs
        let mut beta_j = vec![0.0; m_others];
        if m_others > 0 {
            let mut mem2 = MemBuffer::new(
                faer::linalg::cholesky::llt::inverse::inverse_scratch::<f64>(m_others, Par::Seq),
            );
            let mut stack2 = MemStack::new(&mut mem2);
            let mut inv_sub = Mat::zeros(m_others, m_others);
            faer::linalg::cholesky::llt::inverse::inverse(
                inv_sub.as_mut(),
                sub_faer.as_ref(),
                Par::Seq,
                stack2.rb_mut(),
            );
            for a in 0..m_others {
                for b in 0..m_others {
                    beta_j[a] += inv_sub[(a, b)] * rhs[b];
                }
            }
        }
        // SSE and SST for column j
        let mut sse = 0.0;
        let mut sst = 0.0;
        let mean_j = xmat.iter().map(|r| r[j]).sum::<f64>() / xmat.len() as f64;
        for row in &xmat {
            let mut fitted = 0.0;
            for a in 0..m_others {
                fitted += row[others[a]] * beta_j[a];
            }
            sse += (row[j] - fitted).powi(2);
            sst += (row[j] - mean_j).powi(2);
        }
        let r_squared = if sst > 0.0 { 1.0 - sse / sst } else { 0.0 };
        let v = if sst > 0.0 && (1.0 - r_squared) > 1e-12 {
            1.0 / (1.0 - r_squared)
        } else {
            f64::INFINITY
        };
        vif.push(v);
    }

    // Correlation of estimates from inverse covariance.
    let mut correlation = vec![vec![0.0; p]; p];
    for i in 0..p {
        for j in 0..p {
            let denom = (inv[i][i] * inv[j][j]).sqrt();
            correlation[i][j] = if denom > 0.0 { inv[i][j] / denom } else { 0.0 };
        }
    }

    // Power for a planned effect of size delta at level alpha.
    let t_stat = if avg_var > 0.0 {
        input.delta / avg_var.sqrt()
    } else {
        0.0
    };
    let crit = Normal::new(0.0, 1.0).unwrap().inverse_cdf(1.0 - input.alpha / 2.0);
    let normal = Normal::new(0.0, 1.0).unwrap();
    let power = normal.cdf(t_stat - crit) + normal.cdf(-t_stat - crit);

    Ok(DesignDiagnostics {
        n_used: input.points.len(),
        p,
        det_root,
        d_efficiency,
        avg_prediction_variance: avg_var,
        max_prediction_variance: max_var,
        g_efficiency,
        vif,
        correlation,
        power,
        column_names: cols.iter().map(|(_, n)| n.clone()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_design(k: usize, n: usize, seed: u64) -> Vec<Vec<f64>> {
        let mut rng = Rng::new(seed);
        (0..n)
            .map(|_| (0..k).map(|_| rng.f64_signed()).collect())
            .collect()
    }

    fn feasible_design(k: usize, n: usize, constraints: &[Inequality], seed: u64) -> Vec<Vec<f64>> {
        let mut pts = Vec::new();
        let mut rng = Rng::new(seed);
        while pts.len() < n {
            let x: Vec<f64> = (0..k).map(|_| rng.f64_signed()).collect();
            if feasible(&x, constraints) {
                pts.push(x);
            }
        }
        pts
    }

    #[test]
    fn d_optimal_beats_random() {
        let k = 2;
        let n = 10;
        let mut spec = DesignSpec::new(k, n, ModelOrder::MainEffects, Criterion::D);
        spec.max_iterations = 60;
        let token = CancelToken::new();
        let optimal = generate_optimal_design(&spec, &token).unwrap();

        // Compare against a batch of deterministic random designs.
        let mut worst_random_obj = f64::NEG_INFINITY;
        for s in 0..8u64 {
            let rand = random_design(k, n, 1000 + s);
            if let Some(obj) = objective(&rand, &spec) {
                worst_random_obj = worst_random_obj.max(obj);
            }
        }
        assert!(
            optimal.objective > worst_random_obj,
            "optimal logdet {} should beat random {}",
            optimal.objective,
            worst_random_obj
        );
    }

    #[test]
    fn d_optimal_respects_constraints() {
        let k = 2;
        let n = 9;
        let constraints = vec![Inequality { a: vec![1.0, 1.0], b: 0.5 }];
        let mut spec = DesignSpec::new(k, n, ModelOrder::MainAndTwoFactor, Criterion::D);
        spec.constraints = constraints.clone();
        spec.seed = 42;
        let token = CancelToken::new();
        let optimal = generate_optimal_design(&spec, &token).unwrap();
        for pt in &optimal.points {
            for c in &constraints {
                let lhs: f64 = c.a.iter().zip(pt.iter()).map(|(a, x)| a * x).sum();
                assert!(
                    lhs <= c.b + 1e-9,
                    "constraint violated: {lhs} > {}",
                    c.b
                );
            }
            for &v in pt {
                assert!(v.abs() <= 1.0 + 1e-12);
            }
        }
    }

    #[test]
    fn i_optimal_respects_and_improves() {
        let k = 2;
        let n = 12;
        let constraints = vec![Inequality { a: vec![1.0, 0.5], b: 0.7 }];
        let mut spec = DesignSpec::new(k, n, ModelOrder::Quadratic, Criterion::I);
        spec.constraints = constraints.clone();
        spec.seed = 7;
        spec.max_iterations = 80;
        let token = CancelToken::new();
        let optimal = generate_optimal_design(&spec, &token).unwrap();
        for pt in &optimal.points {
            for c in &constraints {
                let lhs: f64 = c.a.iter().zip(pt.iter()).map(|(a, x)| a * x).sum();
                assert!(lhs <= c.b + 1e-9);
            }
        }
        // Feasible random design comparison.
        let rand = feasible_design(k, n, &constraints, 99);
        let rand_obj = objective(&rand, &spec).unwrap();
        assert!(
            optimal.objective <= rand_obj,
            "I-optimal {} should beat random {}",
            optimal.objective,
            rand_obj
        );
    }

    #[test]
    fn vif_and_correlation_sane() {
        let k = 2;
        let mut spec = DesignSpec::new(k, 10, ModelOrder::MainEffects, Criterion::D);
        spec.seed = 1;
        spec.max_iterations = 40;
        let token = CancelToken::new();
        let optimal = generate_optimal_design(&spec, &token).unwrap();
        let input = DiagnosticsInput {
            points: &optimal.points,
            model: ModelOrder::MainEffects,
            delta: 0.5,
            sigma: 1.0,
            alpha: 0.05,
            reference: Some(&optimal.points),
        };
        let d = design_diagnostics(&input).unwrap();
        assert_eq!(d.p, 3);
        assert_eq!(d.vif.len(), 3);
        for v in &d.vif {
            assert!(*v >= 1.0 - 1e-9, "VIF should be >= 1, got {v}");
        }
        // Self-reference efficiencies are exactly 1.
        assert!((d.d_efficiency.unwrap() - 1.0).abs() < 1e-9);
        assert!((d.g_efficiency.unwrap() - 1.0).abs() < 1e-9);
        // Correlation is symmetric with unit diagonal.
        for i in 0..d.p {
            assert!((d.correlation[i][i] - 1.0).abs() < 1e-9);
        }
        for i in 0..d.p {
            for j in 0..d.p {
                assert!((d.correlation[i][j] - d.correlation[j][i]).abs() < 1e-9);
            }
        }
        assert!(d.power > 0.0 && d.power <= 1.0);
    }

    #[test]
    fn power_increases_with_signal() {
        let points = random_design(2, 10, 3);
        let input_lo = DiagnosticsInput {
            points: &points,
            model: ModelOrder::MainEffects,
            delta: 0.1,
            sigma: 1.0,
            alpha: 0.05,
            reference: None,
        };
        let input_hi = DiagnosticsInput {
            points: &points,
            model: ModelOrder::MainEffects,
            delta: 1.0,
            sigma: 1.0,
            alpha: 0.05,
            reference: None,
        };
        let lo = design_diagnostics(&input_lo).unwrap();
        let hi = design_diagnostics(&input_hi).unwrap();
        assert!(hi.power > lo.power);
    }

    #[test]
    fn infeasible_center_returns_error() {
        let k = 2;
        let constraints = vec![Inequality { a: vec![1.0, 1.0], b: -2.5 }];
        let mut spec = DesignSpec::new(k, 6, ModelOrder::MainEffects, Criterion::D);
        spec.constraints = constraints;
        let token = CancelToken::new();
        let res = generate_optimal_design(&spec, &token);
        assert!(res.is_err(), "infeasible constraints must return an error");
    }

    #[test]
    fn main_and_two_factor_column_count() {
        let k = 3;
        let cols = basis_columns(ModelOrder::MainAndTwoFactor, k);
        // 1 + 3 + 3 = 7
        assert_eq!(cols.len(), 1 + 3 + 3);
        let cols = basis_columns(ModelOrder::Quadratic, k);
        // 1 + 3 + 3 + 3 = 10
        assert_eq!(cols.len(), 1 + 3 + 3 + 3);
        let cols = basis_columns(ModelOrder::MainEffects, k);
        assert_eq!(cols.len(), 1 + 3);
    }

    #[test]
    fn d_efficiency_relative_to_better_reference() {
        // Optimal design should have >= the random design efficiency, i.e.
        // d_efficiency(random | optimal) <= 1 and d_efficiency(optimal | optimal) = 1.
        let k = 2;
        let n = 12;
        let mut spec = DesignSpec::new(k, n, ModelOrder::MainEffects, Criterion::D);
        spec.max_iterations = 60;
        let token = CancelToken::new();
        let optimal = generate_optimal_design(&spec, &token).unwrap();
        let random = random_design(k, n, 12345);
        let input = DiagnosticsInput {
            points: &random,
            model: ModelOrder::MainEffects,
            delta: 0.5,
            sigma: 1.0,
            alpha: 0.05,
            reference: Some(&optimal.points),
        };
        let d = design_diagnostics(&input).unwrap();
        assert!(
            d.d_efficiency.unwrap() <= 1.0 + 1e-9,
            "random design efficiency should be <= 1"
        );
        assert!(d.d_efficiency.unwrap() > 0.0);
        let input_opt = DiagnosticsInput {
            points: &optimal.points,
            model: ModelOrder::MainEffects,
            delta: 0.5,
            sigma: 1.0,
            alpha: 0.05,
            reference: Some(&optimal.points),
        };
        let d_opt = design_diagnostics(&input_opt).unwrap();
        assert!((d_opt.d_efficiency.unwrap() - 1.0).abs() < 1e-9);
    }
}
