//! Prediction profiler for fitted OLS models.
//!
//! Given a fitted OLS model (coefficients including the intercept, the
//! (X'X)^-1 covariance factor, the residual SD, the residual degrees of
//! freedom, predictor means/ranges and the current settings), evaluates 1D
//! prediction slices: one predictor is varied over a grid while the other
//! predictors hold at their current settings. For each grid point the slice
//! reports the predicted mean response, the 95% confidence interval for the
//! mean response, and the 95% prediction interval for a new observation.
//!
//! Conventions (documented per STATISTICAL_ENGINE.md / ADR-0004):
//! - `coefficients[0]` is the intercept; `coefficients[j]` (j = 1..=p) are
//!   slopes for predictors 1..=p.
//! - `cov_factor[i][j]` is the (i, j) entry of (X'X)^-1 in the same
//!   coefficient ordering, so `var(yhat) = residual_sd^2 * x' (X'X)^-1 x`.
//! - Intervals use a two-sided t critical value with `df` residual degrees of
//!   freedom, computed by bisection against statrs' Student-t CDF.
//! - Prediction intervals widen relative to confidence intervals by the
//!   extra factor `sqrt(1 + x' (X'X)^-1 x)`, which accounts for the residual
//!   variance of a new observation.
//! - Points outside the predictor's observed range are flagged via
//!   `in_range = false` (extrapolation), they are never clamped.

use faer::linalg::matmul::matmul;
use faer::{Accum, Mat, Par};
use leap_core::LeapError;
use serde::{Deserialize, Serialize};
use statrs::distribution::{ContinuousCDF, StudentsT};

/// One predictor descriptor: observed mean and range, plus its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictorSpec {
    pub name: String,
    pub mean: f64,
    pub min: f64,
    pub max: f64,
}

/// A fitted OLS model as consumed by the profiler.
///
/// `coefficients[0]` is the intercept, `coefficients[j]` (j = 1..=p) the slope
/// for the j-th predictor. `cov_factor` is the (p+1) x (p+1) matrix (X'X)^-1
/// in the same ordering. `settings` holds the current value of each predictor
/// (length p).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OlsProfileModel {
    pub coefficients: Vec<f64>,
    pub cov_factor: Vec<Vec<f64>>,
    pub residual_sd: f64,
    pub df: usize,
    pub predictors: Vec<PredictorSpec>,
    pub settings: Vec<f64>,
}

/// One grid point of a prediction slice.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProfilerPoint {
    pub x: f64,
    pub predicted_y: f64,
    /// 95% confidence interval for the mean response (yhat ± t * SE(yhat)).
    pub ci_lower: f64,
    pub ci_upper: f64,
    /// 95% prediction interval for a new observation (widens by residual variance).
    pub pi_lower: f64,
    pub pi_upper: f64,
    /// False when the point falls outside the predictor's observed range (extrapolation).
    pub in_range: bool,
}

/// A 1D prediction slice for one predictor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfilerSlice {
    pub predictor: String,
    pub points: Vec<ProfilerPoint>,
}

