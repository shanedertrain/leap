//! Derringer-Suich (1980) multi-response desirability profiling & optimization.
//!
//! Implements the classic Derringer-Suich (1980) desirability approach:
//! each response is converted to a desirability `d_i(y)` in `[0, 1]` via a
//! goal (Maximize / Minimize / Target) with lower/upper indifference points
//! `(s, t)` (in raw response units) and a weight. The composite overall
//! desirability is the weighted geometric mean
//!
//! ```text
//! D = (prod_i d_i^{w_i})^(1 / sum_i w_i)
//! ```
//!
//! and is 0 if any `d_i == 0` (per Derringer & Suich, any response at zero
//! desirability disqualifies the point).
//!
//! Shape conventions (linear between the indifference points, clamped to
//! `[0, 1]`):
//! - Maximize: `0` at `y <= s`, `1` at `y >= t`, else `(y - s) / (t - s)`.
//! - Minimize: `1` at `y <= s`, `0` at `y >= t`, else `(t - y) / (t - s)`.
//! - Target (target `tau`): `1` at `y = tau`; `(y - s) / (tau - s)` for
//!   `s <= y < tau`; `(t - y) / (t - tau)` for `tau < y <= t`; `0` otherwise.
//!
//! Non-finite or NaN responses map to desirability 0 so the composite is
//! always well-defined and the optimizer never sees NaN.

use leap_core::{DesirabilityGoal, DesirabilitySpec, LeapError};

/// Shape exponents are not separately parameterized: the spec carries
/// `s`/`t` (lower/upper indifference points, raw units) and `weight`, so the
/// shape is the classic linear form. Weights enter only the composite.

/// Individual desirability `d_i(y)` for one response, in `[0, 1]`.
pub fn individual_desirability(spec: &DesirabilitySpec, y: f64) -> f64 {
    if !y.is_finite() {
        return 0.0;
    }
    let d = match spec.goal {
        DesirabilityGoal::Maximize => {
            if y <= spec.s {
                0.0
            } else if y >= spec.t {
                1.0
            } else if spec.t <= spec.s {
                0.0
            } else {
                (y - spec.s) / (spec.t - spec.s)
            }
        }
        DesirabilityGoal::Minimize => {
            if y <= spec.s {
                1.0
            } else if y >= spec.t {
                0.0
            } else if spec.t <= spec.s {
                0.0
            } else {
                (spec.t - y) / (spec.t - spec.s)
            }
        }
        DesirabilityGoal::Target { target } => {
            if !target.is_finite() {
                0.0
            } else if (target - spec.s).abs() < f64::EPSILON && (spec.t - target).abs() < f64::EPSILON {
                // Degenerate: no usable span on both sides.
                0.0
            } else if y < target {
                if y <= spec.s || target <= spec.s {
                    0.0
                } else {
                    ((y - spec.s) / (target - spec.s)).clamp(0.0, 1.0)
                }
            } else if y > target {
                if y >= spec.t || target >= spec.t {
                    0.0
                } else {
                    ((spec.t - y) / (spec.t - target)).clamp(0.0, 1.0)
                }
            } else {
                1.0
            }
        }
    };
    if d.is_finite() { d.clamp(0.0, 1.0) } else { 0.0 }
}

/// Composite overall desirability `D = (prod d_i^w_i)^(1 / sum w_i)`.
/// Returns 0 when any response has desirability 0 (or when the weight sum is
/// not positive), matching Derringer-Suich.
pub fn composite_desirability(specs: &[DesirabilitySpec], ys: &[f64]) -> f64 {
    if specs.len() != ys.len() || specs.is_empty() {
        return 0.0;
    }
    let mut weighted_sum = 0.0;
    let mut weights = 0.0;
    for (spec, &y) in specs.iter().zip(ys.iter()) {
        let d = individual_desirability(spec, y);
        if d <= 0.0 {
            return 0.0;
        }
        let w = spec.weight.max(0.0);
        weighted_sum += w * d.ln();
        weights += w;
    }
    if weights <= 0.0 {
        return 0.0;
    }
    (weighted_sum / weights).exp().clamp(0.0, 1.0)
}

