//! Analysis & profiler UI panel for the Leap desktop app (GPL-3.0-or-later).
//!
//! Renders the G3 vertical-slice analysis workflow against shared
//! `leap_core` types: OLS coefficient table (estimate, SE, t, p-value), model
//! summary (R², adj-R², residual SD, n), residual diagnostics summary and an
//! interactive 1D prediction profiler curve with 95% confidence / prediction
//! bands. When the current [`DatasetVersion`] no longer matches the result's
//! `dataset_version`, a stale-result banner with a one-click refit trigger is
//! shown.
//!
//! Layout is driven by a pure `AnalysisState` so that every piece of the
//! panel can be exercised in headless `egui::Context::run` tests. The panel
//! never refits on its own; it only *requests* a refit through
//! `AnalysisState::refit_requested` for the caller to act on.

use egui::{Color32, RichText, Ui};
use egui_plot::{Legend, Line, Plot, Polygon};
use leap_core::{CoefficientRow, DiagnosticsResult, DatasetVersion, OlsResult, ProfilerGrid};

/// Number of grid points used for the profiler prediction curve and bands.
pub const PROFILER_GRID_POINTS: usize = 48;

/// 95% quantile z-score used as the leading term of the t approximation.
const Z_975: f64 = 1.959_963_984_540_054;

const COLOR_STALE_BG: Color32 = Color32::from_rgb(0xF5, 0xE0, 0x8E);
const COLOR_STALE_TEXT: Color32 = Color32::from_rgb(0x4A, 0x33, 0x00);
const COLOR_MEAN: Color32 = Color32::from_rgb(0x22, 0x55, 0x99);
fn ci_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(0x44, 0x88, 0xCC, 60)
}
fn pi_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(0xCC, 0x44, 0x44, 38)
}

/// One grid point of a profiler curve with confidence and prediction bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandPoint {
    /// x value.
    pub x: f64,
    /// Mean prediction `intercept + slope * x`.
    pub mean: f64,
    /// 95% confidence-interval lower bound.
    pub ci_lo: f64,
    /// 95% confidence-interval upper bound.
    pub ci_hi: f64,
    /// 95% prediction-interval lower bound.
    pub pi_lo: f64,
    /// 95% prediction-interval upper bound.
    pub pi_hi: f64,
}

/// Purely-rendered-state for the analysis panel (GUI-agnostic; testable).
#[derive(Debug, Clone)]
pub struct AnalysisState {
    /// Current dataset version, supplied by the caller.
    pub current_version: DatasetVersion,
    /// The OLS result to display (fit on the version below).
    pub result: Option<OlsResult>,
    /// Residual diagnostics associated with `result` (optional).
    pub diagnostics: Option<DiagnosticsResult>,
    /// Factor profiler grid associated with `result` (optional).
    pub profiler_grid: Option<ProfilerGrid>,
    /// Name of the x column (used for labels).
    pub x_col: String,
    /// Name of the y column (used for labels).
    pub y_col: String,
    /// Mean of the x values over the fitted scope (required for the profiler).
    pub x_mean: f64,
    /// Sum of squared deviations of x around its mean (required for the profiler).
    pub x_sxx: f64,
    /// Inclusive lower bound of the profiler x range.
    pub x_min: f64,
    /// Inclusive upper bound of the profiler x range.
    pub x_max: f64,
    /// Whether to draw the confidence band.
    pub include_ci: bool,
    /// Whether to draw the prediction band.
    pub include_pi: bool,
    /// Set by the refit button; cleared by `reset_refit_request`.
    pub refit_requested: bool,
    /// True on the last rendered frame that the stale banner was visible.
    pub banner_present: bool,
    /// Number of profiler points drawn on the last frame (test/telemetry aid).
    pub profiler_points_rendered: usize,
    /// Screen rect of the refit button on the last rendered frame.
    pub last_refit_button_rect: Option<egui::Rect>,
}