/// Inverse-CDF of the Student-t distribution (two-sided 95%) via bisection.
///
/// statrs 0.18 exposes the t CDF but not its inverse; bisection on [0, 1000]
/// with 200 iterations is deterministic and accurate to ~1e-12.
fn t_critical(df: usize) -> Result<f64, LeapError> {
    if df == 0 {
        return Err(LeapError::InvalidInput(
            "residual df must be >= 1 for t-based intervals".to_string(),
        ));
    }
    let t = StudentsT::new(0.0, 1.0, df as f64).map_err(|e| {
        LeapError::Numerical(format!("invalid Student-t parameters: {e}"))
    })?;
    let target = 0.975;
    let mut lo = 0.0_f64; // cdf(0) = 0.5 < target
    let mut hi = 100.0_f64; // cdf(100) >> target for any df
    // Widen if needed (very small df have tails that reach 100 slowly).
    while t.cdf(hi) < target {
        hi *= 2.0;
        if hi > 1e6 {
            return Err(LeapError::Numerical(
                "t critical value search did not converge".to_string(),
            ));
        }
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if t.cdf(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(0.5 * (lo + hi))
}

/// Build the (p+1) design vector (intercept 1.0, then predictor values).
fn design_vector(model: &OlsProfileModel, varying: usize, x: f64) -> Vec<f64> {
    let mut v = Vec::with_capacity(model.predictors.len() + 1);
    v.push(1.0);
    for (j, &s) in model.settings.iter().enumerate() {
        v.push(if j == varying { x } else { s });
    }
    v
}

impl OlsProfileModel {
    /// Validate structural consistency of the model.
    pub fn validate(&self) -> Result<(), LeapError> {
        let p = self.predictors.len();
        if p == 0 {
            return Err(LeapError::InvalidInput(
                "model must have at least one predictor".to_string(),
            ));
        }
        if self.coefficients.len() != p + 1 {
            return Err(LeapError::InvalidInput(format!(
                "coefficients must have {} entries (intercept + {} predictors), got {}",
                p + 1,
                p,
                self.coefficients.len()
            )));
        }
        if self.settings.len() != p {
            return Err(LeapError::InvalidInput(format!(
                "settings must have {} entries, got {}",
                p,
                self.settings.len()
            )));
        }
        if self.cov_factor.len() != p + 1
            || self.cov_factor.iter().any(|row| row.len() != p + 1)
        {
            return Err(LeapError::InvalidInput(format!(
                "cov_factor must be ({}) x ({})",
                p + 1,
                p + 1
            )));
        }
        if !self.residual_sd.is_finite() || self.residual_sd <= 0.0 {
            return Err(LeapError::InvalidInput(
                "residual_sd must be finite and > 0".to_string(),
            ));
        }
        if self.df == 0 {
            return Err(LeapError::InvalidInput(
                "df must be >= 1".to_string(),
            ));
        }
        for (j, pred) in self.predictors.iter().enumerate() {
            if !pred.mean.is_finite() || !pred.min.is_finite() || !pred.max.is_finite() {
                return Err(LeapError::InvalidInput(format!(
                    "predictor {j} has non-finite mean/range"
                )));
            }
            if pred.min > pred.max {
                return Err(LeapError::InvalidInput(format!(
                    "predictor {j} has min > max"
                )));
            }
            if !self.settings[j].is_finite() {
                return Err(LeapError::InvalidInput(format!(
                    "settings[{j}] must be finite"
                )));
            }
            if !self.coefficients.iter().all(|c| c.is_finite())
                || self.cov_factor.iter().flatten().any(|v| !v.is_finite())
            {
                return Err(LeapError::InvalidInput(
                    "coefficients and cov_factor must be finite".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Build the (p+1) x 1 faer column vector for the given design point.
    fn design_column(&self, varying: usize, x: f64) -> Mat<f64> {
        let v = design_vector(self, varying, x);
        let mut m = Mat::zeros(v.len(), 1);
        for (i, &val) in v.iter().enumerate() {
            m[(i, 0)] = val;
        }
        m
    }

    /// Quadratic form q = x' (X'X)^-1 x via faer matvec.
    fn design_quadratic_form(&self, x_col: &Mat<f64>) -> f64 {
        let p1 = self.predictors.len() + 1;
        let mut cov = Mat::zeros(p1, p1);
        for i in 0..p1 {
            for j in 0..p1 {
                cov[(i, j)] = self.cov_factor[i][j];
            }
        }
        let mut wx = Mat::zeros(p1, 1);
        // wx = cov * x
        matmul(&mut wx, Accum::Replace, &cov, x_col, 1.0, Par::Seq);
        let mut q = 0.0;
        for i in 0..p1 {
            q += x_col[(i, 0)] * wx[(i, 0)];
        }
        q
    }

    /// Evaluate the slice for the given predictor (0-based) over `grid`.
    ///
    /// Other predictors hold at `settings`. Points outside the predictor's
    /// observed range are returned with `in_range = false`.
    pub fn profile_predictor(
        &self,
        predictor: usize,
        grid: &[f64],
    ) -> Result<ProfilerSlice, LeapError> {
        self.validate()?;
        if predictor >= self.predictors.len() {
            return Err(LeapError::InvalidInput(format!(
                "predictor index {predictor} out of range ({} predictors)",
                self.predictors.len()
            )));
        }
        if grid.is_empty() {
            return Err(LeapError::InvalidInput(
                "grid must not be empty".to_string(),
            ));
        }
        for &x in grid {
            if !x.is_finite() {
                return Err(LeapError::InvalidInput(
                    "grid points must be finite".to_string(),
                ));
            }
        }

        let t_crit = t_critical(self.df)?;
        let pred = &self.predictors[predictor];
        let mut points = Vec::with_capacity(grid.len());

        for &x in grid {
            let x_col = self.design_column(predictor, x);
            let p1 = self.predictors.len() + 1;

            // yhat = c0*1 + sum cj*xj
            let mut yhat = self.coefficients[0];
            for j in 1..p1 {
                yhat += self.coefficients[j] * x_col[(j, 0)];
            }

            let q = self.design_quadratic_form(&x_col);
            let var_mean = self.residual_sd * self.residual_sd * q;
            let se_mean = var_mean.max(0.0).sqrt();

            let ci_half = t_crit * se_mean;
            // PI half-width: residual variance of a new observation plus mean variance.
            let pi_half = t_crit * (self.residual_sd * self.residual_sd * (1.0 + q)).max(0.0).sqrt();

            points.push(ProfilerPoint {
                x,
                predicted_y: yhat,
                ci_lower: yhat - ci_half,
                ci_upper: yhat + ci_half,
                pi_lower: yhat - pi_half,
                pi_upper: yhat + pi_half,
                in_range: x >= pred.min && x <= pred.max,
            });
        }

        Ok(ProfilerSlice {
            predictor: pred.name.clone(),
            points,
        })
    }

    /// Evaluate slices for every predictor over `grid`.
    pub fn profile_all(&self, grid: &[f64]) -> Result<Vec<ProfilerSlice>, LeapError> {
        (0..self.predictors.len())
            .map(|j| self.profile_predictor(j, grid))
            .collect()
    }
}

/// Evenly spaced grid over [min, max] with `n` points (`n >= 2` required,
/// endpoints included).
pub fn even_grid(min: f64, max: f64, n: usize) -> Result<Vec<f64>, LeapError> {
    if !min.is_finite() || !max.is_finite() {
        return Err(LeapError::InvalidInput(
            "grid bounds must be finite".to_string(),
        ));
    }
    if min >= max {
        return Err(LeapError::InvalidInput(
            "grid min must be < max".to_string(),
        ));
    }
    if n < 2 {
        return Err(LeapError::InvalidInput(
            "grid needs at least 2 points".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(min + (max - min) * (i as f64) / ((n - 1) as f64));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag_cov(vals: &[f64]) -> Vec<Vec<f64>> {
        vals.iter()
            .enumerate()
            .map(|(i, &v)| {
                vals.iter()
                    .enumerate()
                    .map(|(j, _)| if i == j { v } else { 0.0 })
                    .collect()
            })
            .collect()
    }

    /// Centered model: 2 predictors, means = 0, range [-10, 10], settings = means.
    /// y = 0.5 + 2.0*x1 - 1.0*x2, diag cov, df = 20, residual_sd = 2.0.
    fn centered_model() -> OlsProfileModel {
        OlsProfileModel {
            coefficients: vec![0.5, 2.0, -1.0],
            cov_factor: diag_cov(&[0.10, 0.20, 0.20]),
            residual_sd: 2.0,
            df: 20,
            predictors: vec![
                PredictorSpec { name: "x1".to_string(), mean: 0.0, min: -10.0, max: 10.0 },
                PredictorSpec { name: "x2".to_string(), mean: 0.0, min: -10.0, max: 10.0 },
            ],
            settings: vec![0.0, 0.0],
        }
    }

    #[test]
    fn exact_midpoint_prediction() {
        let model = centered_model();
        let grid = even_grid(-10.0, 10.0, 5).unwrap();
        let slice = model.profile_predictor(0, &grid).unwrap();
        assert_eq!(slice.predictor, "x1");
        // Midpoint of the range is x = 0; predicted y = intercept + b*0 = 0.5.
        let mid = &slice.points[2];
        assert!((mid.x - 0.0).abs() < 1e-12);
        assert!((mid.predicted_y - 0.5).abs() < 1e-12);
        // Predicted y is linear in x: at x = 10, yhat = 0.5 + 20.0.
        let hi = &slice.points[4];
        assert!((hi.x - 10.0).abs() < 1e-12);
        assert!((hi.predicted_y - 20.5).abs() < 1e-10);
    }

    #[test]
    fn pi_wider_than_ci_everywhere() {
        let model = centered_model();
        let grid = even_grid(-10.0, 10.0, 21).unwrap();
        for j in 0..2 {
            let slice = model.profile_predictor(j, &grid).unwrap();
            for p in &slice.points {
                assert!(
                    p.pi_lower < p.ci_lower,
                    "PI must be wider: pi_lower {} !< ci_lower {}",
                    p.pi_lower, p.ci_lower
                );
                assert!(p.pi_upper > p.ci_upper);
                // Widths: PI strictly wider.
                let ci_w = p.ci_upper - p.ci_lower;
                let pi_w = p.pi_upper - p.pi_lower;
                assert!(pi_w > ci_w, "PI width {pi_w} must exceed CI width {ci_w}");
            }
        }
    }

    #[test]
    fn symmetric_widening_away_from_mean() {
        let model = centered_model();
        let grid = vec![-8.0, -4.0, 0.0, 4.0, 8.0];
        let slice = model.profile_predictor(0, &grid).unwrap();
        let half = |i: usize| 0.5 * (slice.points[i].ci_upper - slice.points[i].ci_lower);

        // Symmetric half-widths at equal distances from the mean.
        assert!((half(0) - half(4)).abs() < 1e-12);
        assert!((half(1) - half(3)).abs() < 1e-12);

        // Widening away from the mean.
        assert!(half(2) < half(1));
        assert!(half(1) < half(0));
        assert!(half(2) < half(3));
        assert!(half(3) < half(4));

        // Also true for the prediction interval half-width.
        let pi_half = |i: usize| 0.5 * (slice.points[i].pi_upper - slice.points[i].pi_lower);
        assert!((pi_half(0) - pi_half(4)).abs() < 1e-12);
        assert!(pi_half(2) < pi_half(1) && pi_half(1) < pi_half(0));
    }

    #[test]
    fn in_range_flags_extrapolation() {
        let model = centered_model();
        let grid = vec![-15.0, -10.0, 0.0, 10.0, 15.0];
        let slice = model.profile_predictor(1, &grid).unwrap();
        let flags: Vec<bool> = slice.points.iter().map(|p| p.in_range).collect();
        assert_eq!(flags, vec![false, true, true, true, false]);
    }

    #[test]
    fn exact_ci_and_pi_half_widths_numeric() {
        // Known values: t(20),975 = 2.08596355..., q = 0.2 * x^2 (diag cov, centered).
        let model = centered_model();
        let grid = vec![2.0];
        let slice = model.profile_predictor(0, &grid).unwrap();
        let p = &slice.points[0];
        let t = t_critical(20).unwrap();
        assert!((t - 2.0859635495).abs() < 1e-6);
        let q = 0.10 + 0.2 * 2.0 * 2.0; // intercept term + target slope term
        let sig2: f64 = 4.0;
        let expected_ci_half = t * (sig2 * q).sqrt();
        let expected_pi_half = t * (sig2 * (1.0 + q)).sqrt();
        assert!(((p.ci_upper - p.ci_lower) / 2.0 - expected_ci_half).abs() < 1e-12);
        assert!(((p.pi_upper - p.pi_lower) / 2.0 - expected_pi_half).abs() < 1e-12);
        // Mean response yhat = 0.5 + 2*2 = 4.5.
        assert!((p.predicted_y - 4.5).abs() < 1e-12);
    }

    #[test]
    fn even_grid_endpoints_and_count() {
        let g = even_grid(-10.0, 10.0, 5).unwrap();
        assert_eq!(g.len(), 5);
        assert!((g[0] - (-10.0)).abs() < 1e-12);
        assert!((g[4] - 10.0).abs() < 1e-12);
        assert!((g[2] - 0.0).abs() < 1e-12);
        assert!(even_grid(5.0, 1.0, 3).is_err());
        assert!(even_grid(0.0, 1.0, 1).is_err());
    }

    #[test]
    fn validation_errors() {
        let mut model = centered_model();
        model.settings.pop();
        assert!(model.profile_predictor(0, &[0.0]).is_err());

        let mut model = centered_model();
        model.coefficients.pop();
        assert!(model.profile_predictor(0, &[0.0]).is_err());

        let mut model = centered_model();
        model.residual_sd = 0.0;
        assert!(model.profile_predictor(0, &[0.0]).is_err());

        let mut model = centered_model();
        model.df = 0;
        assert!(model.profile_predictor(0, &[0.0]).is_err());

        let model = centered_model();
        assert!(model.profile_predictor(2, &[0.0]).is_err());
        assert!(model.profile_predictor(0, &[]).is_err());
        assert!(model.profile_predictor(0, &[f64::NAN]).is_err());
    }

    #[test]
    fn profile_all_returns_one_slice_per_predictor() {
        let model = centered_model();
        let grid = vec![0.0, 5.0, 10.0];
        let slices = model.profile_all(&grid).unwrap();
        assert_eq!(slices.len(), 2);
        assert_eq!(slices[0].predictor, "x1");
        assert_eq!(slices[1].predictor, "x2");
        assert_eq!(slices[0].points.len(), 3);
    }

    #[test]
    fn extrapolation_outside_range_is_flagged_not_clamped() {
        let model = centered_model();
        let grid = vec![25.0];
        let slice = model.profile_predictor(0, &grid).unwrap();
        let p = &slice.points[0];
        assert!(!p.in_range);
        // Predicted response is the raw linear model, not clamped to the range.
        assert!((p.predicted_y - 50.5).abs() < 1e-10);
    }

    #[test]
    fn non_centered_model_uses_settings() {
        // settings not at means: x2 fixed at 3.0.
        let mut model = centered_model();
        model.settings = vec![2.0, 3.0];
        let slice = model.profile_predictor(0, &[2.0]).unwrap();
        let p = &slice.points[0];
        // yhat = 0.5 + 2*2 + (-1)*3 = 1.5
        assert!((p.predicted_y - 1.5).abs() < 1e-12);
    }

    #[test]
    fn t_critical_matches_known_values() {
        // t(df=30),975 ≈ 2.0423; t(df=10),975 ≈ 2.2281
        assert!((t_critical(30).unwrap() - 2.042272).abs() < 1e-4);
        assert!((t_critical(10).unwrap() - 2.228139).abs() < 1e-4);
        assert!(t_critical(0).is_err());
    }
}