/// A boxed response predictor: maps full factor settings (all factors) to the
/// predicted response value for one response.
pub type Predictor = dyn Fn(&[f64]) -> f64;

/// One response model: a name plus a predictor.
pub struct ResponseModel {
    pub name: String,
    pub predict: Box<Predictor>,
}

impl ResponseModel {
    pub fn new<F>(name: impl Into<String>, predict: F) -> Self
    where
        F: Fn(&[f64]) -> f64 + 'static,
    {
        ResponseModel {
            name: name.into(),
            predict: Box::new(predict),
        }
    }
}

/// One point of a profiler slice.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfiledPoint {
    pub factor_name: String,
    /// Value of the varied factor at this grid point.
    pub x: f64,
    /// Predicted response for each response model, in the same order as the specs.
    pub responses: Vec<f64>,
    /// Individual desirability for each response.
    pub desirabilities: Vec<f64>,
    /// Composite desirability D at this grid point.
    pub composite: f64,
}

/// Slice of the profiler: varies one factor over `grid` while holding the
/// other factors at `fixed` settings.
///
/// `fixed.len()` must equal the number of factors; the value at
/// `factor_index` is ignored (replaced by the grid).
pub fn profile_slice(
    models: &[ResponseModel],
    specs: &[DesirabilitySpec],
    factor_index: usize,
    grid: &[f64],
    fixed: &[f64],
    factor_names: &[String],
    bounds: &[(f64, f64)],
) -> Result<Vec<ProfiledPoint>, LeapError> {
    if models.len() != specs.len() {
        return Err(LeapError::InvalidInput(
            "profile_slice: models and specs length mismatch".into(),
        ));
    }
    if fixed.len() != bounds.len() {
        return Err(LeapError::InvalidInput(
            "profile_slice: fixed settings length must equal number of factors".into(),
        ));
    }
    if factor_index >= bounds.len() {
        return Err(LeapError::InvalidInput(
            "profile_slice: factor_index out of range".into(),
        ));
    }
    if factor_names.len() != bounds.len() {
        return Err(LeapError::InvalidInput(
            "profile_slice: factor_names length mismatch".into(),
        ));
    }
    let (lo, hi) = bounds[factor_index];
    if !(lo < hi) || !lo.is_finite() || !hi.is_finite() {
        return Err(LeapError::InvalidInput(
            "profile_slice: invalid bound for varied factor".into(),
        ));
    }
    if grid.is_empty() {
        return Err(LeapError::InvalidInput(
            "profile_slice: grid is empty".into(),
        ));
    }
    let mut out = Vec::with_capacity(grid.len());
    for &x in grid {
        if !x.is_finite() || x < lo || x > hi {
            return Err(LeapError::InvalidInput(format!(
                "profile_slice: grid point {x} outside bounds [{lo}, {hi}]"
            )));
        }
        let mut settings = fixed.to_vec();
        settings[factor_index] = x;
        let responses: Vec<f64> = models.iter().map(|m| (m.predict)(&settings)).collect();
        let desirabilities: Vec<f64> = specs
            .iter()
            .zip(responses.iter())
            .map(|(s, &y)| individual_desirability(s, y))
            .collect();
        let composite = composite_desirability(specs, &responses);
        out.push(ProfiledPoint {
            factor_name: factor_names[factor_index].clone(),
            x,
            responses,
            desirabilities,
            composite,
        });
    }
    Ok(out)
}

/// Deterministic bounds for one factor.
pub type Bounds = Vec<(f64, f64)>;

/// Result of a multi-start optimization run.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimizationResult {
    /// Factor settings achieving the maximum composite desirability.
    pub settings: Vec<f64>,
    /// Maximum composite desirability found.
    pub composite: f64,
    /// Number of Nelder-Mead iterations used in the winning run.
    pub iterations: usize,
    /// Number of multi-starts tried.
    pub starts: usize,
}

/// Evaluate composite desirability for a full settings vector.
pub fn composite_at(models: &[ResponseModel], specs: &[DesirabilitySpec], settings: &[f64]) -> f64 {
    let responses: Vec<f64> = models.iter().map(|m| (m.predict)(settings)).collect();
    composite_desirability(specs, &responses)
}