impl AnalysisState {
    /// New empty state pinned to `current_version`.
    pub fn new(current_version: DatasetVersion) -> Self {
        Self {
            current_version,
            result: None,
            diagnostics: None,
            profiler_grid: None,
            x_col: "x".to_string(),
            y_col: "y".to_string(),
            x_mean: 0.0,
            x_sxx: 0.0,
            x_min: 0.0,
            x_max: 1.0,
            include_ci: true,
            include_pi: true,
            refit_requested: false,
            banner_present: false,
            profiler_points_rendered: 0,
            last_refit_button_rect: None,
        }
    }

    /// True when a result is present and was fitted on a different version.
    /// No result is never stale (there is nothing to show).
    pub fn is_stale(&self) -> bool {
        match &self.result {
            Some(r) => r.dataset_version != self.current_version,
            None => false,
        }
    }

    /// Clear the refit-requested flag after the caller acted on it.
    pub fn reset_refit_request(&mut self) {
        self.refit_requested = false;
    }
}

/// Adjusted R² given R², n and k (number of coefficients, including intercept).
/// Returns `None` when the denominator is not positive or n is too small.
pub fn adjusted_r_squared(r_squared: f64, n: usize, k: usize) -> Option<f64> {
    if n <= k + 1 {
        return None;
    }
    Some(1.0 - (1.0 - r_squared) * (n as f64 - 1.0) / (n as f64 - k as f64 - 1.0))
}

/// 95% two-sided t quantile for `df` degrees of freedom.
///
/// This is a documented approximation (z-expansion, Hill 1970 / "t_{0.975}"
/// series) used for UI band widths only; the fitted SEs/t-values come from
/// the fitted result and are not recomputed here.
pub fn t_critical_975(df: usize) -> f64 {
    if df == 0 {
        return f64::INFINITY;
    }
    let df = df as f64;
    let z = Z_975;
    z + (z.powi(3) + z) / (4.0 * df)
        + (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / (96.0 * df * df)
}

/// Extract (intercept, slope) from a coefficient table.
///
/// Conventions: a coefficient whose name contains "intercept" wins as the
/// intercept; the first remaining coefficient is the slope. Without a named
/// intercept, a 2-coefficient table is `(intercept, slope)` and a 1-coefficient
/// table is `(0.0, slope)`. Anything else returns `None` (marginal 1D profiler
/// not applicable).
pub fn ols_intercept_and_slope(coefficients: &[CoefficientRow]) -> Option<(f64, f64)> {
    if coefficients.is_empty() {
        return None;
    }
    if let Some(intercept_idx) = coefficients
        .iter()
        .position(|c| c.name.to_ascii_lowercase().contains("intercept"))
    {
        let intercept = coefficients[intercept_idx].estimate;
        let slope = coefficients
            .iter()
            .enumerate()
            .find_map(|(i, c)| (i != intercept_idx).then_some(c.estimate))?;
        return Some((intercept, slope));
    }
    match coefficients.len() {
        1 => Some((0.0, coefficients[0].estimate)),
        2 => Some((coefficients[0].estimate, coefficients[1].estimate)),
        _ => None,
    }
}

/// Compute prediction-band curve over `xs`.
///
/// Returns an empty vector when the model cannot be profiled (invalid or
/// degenerate inputs, e.g. Sxx <= 0, too few degrees of freedom).
pub fn prediction_bands(result: &OlsResult, x_mean: f64, x_sxx: f64, xs: &[f64]) -> Vec<BandPoint> {
    let Some((intercept, slope)) = ols_intercept_and_slope(&result.coefficients) else {
        return Vec::new();
    };
    let n = result.n_used;
    let k = result.coefficients.len();
    if n < k + 1 || !x_sxx.is_finite() || x_sxx <= 0.0 {
        return Vec::new();
    }
    let s = result.residual_sd;
    if !s.is_finite() || s < 0.0 {
        return Vec::new();
    }
    let df = n - k;
    let t = t_critical_975(df);
    let n_f = n as f64;
    xs.iter()
        .map(|&x| {
            let mean = intercept + slope * x;
            let dx = x - x_mean;
            let width_mean = s * (1.0 / n_f + dx * dx / x_sxx).sqrt();
            let width_pred = s * (1.0 + 1.0 / n_f + dx * dx / x_sxx).sqrt();
            BandPoint {
                x,
                mean,
                ci_lo: mean - t * width_mean,
                ci_hi: mean + t * width_mean,
                pi_lo: mean - t * width_pred,
                pi_hi: mean + t * width_pred,
            }
        })
        .collect()
}

/// Format a p-value for display: "<0.001" below 0.001, otherwise 4 decimals.
pub fn format_pvalue(p: f64) -> String {
    if !p.is_finite() {
        return "n/a".to_string();
    }
    if p < 0.001 {
        "<0.001".to_string()
    } else {
        format!("{p:.4}")
    }
}

/// Render the panel into `ui`, recording diagnostic state on `state`.
pub fn show(ui: &mut Ui, state: &mut AnalysisState) {
    ui.heading("Analysis & Profiler");
    ui.separator();

    if state.is_stale() {
        state.banner_present = true;
        render_stale_banner(ui, state);
        ui.add_space(4.0);
    } else {
        state.banner_present = false;
        state.last_refit_button_rect = None;
    }

    if state.result.is_none() {
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "No model result yet. Fit an OLS model to see coefficients, summary, diagnostics and profiler.",
        );
        return;
    }

    let result_snapshot = state.result.clone().expect("checked above");

    render_coefficient_table(ui, &result_snapshot);
    ui.add_space(4.0);
    render_model_summary(ui, &result_snapshot);
    ui.add_space(4.0);
    if let Some(diag) = &state.diagnostics {
        render_diagnostics(ui, diag);
        ui.add_space(4.0);
    }
    if let Some(grid) = &state.profiler_grid {
        render_profiler_grid(ui, grid);
        ui.add_space(4.0);
    }
    render_profiler_plot(ui, state, &result_snapshot);
}