/// Clamp a point to box bounds.
fn clamp_to_bounds(x: &mut [f64], bounds: &Bounds) {
    for (xi, &(lo, hi)) in x.iter_mut().zip(bounds.iter()) {
        *xi = xi.clamp(lo, hi);
    }
}

/// Nelder-Mead simplex optimizer (minimize f) with box clipping.
/// Deterministic: no randomness, fixed simplex scaling.
fn nelder_mead<F>(f: &mut F, x0: &[f64], bounds: &Bounds, max_iter: usize) -> (Vec<f64>, f64, usize)
where
    F: FnMut(&[f64]) -> f64,
{
    let n = x0.len();
    let mut simplex: Vec<(Vec<f64>, f64)> = Vec::with_capacity(n + 1);
    let mut x = x0.to_vec();
    clamp_to_bounds(&mut x, bounds);
    let fx = f(&x);
    simplex.push((x.clone(), fx));
    for i in 0..n {
        let mut xi = x.clone();
        let (lo, hi) = bounds[i];
        let span = (hi - lo).max(1e-6);
        xi[i] = (xi[i] + 0.05 * span).min(hi);
        if xi[i] == x[i] {
            xi[i] = (xi[i] - 0.05 * span).max(lo);
        }
        clamp_to_bounds(&mut xi, bounds);
        let fv = f(&xi);
        simplex.push((xi, fv));
    }
    simplex.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut iter = 0;
    loop {
        if iter >= max_iter {
            break;
        }
        let best = simplex[0].clone();
        let worst = simplex[n].clone();
        // Convergence: max spread of values tiny.
        if (worst.1 - best.1).abs() < 1e-12 {
            break;
        }
        iter += 1;
        // Centroid of all but the best.
        let mut centroid = vec![0.0; n];
        for (pt, _) in &simplex[1..] {
            for (c, &v) in centroid.iter_mut().zip(pt.iter()) {
                *c += v;
            }
        }
        for c in centroid.iter_mut() {
            *c /= n as f64;
        }
        let mut reflected = vec![0.0; n];
        for (r, (&p, &c)) in reflected.iter_mut().zip(best.0.iter().zip(centroid.iter())) {
            *r = c + 1.0 * (c - p);
        }
        clamp_to_bounds(&mut reflected, bounds);
        let fr = f(&reflected);

        if fr < simplex[1].1 {
            // Expansion.
            let mut expanded = vec![0.0; n];
            for (e, (&r, &c)) in expanded.iter_mut().zip(reflected.iter().zip(centroid.iter())) {
                *e = c + 2.0 * (r - c);
            }
            clamp_to_bounds(&mut expanded, bounds);
            let fe = f(&expanded);
            if fe < fr {
                simplex[n] = (expanded, fe);
            } else {
                simplex[n] = (reflected, fr);
            }
        } else if fr < simplex[n].1 {
            simplex[n] = (reflected, fr);
        } else {
            // Contraction.
            let mut contracted = vec![0.0; n];
            if fr < best.1 {
                for (c_pt, (&r, &c)) in contracted.iter_mut().zip(reflected.iter().zip(centroid.iter())) {
                    *c_pt = c + 0.5 * (r - c);
                }
                clamp_to_bounds(&mut contracted, bounds);
                let fc = f(&contracted);
                if fc <= fr {
                    simplex[n] = (contracted, fc);
                } else {
                    // Shrink toward best.
                    for i in 1..=n {
                        let mut pt = vec![0.0; n];
                        for (p, (&b, &s_pt)) in pt.iter_mut().zip(best.0.iter().zip(simplex[i].0.iter())) {
                            *p = b + 0.5 * (s_pt - b);
                        }
                        clamp_to_bounds(&mut pt, bounds);
                        let fv = f(&pt);
                        simplex[i] = (pt, fv);
                    }
                }
            } else {
                for (c_pt, (&r, &c)) in contracted.iter_mut().zip(reflected.iter().zip(centroid.iter())) {
                    *c_pt = c - 2.0 * (r - c);
                }
                clamp_to_bounds(&mut contracted, bounds);
                let fc = f(&contracted);
                if fc < fr {
                    simplex[n] = (contracted, fc);
                } else {
                    for i in 1..=n {
                        let mut pt = vec![0.0; n];
                        for (p, (&b, &s_pt)) in pt.iter_mut().zip(best.0.iter().zip(simplex[i].0.iter())) {
                            *p = b + 0.5 * (s_pt - b);
                        }
                        clamp_to_bounds(&mut pt, bounds);
                        let fv = f(&pt);
                        simplex[i] = (pt, fv);
                    }
                }
            }
        }
        simplex.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    }
    let (pt, val) = simplex.into_iter().next().unwrap();
    (pt, val, iter)
}