/// Stale-result banner with the one-click refit trigger.
fn render_stale_banner(ui: &mut Ui, state: &mut AnalysisState) {
    let frame = egui::Frame::new()
        .fill(COLOR_STALE_BG)
        .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(0xB0, 0x8A, 0x2A)))
        .inner_margin(egui::Margin::symmetric(10_i8, 8_i8))
        .corner_radius(6.0);
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let current = state.current_version;
            let fitted = state.result.as_ref().map(|r| r.dataset_version).unwrap_or(current);
            ui.colored_label(
                COLOR_STALE_TEXT,
                RichText::new("⚠ Stale result").strong(),
            );
            ui.weak(format!("fitted on v{fitted}, current is v{current}"));
            let resp = ui.button("Refit");
            state.last_refit_button_rect = Some(resp.rect);
            if resp.clicked() {
                state.refit_requested = true;
            }
        });
    });
}

/// OLS coefficient table (estimate, SE, t, p-value).
fn render_coefficient_table(ui: &mut Ui, result: &OlsResult) {
    ui.label(RichText::new("Coefficients").strong());
    egui::Grid::new("analysis_coefficients")
        .num_columns(5)
        .min_col_width(40.0)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for header in ["Term", "Estimate", "SE", "t", "p-value"] {
                ui.strong(header);
            }
            ui.end_row();
            for row in &result.coefficients {
                ui.label(RichText::new(&row.name).monospace());
                ui.monospace(format!("{:.6}", row.estimate));
                ui.monospace(format!("{:.6}", row.std_error));
                ui.monospace(format!("{:.4}", row.t_stat));
                ui.monospace(format_pvalue(row.p_value));
                ui.end_row();
            }
        });
}

/// Model summary block: R², adj-R², residual SD, n.
fn render_model_summary(ui: &mut Ui, result: &OlsResult) {
    ui.label(RichText::new("Model summary").strong());
    let k = result.coefficients.len();
    let adj = adjusted_r_squared(result.r_squared, result.n_used, k);
    let adj_s = adj.map(|r| format!("{r:.4}")).unwrap_or_else(|| "n/a".to_string());
    let scope = if result.selected_only { "selected subset" } else { "full dataset" };
    egui::Grid::new("analysis_summary")
        .num_columns(2)
        .spacing([12.0, 3.0])
        .show(ui, |ui| {
            ui.weak("R²");
            ui.monospace(format!("{:.4}", result.r_squared));
            ui.end_row();
            ui.weak("Adjusted R²");
            ui.monospace(adj_s);
            ui.end_row();
            ui.weak("Residual SD");
            ui.monospace(format!("{:.6}", result.residual_sd));
            ui.end_row();
            ui.weak("n used");
            ui.monospace(format!("{}", result.n_used));
            ui.end_row();
            ui.weak("Scope");
            ui.monospace(scope);
            ui.end_row();
        });
}

/// Residual diagnostics summary.
fn render_diagnostics(ui: &mut Ui, diagnostics: &DiagnosticsResult) {
    ui.label(RichText::new("Residual diagnostics").strong());
    egui::Grid::new("analysis_diagnostics")
        .num_columns(2)
        .spacing([12.0, 3.0])
        .show(ui, |ui| {
            ui.weak("Mean residual");
            ui.monospace(format!("{:.6}", diagnostics.mean_residual));
            ui.end_row();
            ui.weak("Residual SD");
            ui.monospace(format!("{:.6}", diagnostics.residual_sd));
            ui.end_row();
            ui.weak("Mean |residual|");
            ui.monospace(format!("{:.6}", diagnostics.mean_abs_residual));
            ui.end_row();
            ui.weak("Skewness");
            ui.monospace(format!("{:.4}", diagnostics.skewness));
            ui.end_row();
            ui.weak("Kurtosis");
            ui.monospace(format!("{:.4}", diagnostics.kurtosis));
            ui.end_row();
        });
}

/// Factor profiler grid (one row per factor level).
fn render_profiler_grid(ui: &mut Ui, grid: &ProfilerGrid) {
    ui.label(RichText::new("Factor profiler").strong());
    egui::Grid::new("analysis_profiler_grid")
        .num_columns(4)
        .min_col_width(40.0)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for header in ["Factor level", "Mean", "SD", "n"] {
                ui.strong(header);
            }
            ui.end_row();
            for slice in &grid.slices {
                let label = if slice.factor.is_empty() {
                    slice.level.clone()
                } else {
                    format!("{}={}", slice.factor, slice.level)
                };
                ui.label(RichText::new(label).monospace());
                ui.monospace(format!("{:.4}", slice.mean));
                ui.monospace(format!("{:.4}", slice.sd));
                ui.monospace(format!("{}", slice.n));
                ui.end_row();
            }
        });
}

/// Interactive 1D prediction profiler curve with CI/PI bands.
fn render_profiler_plot(ui: &mut Ui, state: &mut AnalysisState, result: &OlsResult) {
    ui.label(RichText::new("Prediction profiler").strong());

    if result.n_used < 3 || result.coefficients.is_empty() {
        ui.weak("Not enough data to draw the profiler.");
        state.profiler_points_rendered = 0;
        return;
    }

    ui.horizontal(|ui| {
        ui.checkbox(&mut state.include_ci, "95% CI band");
        ui.checkbox(&mut state.include_pi, "95% PI band");
    });

    let (x_min, x_max) = if state.x_max > state.x_min {
        (state.x_min, state.x_max)
    } else {
        (state.x_min - 1.0, state.x_min + 1.0)
    };
    let n_points = PROFILER_GRID_POINTS;
    let xs: Vec<f64> = (0..n_points)
        .map(|i| x_min + (x_max - x_min) * (i as f64 / (n_points - 1) as f64))
        .collect();
    let bands = prediction_bands(result, state.x_mean, state.x_sxx, &xs);
    state.profiler_points_rendered = bands.len();

    if bands.is_empty() {
        ui.weak("Profiler unavailable: missing x-mean/Sxx or degenerate fit.");
        return;
    }

    let prof_h = (ui.available_height() * 0.55).clamp(210.0, 620.0);
    let plot = Plot::new("analysis_profiler")
        .height(prof_h)
        .legend(Legend::default())
        .x_axis_label(state.x_col.clone())
        .y_axis_label(state.y_col.clone())
        .allow_zoom(true)
        .allow_scroll(false)
        .show_grid(true)
        .show_background(false);

    plot.show(ui, |plot_ui| {
        if state.include_pi {
            fill_band(plot_ui, &bands, |b| b.pi_lo, |b| b.pi_hi, pi_fill(), "95% PI");
        }
        if state.include_ci {
            fill_band(plot_ui, &bands, |b| b.ci_lo, |b| b.ci_hi, ci_fill(), "95% CI");
        }
        let mean_points: Vec<[f64; 2]> = bands.iter().map(|b| [b.x, b.mean]).collect();
        plot_ui.line(
            Line::new(mean_points.clone())
                .name("Mean prediction")
                .stroke(egui::Stroke::new(2.0_f32, COLOR_MEAN)),
        );
        plot_ui.points(
            egui_plot::Points::new(mean_points)
                .name("Mean")
                .color(COLOR_MEAN)
                .radius(2.0_f32),
        );
    });
}