/// Golden-section search maximizing composite desirability over one coordinate,
/// holding others fixed. Deterministic.
fn coordinate_ascent(models: &[ResponseModel], specs: &[DesirabilitySpec], settings: &mut [f64], bounds: &Bounds) {
    for i in 0..settings.len() {
        let (lo, hi) = bounds[i];
        let mut a = lo;
        let mut b = hi;
        let phi_inv = 0.5 * (5.0f64.sqrt() - 1.0); // ~0.618
        let mut c = b - phi_inv * (b - a);
        let mut d = a + phi_inv * (b - a);
        let mut fc = composite_at(models, specs, &settings_with_x(settings, i, c));
        let mut fd = composite_at(models, specs, &settings_with_x(settings, i, d));
        for _ in 0..200 {
            if (b - a).abs() < 1e-12 * (hi - lo).max(1.0) {
                break;
            }
            if fc < fd {
                a = c;
                c = d;
                fc = fd;
                d = a + phi_inv * (b - a);
                fd = composite_at(models, specs, &settings_with_x(settings, i, d));
            } else {
                b = d;
                d = c;
                fd = fc;
                c = b + phi_inv * (a - b);
                fc = composite_at(models, specs, &settings_with_x(settings, i, c));
            }
        }
        let x_best = if fc >= fd { c } else { d };
        let mut cand = settings.to_vec();
        cand[i] = x_best;
        let d_best = composite_at(models, specs, &cand);
        let current = composite_at(models, specs, settings);
        if d_best > current {
            settings[i] = x_best;
        }
    }
}

fn settings_with_x(settings: &[f64], i: usize, x: f64) -> Vec<f64> {
    let mut s = settings.to_vec();
    s[i] = x;
    s
}