/// Fill a vertical band between two boundary functions across adjacent x
/// points, one small polygon per segment (convex hull of a quad == the quad).
fn fill_band(
    plot_ui: &mut egui_plot::PlotUi,
    bands: &[BandPoint],
    lo: impl Fn(&BandPoint) -> f64,
    hi: impl Fn(&BandPoint) -> f64,
    fill: Color32,
    name: &str,
) {
    for seg in bands.windows(2) {
        let (a, b) = (&seg[0], &seg[1]);
        let series: Vec<[f64; 2]> = vec![
            [a.x, lo(a)],
            [b.x, lo(b)],
            [b.x, hi(b)],
            [a.x, hi(a)],
        ];
        plot_ui.polygon(
            Polygon::new(series)
                .fill_color(fill)
                .stroke(egui::Stroke::new(0.0_f32, fill))
                .name(name),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{CoefficientRow, DiagnosticsResult, OlsResult, ProfilerGrid, ProfilerSlice};

    // -----------------------------------------------------------------------
    // Fixtures
    // -----------------------------------------------------------------------

    fn sample_result() -> OlsResult {
        OlsResult {
            dataset_version: DatasetVersion(1),
            n_used: 50,
            selected_only: false,
            coefficients: vec![
                CoefficientRow {
                    name: "(Intercept)".to_string(),
                    estimate: 1.0,
                    std_error: 0.2,
                    t_stat: 5.0,
                    p_value: 0.0002,
                },
                CoefficientRow {
                    name: "x".to_string(),
                    estimate: 2.0,
                    std_error: 0.1,
                    t_stat: 20.0,
                    p_value: 0.00001,
                },
            ],
            r_squared: 0.85,
            residual_sd: 1.5,
            rss: 116.5,
            tss: 779.0,
        }
    }

    fn sample_diagnostics() -> DiagnosticsResult {
        DiagnosticsResult {
            n_used: 50,
            mean_residual: 0.001,
            residual_sd: 1.5,
            skewness: 0.12,
            kurtosis: 3.02,
            mean_abs_residual: 1.18,
        }
    }

    fn sample_grid() -> ProfilerGrid {
        ProfilerGrid {
            slices: vec![
                ProfilerSlice {
                    factor: "group".to_string(),
                    level: "a".to_string(),
                    mean: 10.0,
                    sd: 1.0,
                    n: 12,
                },
                ProfilerSlice {
                    factor: "group".to_string(),
                    level: "b".to_string(),
                    mean: 14.0,
                    sd: 1.4,
                    n: 12,
                },
            ],
            factor_order: vec!["group".to_string()],
        }
    }

    fn ready_state() -> AnalysisState {
        let mut state = AnalysisState::new(DatasetVersion(1));
        state.result = Some(sample_result());
        state.diagnostics = Some(sample_diagnostics());
        state.profiler_grid = Some(sample_grid());
        state.x_col = "x".to_string();
        state.y_col = "y".to_string();
        state.x_mean = 50.0;
        state.x_sxx = 5000.0;
        state.x_min = 0.0;
        state.x_max = 100.0;
        state
    }

    // -----------------------------------------------------------------------
    // Headless egui helpers
    // -----------------------------------------------------------------------

    fn screen() -> egui::Vec2 {
        egui::vec2(1024.0, 900.0)
    }

    fn frame(ctx: &egui::Context, state: &mut AnalysisState, tick: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    fn frame_with_events(
        ctx: &egui::Context,
        state: &mut AnalysisState,
        tick: f64,
        events: Vec<egui::Event>,
    ) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    // -----------------------------------------------------------------------
    // Pure logic
    // -----------------------------------------------------------------------

    #[test]
    fn stale_detection_on_version_bump() {
        let mut state = ready_state();
        assert!(!state.is_stale());
        state.current_version = DatasetVersion(2);
        assert!(state.is_stale());
        // Matching versions again clears the flag.
        state.current_version = DatasetVersion(1);
        assert!(!state.is_stale());
        // No result => never stale.
        let mut empty = AnalysisState::new(DatasetVersion(99));
        assert!(!empty.is_stale());
        empty.profiler_points_rendered = 0;
    }

    #[test]
    fn adjusted_r_squared_matches_definition() {
        // r2=0.5, n=20, k=2: adj = 1 - 0.5*19/17
        let adj = adjusted_r_squared(0.5, 20, 2).unwrap();
        let expected = 1.0 - 0.5 * 19.0 / 17.0;
        assert!((adj - expected).abs() < 1e-12);
        assert!(adjusted_r_squared(0.5, 3, 2).is_none());
    }

    #[test]
    fn t_critical_975_is_reasonable() {
        let df = 30;
        let t = t_critical_975(df);
        // True t_{0.975}(30) ≈ 2.042; the approximation must stay within 1%.
        assert!((t - 2.042).abs() < 0.03, "t={t}");
        assert!(t_critical_975(1) > 2.0, "small df must exceed normal quantile");
        assert!(t_critical_975(0).is_infinite());
    }

    #[test]
    fn intercept_and_slope_extraction_conventions() {
        let named = vec![
            CoefficientRow { name: "(Intercept)".into(), estimate: 2.5, std_error: 0.3, t_stat: 8.3, p_value: 0.0 },
            CoefficientRow { name: "x".into(), estimate: 1.7, std_error: 0.1, t_stat: 17.0, p_value: 0.0 },
        ];
        assert_eq!(ols_intercept_and_slope(&named), Some((2.5, 1.7)));

        let unnamed = vec![
            CoefficientRow { name: "a".into(), estimate: 1.0, std_error: 0.1, t_stat: 10.0, p_value: 0.0 },
            CoefficientRow { name: "b".into(), estimate: 2.0, std_error: 0.1, t_stat: 20.0, p_value: 0.0 },
        ];
        assert_eq!(ols_intercept_and_slope(&unnamed), Some((1.0, 2.0)));

        let single = vec![CoefficientRow {
            name: "x".into(), estimate: 3.0, std_error: 0.1, t_stat: 30.0, p_value: 0.0,
        }];
        assert_eq!(ols_intercept_and_slope(&single), Some((0.0, 3.0)));

        let many = vec![
            CoefficientRow { name: "a".into(), estimate: 1.0, std_error: 0.1, t_stat: 10.0, p_value: 0.0 },
            CoefficientRow { name: "b".into(), estimate: 2.0, std_error: 0.1, t_stat: 20.0, p_value: 0.0 },
            CoefficientRow { name: "c".into(), estimate: 3.0, std_error: 0.1, t_stat: 30.0, p_value: 0.0 },
        ];
        assert!(ols_intercept_and_slope(&many).is_none());
        assert!(ols_intercept_and_slope(&[]).is_none());
    }

    #[test]
    fn prediction_bands_are_ordered_and_widen_away_from_mean() {
        let result = sample_result();
        let xs: Vec<f64> = (0..=100).map(|i| i as f64).collect();
        let bands = prediction_bands(&result, 50.0, 5000.0, &xs);
        assert_eq!(bands.len(), 101);
        for b in &bands {
            assert!(b.ci_lo <= b.mean && b.mean <= b.ci_hi);
            assert!(b.pi_lo <= b.ci_lo && b.pi_hi >= b.ci_hi, "PI must contain CI");
            // Mean prediction follows y = 1 + 2x.
            assert!((b.mean - (1.0 + 2.0 * b.x)).abs() < 1e-12);
        }
        let center = bands[50];
        let edge = bands[0];
        let center_width = center.ci_hi - center.ci_lo;
        let edge_width = edge.ci_hi - edge.ci_lo;
        assert!(edge_width > center_width * 2.5, "CI widens away from x_mean");
    }

    #[test]
    fn prediction_bands_reject_degenerate_inputs() {
        let result = sample_result();
        assert!(prediction_bands(&result, 50.0, 0.0, &[0.0, 1.0]).is_empty());
        assert!(prediction_bands(&result, 50.0, f64::NAN, &[0.0, 1.0]).is_empty());
        let mut too_few = sample_result();
        too_few.n_used = 1;
        assert!(prediction_bands(&too_few, 50.0, 5000.0, &[0.0, 1.0]).is_empty());
    }

    #[test]
    fn pvalue_formatting_handles_extremes() {
        assert_eq!(format_pvalue(0.00001), "<0.001");
        assert_eq!(format_pvalue(0.04), "0.0400");
        assert_eq!(format_pvalue(f64::NAN), "n/a");
        assert_eq!(format_pvalue(f64::INFINITY), "n/a");
    }

    // -----------------------------------------------------------------------
    // Headless rendering
    // -----------------------------------------------------------------------

    #[test]
    fn empty_state_renders_without_panic() {
        let ctx = egui::Context::default();
        let mut state = AnalysisState::new(DatasetVersion(1));
        frame(&ctx, &mut state, 0.0);
        assert!(!state.banner_present);
    }

    #[test]
    fn fresh_result_renders_without_banner() {
        let ctx = egui::Context::default();
        let mut state = ready_state();
        frame(&ctx, &mut state, 0.0);
        assert!(!state.banner_present, "fresh result must not show the stale banner");
        assert_eq!(state.profiler_points_rendered, PROFILER_GRID_POINTS);
        assert!(!state.refit_requested);
    }

    #[test]
    fn stale_result_shows_banner_and_refit_button_click_sets_flag() {
        let ctx = egui::Context::default();
        let mut state = ready_state();
        state.current_version = DatasetVersion(2); // bump version after fitting

        frame(&ctx, &mut state, 0.0);
        assert!(state.banner_present, "stale banner must be visible");
        let rect = state
            .last_refit_button_rect
            .expect("banner renders a Refit button");
        let center = rect.center();

        // Press + release on the Refit button (single click).
        let press = vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ];
        frame_with_events(&ctx, &mut state, 0.1, press);
        assert!(!state.refit_requested, "click not yet committed on press");

        let release = vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }];
        frame_with_events(&ctx, &mut state, 0.2, release);
        assert!(state.refit_requested, "one click must request a refit");
    }

    #[test]
    fn profiler_render_counts_points_and_toggles_bands() {
        let ctx = egui::Context::default();
        let mut state = ready_state();
        frame(&ctx, &mut state, 0.0);
        assert_eq!(state.profiler_points_rendered, PROFILER_GRID_POINTS);

        // Toggling the CI checkbox must not break rendering.
        state.include_ci = false;
        frame(&ctx, &mut state, 0.1);
        assert_eq!(state.profiler_points_rendered, PROFILER_GRID_POINTS);

        state.include_pi = false;
        frame(&ctx, &mut state, 0.2);
        assert_eq!(state.profiler_points_rendered, PROFILER_GRID_POINTS);
    }

    #[test]
    fn version_bump_keeps_panel_visible_with_banner_on_subsequent_frames() {
        let ctx = egui::Context::default();
        let mut state = ready_state();
        frame(&ctx, &mut state, 0.0);
        assert!(!state.banner_present);

        state.current_version = DatasetVersion(2);
        for i in 1..=3 {
            frame(&ctx, &mut state, i as f64 / 100.0);
            assert!(state.banner_present, "banner must persist on frame {i}");
        }
    }
}