/// Multi-start coordinate-ascent Nelder-Mead optimizer.
///
/// For each starting point: run Nelder-Mead (maximizing composite desirability
/// via negation), then a full coordinate-ascent sweep. Keep the best result
/// across starts. Fully deterministic.
pub fn optimize_desirability(
    models: &[ResponseModel],
    specs: &[DesirabilitySpec],
    bounds: &Bounds,
    starts: &[Vec<f64>],
    max_iter: usize,
) -> Result<OptimizationResult, LeapError> {
    if models.len() != specs.len() {
        return Err(LeapError::InvalidInput(
            "optimize_desirability: models and specs length mismatch".into(),
        ));
    }
    if bounds.len() != starts.first().map(|s| s.len()).unwrap_or(0) && !starts.is_empty() {
        return Err(LeapError::InvalidInput(
            "optimize_desirability: starting points inconsistent with bounds".into(),
        ));
    }
    for (i, &(lo, hi)) in bounds.iter().enumerate() {
        if !(lo < hi) || !lo.is_finite() || !hi.is_finite() {
            return Err(LeapError::InvalidInput(format!(
                "optimize_desirability: invalid bound for factor {i}"
            )));
        }
    }
    let owned_starts;
    let starts = if starts.is_empty() {
        let n = bounds.len();
        let mut v = Vec::new();
        v.push(bounds.iter().map(|&(lo, hi)| (lo + hi) / 2.0).collect::<Vec<_>>());
        let bits = 2usize.pow(n.min(4) as u32);
        for bits_val in 0..bits {
            let mut pt = Vec::with_capacity(n);
            for (i, &(lo, hi)) in bounds.iter().enumerate() {
                pt.push(if bits_val & (1 << (i % 4)) != 0 { hi } else { lo });
            }
            v.push(pt);
        }
        owned_starts = v;
        &owned_starts
    } else {
        starts
    };

    let mut best: Option<(Vec<f64>, f64, usize)> = None;
    for start in starts {
        if start.len() != bounds.len() {
            return Err(LeapError::InvalidInput(
                "optimize_desirability: start length mismatch".into(),
            ));
        }
        let mut settings = start.to_vec();
        clamp_to_bounds(&mut settings, bounds);

        let mut f = |x: &[f64]| -> f64 { -composite_at(models, specs, x) };
        let (x_nm, _, iters) = nelder_mead(&mut f, &settings, bounds, max_iter);
        let mut current = x_nm;
        coordinate_ascent(models, specs, &mut current, bounds);

        let d = composite_at(models, specs, &current);
        let better = match best.as_ref() {
            Some((_, bd, _)) => d > *bd,
            None => true,
        };
        if better {
            best = Some((current, d, iters));
        }
    }

    let (settings, composite, iterations) = best.unwrap();
    Ok(OptimizationResult {
        settings,
        composite,
        iterations,
        starts: starts.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::DesirabilityGoal;

    fn maximize(s: f64, t: f64, weight: f64) -> DesirabilitySpec {
        DesirabilitySpec {
            response_name: "r".into(),
            goal: DesirabilityGoal::Maximize,
            low: s,
            high: t,
            weight,
            s,
            t,
        }
    }

    fn minimize(s: f64, t: f64, weight: f64) -> DesirabilitySpec {
        DesirabilitySpec {
            response_name: "r".into(),
            goal: DesirabilityGoal::Minimize,
            low: s,
            high: t,
            weight,
            s,
            t,
        }
    }

    fn target(target: f64, s: f64, t: f64, weight: f64) -> DesirabilitySpec {
        DesirabilitySpec {
            response_name: "r".into(),
            goal: DesirabilityGoal::Target { target },
            low: s,
            high: t,
            weight,
            s,
            t,
        }
    }

    #[test]
    fn maximize_shape() {
        let spec = maximize(1.0, 5.0, 1.0);
        assert_eq!(individual_desirability(&spec, 0.0), 0.0);
        assert_eq!(individual_desirability(&spec, 1.0), 0.0);
        assert!((individual_desirability(&spec, 3.0) - 0.5).abs() < 1e-12);
        assert_eq!(individual_desirability(&spec, 5.0), 1.0);
        assert_eq!(individual_desirability(&spec, 6.0), 1.0);
    }

    #[test]
    fn minimize_shape() {
        let spec = minimize(1.0, 5.0, 1.0);
        assert_eq!(individual_desirability(&spec, 0.5), 1.0);
        assert_eq!(individual_desirability(&spec, 1.0), 1.0);
        assert!((individual_desirability(&spec, 2.0) - 0.75).abs() < 1e-12);
        assert_eq!(individual_desirability(&spec, 5.0), 0.0);
        assert_eq!(individual_desirability(&spec, 6.0), 0.0);
    }

    #[test]
    fn target_shape() {
        let spec = target(5.0, 2.0, 8.0, 1.0);
        assert_eq!(individual_desirability(&spec, 5.0), 1.0);
        assert!((individual_desirability(&spec, 3.5) - 0.5).abs() < 1e-12);
        assert!((individual_desirability(&spec, 6.5) - 0.5).abs() < 1e-12);
        assert_eq!(individual_desirability(&spec, 1.0), 0.0);
        assert_eq!(individual_desirability(&spec, 9.0), 0.0);
    }

    #[test]
    fn composite_weighted_geometric_mean() {
        let specs = vec![maximize(0.0, 1.0, 1.0), maximize(0.0, 1.0, 3.0)];
        // d_1 = 0.5, d_2 = 1.0
        let d = composite_desirability(&specs, &[0.5, 1.0]);
        let expected = (0.5f64.powf(1.0) * 1.0f64.powf(3.0)).powf(1.0 / 4.0);
        assert!((d - expected).abs() < 1e-12);
        // any zero desirability -> 0
        assert_eq!(composite_desirability(&specs, &[0.0, 1.0]), 0.0);
        assert_eq!(composite_desirability(&specs, &[0.5, 0.0]), 0.0);
    }

    #[test]
    fn profiler_slice_reports_all_stages() {
        let models = vec![
            ResponseModel::new("y1", |s: &[f64]| s[0] + 2.0 * s[1]),
            ResponseModel::new("y2", |s: &[f64]| s[0] * s[1]),
        ];
        let specs = vec![
            maximize(0.0, 10.0, 1.0),
            minimize(0.0, 10.0, 1.0),
        ];
        let factor_names = vec!["x1".to_string(), "x2".to_string()];
        let bounds = vec![(0.0, 10.0), (0.0, 4.0)];
        let fixed = vec![3.0, 2.0];
        let grid = vec![0.0, 5.0, 10.0];
        let slice = profile_slice(&models, &specs, 0, &grid, &fixed, &factor_names, &bounds).unwrap();
        assert_eq!(slice.len(), 3);
        // x1 = 0: y1 = 4.0, y2 = 0.0 -> d1 = 0.4, d2 = 1.0 -> D = (0.4^1 * 1^1)^(1/2) = sqrt(0.4)
        assert!((slice[0].responses[0] - 4.0).abs() < 1e-12);
        assert!((slice[0].responses[1] - 0.0).abs() < 1e-12);
        assert!((slice[0].desirabilities[0] - 0.4).abs() < 1e-12);
        assert!((slice[0].desirabilities[1] - 1.0).abs() < 1e-12);
        assert!((slice[0].composite - 0.4f64.sqrt()).abs() < 1e-12);
        // x1 = 5: y1 = 9.0, y2 = 10.0 -> d1 = 0.9, d2 = 0.0 -> D = 0
        assert!((slice[1].responses[0] - 9.0).abs() < 1e-12);
        assert_eq!(slice[1].composite, 0.0);
        // x1 = 10: y1 = 14 -> d1 = 1, y2 = 20 -> d2 = 0
        assert_eq!(slice[2].responses[0], 14.0);
        assert_eq!(slice[2].composite, 0.0);
    }

    #[test]
    fn optimizer_finds_optimum() {
        // one factor x in [0,1]; y1 = x (maximize), y2 = 1 - x (maximize)
        let models = vec![
            ResponseModel::new("y1", |s: &[f64]| s[0]),
            ResponseModel::new("y2", |s: &[f64]| 1.0 - s[0]),
        ];
        let specs = vec![
            maximize(0.2, 0.8, 1.0),
            maximize(0.2, 0.8, 1.0),
        ];
        let bounds = vec![(0.0, 1.0)];
        let starts = vec![vec![0.1], vec![0.9]];
        let result = optimize_desirability(&models, &specs, &bounds, &starts, 500).unwrap();
        assert!(result.settings[0] > 0.45 && result.settings[0] < 0.55);
        assert!((result.composite - 0.5).abs() < 0.05);
        assert!(result.starts >= 2);
    }

    #[test]
    fn optimizer_two_factors_box_bounds() {
        // y1 = x1 + x2 (maximize), y2 = (1 - x1) + (1 - x2) (maximize)? keep separable:
        // y1 = x1 (max), y2 = x2 (max); optimal at corner (1,1) -> D=1
        let models = vec![
            ResponseModel::new("y1", |s: &[f64]| s[0]),
            ResponseModel::new("y2", |s: &[f64]| s[1]),
        ];
        let specs = vec![
            maximize(0.0, 1.0, 1.0),
            maximize(0.0, 1.0, 1.0),
        ];
        let bounds = vec![(0.0, 1.0), (0.0, 1.0)];
        let starts = vec![vec![0.5, 0.5]];
        let result = optimize_desirability(&models, &specs, &bounds, &starts, 500).unwrap();
        assert!((result.settings[0] - 1.0).abs() < 1e-6);
        assert!((result.settings[1] - 1.0).abs() < 1e-6);
        assert!((result.composite - 1.0).abs() < 1e-9);
    }
}
