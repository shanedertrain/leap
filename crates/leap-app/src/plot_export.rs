//! Universal plot scene builders & Export Plot dialog for all LEAP chart
//! families (GPL-3.0-or-later).
//!
//! Produces deterministic [`leap_plot::export::PlotScene`] scenes that render
//! identically to vector SVG and crisp high-DPI PNG (`1x`..`4x`) across:
//! - Core statistical reports (`Distribution`, `Fit Y by X`, `Fit Model`,
//!   `Multivariate`, `Contingency`)
//! - Interactive Graph Builder (all 6 layers, smoother, color grouping, wrap
//!   faceting, hidden-row omission, and labeled-row annotations)
//! - Engineering workbenches (`DOE`, `Quality`, `Reliability`, `Time Series &
//!   DSP`, `Bayesian & Mixed Models`)
//! - Modern Docked views (`Linked Scatter`, `Linked Histogram`, `Prediction Profiler`)

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use leap_core::{LeapError, RowId};
use leap_plot::export::{
    padded_bounds, write_scene_file, ChartFrame, ExportFormat, ExportOptions, ExportOutcome,
    FrameConfig, LegendItem, LegendKind, PlotScene, PlotTheme, TextAnchor,
};
use serde::{Deserialize, Serialize};

use crate::analysis::prediction_bands;
use crate::bayes_panel::ConjugateMethod;
use crate::plots::{
    builder_distinct_wrap_levels, builder_prep_columnar, histogram_bins, histogram_bins_columnar,
    BuilderPoint, ScatterPoint,
};
use crate::reliability_panel::{alt_predict, fit_life_test, km_curve, life_log_at_p_se, SurvivalObs};
use crate::report::{GraphLayer, ReportVisual, ReportWindow};
use crate::timeseries_panel::{acf, butterworth_lowpass, compute_forecast, pacf, spectral_summary};
use crate::LeapApp;

/// Identifies any chart/plot inside a running [`LeapApp`] for SVG/PNG export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlotExportTarget {
    Report {
        window_id: u64,
        #[serde(default)]
        chart: Option<String>,
    },
    GraphBuilder,
    DoeDesirability,
    QualitySpc,
    QualityCapability,
    QualityGageRr,
    ReliabilityKm,
    ReliabilityLifeTest,
    ReliabilityCoxAlt,
    TsForecast,
    TsAcf,
    TsPacf,
    TsPsd,
    TsFilter,
    BayesConjugate,
    BayesMcmc,
    BayesLmm,
    LinkedScatter,
    LinkedHistogram,
    AnalysisProfiler,
}

impl PlotExportTarget {
    /// Human-readable display title for dialog headers and status messages.
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            Self::Report { window_id, chart } => match chart {
                Some(c) => format!("Report #{window_id} ({c})"),
                None => format!("Report #{window_id}"),
            },
            Self::GraphBuilder => "Graph Builder".to_string(),
            Self::DoeDesirability => "DOE Desirability Profiler".to_string(),
            Self::QualitySpc => "Quality — SPC Control Chart".to_string(),
            Self::QualityCapability => "Quality — Capability Histogram".to_string(),
            Self::QualityGageRr => "Quality — Gage R&R Variance".to_string(),
            Self::ReliabilityKm => "Reliability — Kaplan-Meier Survival".to_string(),
            Self::ReliabilityLifeTest => "Reliability — Life Test Quantiles".to_string(),
            Self::ReliabilityCoxAlt => "Reliability — ALT Life Extrapolation".to_string(),
            Self::TsForecast => "Time Series — Forecast".to_string(),
            Self::TsAcf => "Time Series — ACF".to_string(),
            Self::TsPacf => "Time Series — PACF".to_string(),
            Self::TsPsd => "DSP — Welch PSD".to_string(),
            Self::TsFilter => "DSP — Butterworth Lowpass".to_string(),
            Self::BayesConjugate => "Bayesian — Conjugate Posterior".to_string(),
            Self::BayesMcmc => "Bayesian — MCMC Posterior HDI".to_string(),
            Self::BayesLmm => "Mixed Models — BLUP Random Intercepts".to_string(),
            Self::LinkedScatter => "Linked Scatter Plot".to_string(),
            Self::LinkedHistogram => "Linked Histogram".to_string(),
            Self::AnalysisProfiler => "OLS Prediction Profiler".to_string(),
        }
    }

    /// Suggested default filename stem (safe lowercase ASCII).
    #[must_use]
    pub fn filename_stem(&self) -> String {
        match self {
            Self::Report { window_id, chart } => match chart {
                Some(c) => format!("leap_report_{window_id}_{}", sanitize_stem(c)),
                None => format!("leap_report_{window_id}"),
            },
            Self::GraphBuilder => "leap_graph_builder".to_string(),
            Self::DoeDesirability => "leap_doe_desirability".to_string(),
            Self::QualitySpc => "leap_quality_spc".to_string(),
            Self::QualityCapability => "leap_quality_capability".to_string(),
            Self::QualityGageRr => "leap_quality_gage_rr".to_string(),
            Self::ReliabilityKm => "leap_reliability_km".to_string(),
            Self::ReliabilityLifeTest => "leap_reliability_lifetest".to_string(),
            Self::ReliabilityCoxAlt => "leap_reliability_alt".to_string(),
            Self::TsForecast => "leap_ts_forecast".to_string(),
            Self::TsAcf => "leap_ts_acf".to_string(),
            Self::TsPacf => "leap_ts_pacf".to_string(),
            Self::TsPsd => "leap_dsp_psd".to_string(),
            Self::TsFilter => "leap_dsp_filter".to_string(),
            Self::BayesConjugate => "leap_bayes_conjugate".to_string(),
            Self::BayesMcmc => "leap_bayes_mcmc".to_string(),
            Self::BayesLmm => "leap_bayes_lmm".to_string(),
            Self::LinkedScatter => "leap_linked_scatter".to_string(),
            Self::LinkedHistogram => "leap_linked_histogram".to_string(),
            Self::AnalysisProfiler => "leap_ols_profiler".to_string(),
        }
    }

    /// Parse a flat target string used by CLI/MCP conveniences (e.g., `"graph_builder"`,
    /// `"quality_spc"`, `"report:1"`, `"report:1:residual_fitted"`).
    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("report:") {
            let mut parts = rest.splitn(2, ':');
            let id = parts.next()?.parse::<u64>().ok()?;
            let chart = parts.next().filter(|s| !s.is_empty()).map(ToOwned::to_owned);
            return Some(Self::Report {
                window_id: id,
                chart,
            });
        }
        match lower.as_str() {
            "graph_builder" | "graph" | "gb" => Some(Self::GraphBuilder),
            "doe" | "doe_desirability" => Some(Self::DoeDesirability),
            "quality_spc" | "spc" => Some(Self::QualitySpc),
            "quality_capability" | "capability" => Some(Self::QualityCapability),
            "quality_gage_rr" | "gage_rr" | "gage" => Some(Self::QualityGageRr),
            "reliability_km" | "km" => Some(Self::ReliabilityKm),
            "reliability_lifetest" | "lifetest" => Some(Self::ReliabilityLifeTest),
            "reliability_cox_alt" | "cox_alt" | "alt" => Some(Self::ReliabilityCoxAlt),
            "ts_forecast" | "forecast" => Some(Self::TsForecast),
            "ts_acf" | "acf" => Some(Self::TsAcf),
            "ts_pacf" | "pacf" => Some(Self::TsPacf),
            "ts_psd" | "psd" => Some(Self::TsPsd),
            "ts_filter" | "filter" => Some(Self::TsFilter),
            "bayes_conjugate" | "conjugate" => Some(Self::BayesConjugate),
            "bayes_mcmc" | "mcmc" => Some(Self::BayesMcmc),
            "bayes_lmm" | "lmm" => Some(Self::BayesLmm),
            "linked_scatter" | "scatter" => Some(Self::LinkedScatter),
            "linked_histogram" | "histogram" => Some(Self::LinkedHistogram),
            "profiler" | "analysis_profiler" => Some(Self::AnalysisProfiler),
            _ => None,
        }
    }
}

/// Theme preference inside the Export Plot modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportThemeChoice {
    #[default]
    Light,
    Dark,
    FollowUi,
}

/// Interactive state for the Unified Export Plot modal dialog.
#[derive(Debug, Clone)]
pub struct ExportPlotDialogState {
    pub open: bool,
    pub target: PlotExportTarget,
    pub format: ExportFormat,
    pub path_input: String,
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub theme: ExportThemeChoice,
    pub error: Option<String>,
}

impl Default for ExportPlotDialogState {
    fn default() -> Self {
        Self {
            open: false,
            target: PlotExportTarget::GraphBuilder,
            format: ExportFormat::Svg,
            path_input: String::new(),
            width: 900,
            height: 560,
            scale: 2,
            theme: ExportThemeChoice::Light,
            error: None,
        }
    }
}

impl ExportPlotDialogState {
    /// Open the dialog pre-populated for `target` and `format` under `base_dir`.
    pub fn open_for(&mut self, target: PlotExportTarget, format: ExportFormat, base_dir: &Path) {
        let filename = format!("{}.{}", target.filename_stem(), format.extension());
        self.target = target;
        self.format = format;
        self.path_input = base_dir.join(filename).display().to_string();
        self.error = None;
        self.open = true;
    }

    /// Keep the filename extension synced when the user flips SVG <-> PNG.
    pub fn sync_extension(&mut self) {
        let trimmed = self.path_input.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut p = PathBuf::from(trimmed);
        p.set_extension(self.format.extension());
        self.path_input = p.display().to_string();
    }

    #[must_use]
    pub fn resolve_options(&self, ui_dark: bool) -> ExportOptions {
        let theme = match self.theme {
            ExportThemeChoice::Light => PlotTheme::Light,
            ExportThemeChoice::Dark => PlotTheme::Dark,
            ExportThemeChoice::FollowUi => {
                if ui_dark {
                    PlotTheme::Dark
                } else {
                    PlotTheme::Light
                }
            }
        };
        ExportOptions {
            width: self.width.clamp(320, 3840),
            height: self.height.clamp(240, 2160),
            scale: self.scale.clamp(1, 4),
            theme,
        }
    }
}

fn sanitize_stem(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        "chart".to_string()
    } else {
        trimmed.to_string()
    }
}

fn axis_with_units(app: &LeapApp, col: &str) -> String {
    if let Some(meta) = app.columns().iter().find(|c| c.name == col) {
        if let Some(u) = meta.units.as_deref().filter(|u| !u.is_empty()) {
            return format!("{col} [{u}]");
        }
    }
    col.to_string()
}

fn hidden_row_ids(app: &LeapApp) -> HashSet<RowId> {
    let mut hidden = HashSet::new();
    let row_states = app.compact_row_states();
    if row_states.hidden_count() == 0 {
        return hidden;
    }
    let ids = app.ids();
    let n = ids.len().min(row_states.len());
    for (w_idx, &word) in row_states.hidden_words().iter().enumerate() {
        let mut w = word;
        let base = w_idx << 6;
        if base >= n {
            break;
        }
        while w != 0 {
            let tz = w.trailing_zeros() as usize;
            let idx = base + tz;
            if idx < n {
                hidden.insert(RowId(ids[idx]));
            }
            w &= w - 1;
        }
    }
    hidden
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
    }
}

/// Build a [`PlotScene`] for any [`PlotExportTarget`] in `app`.
///
/// # Errors
/// Returns [`LeapError::InvalidInput`] or [`LeapError::InsufficientData`] if the
/// target window does not exist or has no finite data to plot.
pub fn build_plot_scene(
    app: &mut LeapApp,
    target: &PlotExportTarget,
    options: ExportOptions,
) -> Result<PlotScene, LeapError> {
    match target {
        PlotExportTarget::Report { window_id, chart } => {
            let win = app
                .report_windows()
                .iter()
                .find(|w| w.id == *window_id)
                .cloned()
                .ok_or_else(|| LeapError::InvalidInput(format!("report window {window_id} not found")))?;
            build_report_scene(app, &win, chart.as_deref(), options)
        }
        PlotExportTarget::GraphBuilder => build_graph_builder_scene(app, options),
        PlotExportTarget::DoeDesirability => build_doe_scene(app, options),
        PlotExportTarget::QualitySpc => build_quality_spc_scene(app, options),
        PlotExportTarget::QualityCapability => build_quality_capability_scene(app, options),
        PlotExportTarget::QualityGageRr => build_quality_gage_scene(app, options),
        PlotExportTarget::ReliabilityKm => build_reliability_km_scene(app, options),
        PlotExportTarget::ReliabilityLifeTest => build_reliability_lifetest_scene(app, options),
        PlotExportTarget::ReliabilityCoxAlt => build_reliability_alt_scene(app, options),
        PlotExportTarget::TsForecast => build_ts_forecast_scene(app, options),
        PlotExportTarget::TsAcf => build_ts_acf_pacf_scene(app, false, options),
        PlotExportTarget::TsPacf => build_ts_acf_pacf_scene(app, true, options),
        PlotExportTarget::TsPsd => build_ts_psd_scene(app, options),
        PlotExportTarget::TsFilter => build_ts_filter_scene(app, options),
        PlotExportTarget::BayesConjugate => build_bayes_conjugate_scene(app, options),
        PlotExportTarget::BayesMcmc => build_bayes_mcmc_scene(app, options),
        PlotExportTarget::BayesLmm => build_bayes_lmm_scene(app, options),
        PlotExportTarget::LinkedScatter => build_linked_scatter_scene(app, options),
        PlotExportTarget::LinkedHistogram => build_linked_histogram_scene(app, options),
        PlotExportTarget::AnalysisProfiler => build_profiler_scene(app, options),
    }
}

/// Render and write any LEAP plot to disk as SVG or PNG.
///
/// # Errors
/// Returns [`LeapError`] on missing data, invalid target, or I/O failure.
pub fn export_plot_to_file(
    app: &mut LeapApp,
    target: &PlotExportTarget,
    path: &Path,
    format: ExportFormat,
    options: ExportOptions,
) -> Result<ExportOutcome, LeapError> {
    let scene = build_plot_scene(app, target, options)?;
    write_scene_file(path, &scene, format, options.scale)
        .map_err(|e| LeapError::Storage(format!("export {}: {e}", path.display())))
}

/// List available chart keys inside a [`ReportWindow`] (for UI menus & MCP).
#[must_use]
pub fn report_chart_keys(window: &ReportWindow) -> Vec<(&'static str, &'static str)> {
    match &window.visual {
        ReportVisual::Distribution { .. } => vec![("histogram", "Histogram & Box")],
        ReportVisual::FitYByX { .. } => vec![("scatter_fit", "Scatter / OLS Fit")],
        ReportVisual::FitModel { .. } => vec![
            ("actual_predicted", "Actual vs Predicted"),
            ("residual_fitted", "Residual vs Fitted"),
        ],
        ReportVisual::Multivariate { .. } => {
            vec![("scree", "Scree Plot"), ("scores", "PC1 vs PC2 Scores")]
        }
        ReportVisual::Contingency { .. } => vec![("contingency", "Proportion Chart")],
        ReportVisual::TextOnly { .. } => Vec::new(),
    }
}

// ── Core Statistical Report Scenes ──────────────────────────────────────────

fn build_report_scene(
    app: &LeapApp,
    window: &ReportWindow,
    chart: Option<&str>,
    options: ExportOptions,
) -> Result<PlotScene, LeapError> {
    let hidden = hidden_row_ids(app);
    let selection = app.selection();
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let w = f64::from(options.width);
    let h = f64::from(options.height);

    match &window.visual {
        ReportVisual::Distribution { col, values, .. } => {
            let visible: Vec<(RowId, f64)> = values
                .iter()
                .copied()
                .filter(|(id, v)| !hidden.contains(id) && v.is_finite())
                .collect();
            if visible.is_empty() {
                return Err(LeapError::InsufficientData("no visible values in Distribution".into()));
            }
            let pts: Vec<ScatterPoint> = visible
                .iter()
                .map(|&(id, v)| ScatterPoint::new(id, v, v))
                .collect();
            let bins = histogram_bins(&pts, &selection, 12.min(visible.len().max(1)));
            let x_lo = bins.first().map(|b| b.x_start).unwrap_or(0.0);
            let x_hi = bins.last().map(|b| b.x_end).unwrap_or(1.0);
            let max_count = bins.iter().map(|b| b.total).max().unwrap_or(1).max(1) as f64;
            let hist_h = h * 0.78;

            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h: hist_h,
                    title: window.title.clone(),
                    x_label: axis_with_units(app, col),
                    y_label: "Count".to_string(),
                    x_range: (x_lo, x_hi),
                    y_range: (0.0, max_count * 1.12),
                    x_categories: None,
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);
            for b in &bins {
                if b.total == 0 {
                    continue;
                }
                let gap = (b.x_end - b.x_start) * 0.06;
                frame.draw_bar(
                    &mut scene,
                    b.x_start + gap,
                    b.x_end - gap,
                    0.0,
                    b.total as f64,
                    pal.primary,
                    Some((pal.bg, 0.8)),
                );
                if b.selected > 0 {
                    frame.draw_bar(
                        &mut scene,
                        b.x_start + gap,
                        b.x_end - gap,
                        0.0,
                        b.selected as f64,
                        pal.accent,
                        None,
                    );
                }
            }
            frame.pop_clip(&mut scene);
            let mut legend = vec![LegendItem {
                label: "All rows".into(),
                color: pal.primary,
                kind: LegendKind::Box,
            }];
            if bins.iter().any(|b| b.selected > 0) {
                legend.push(LegendItem {
                    label: "Selected".into(),
                    color: pal.accent,
                    kind: LegendKind::Box,
                });
            }
            frame.draw_legend(&mut scene, &legend);

            // Horizontal box-and-whisker summary strip below the histogram.
            let mut sorted: Vec<f64> = visible.iter().map(|&(_, v)| v).collect();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let min_v = sorted[0];
            let q1 = percentile_sorted(&sorted, 0.25);
            let med = percentile_sorted(&sorted, 0.50);
            let q3 = percentile_sorted(&sorted, 0.75);
            let max_v = *sorted.last().unwrap_or(&min_v);
            let strip_y = hist_h + (h - hist_h) * 0.48;
            let box_half = ((h - hist_h) * 0.22).clamp(6.0, 16.0);
            let pmin = frame.map_x(min_v);
            let pq1 = frame.map_x(q1);
            let pmed = frame.map_x(med);
            let pq3 = frame.map_x(q3);
            let pmax = frame.map_x(max_v);
            scene.push_line(pmin, strip_y, pq1, strip_y, pal.axis, 1.5, false);
            scene.push_line(pq3, strip_y, pmax, strip_y, pal.axis, 1.5, false);
            scene.push_line(pmin, strip_y - box_half * 0.6, pmin, strip_y + box_half * 0.6, pal.axis, 1.5, false);
            scene.push_line(pmax, strip_y - box_half * 0.6, pmax, strip_y + box_half * 0.6, pal.axis, 1.5, false);
            scene.push_rect(
                pq1,
                strip_y - box_half,
                (pq3 - pq1).max(2.0),
                box_half * 2.0,
                Some(pal.primary.with_alpha(90)),
                Some((pal.primary, 1.5)),
            );
            scene.push_line(pmed, strip_y - box_half, pmed, strip_y + box_half, pal.accent, 2.2, false);
            scene.push_text(
                frame.plot_x - 8.0,
                strip_y,
                "Box",
                10.5,
                pal.muted,
                TextAnchor::End,
                false,
                false,
            );
            Ok(scene)
        }
        ReportVisual::FitYByX {
            x_col,
            y_col,
            points,
            intercept,
            slope,
            x_mean,
            x_sxx,
            residual_sd,
            n_used,
            ..
        } => {
            let visible: Vec<(RowId, f64, f64)> = points
                .iter()
                .copied()
                .filter(|(id, x, y)| !hidden.contains(id) && x.is_finite() && y.is_finite())
                .collect();
            if visible.is_empty() {
                return Err(LeapError::InsufficientData("no visible points in Fit Y by X".into()));
            }
            let x_range = padded_bounds(visible.iter().map(|p| p.1), 0.06);
            let mut y_vals: Vec<f64> = visible.iter().map(|p| p.2).collect();
            let (x_lo_data, x_hi_data) = visible
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.1), b.max(p.1)));
            y_vals.push(intercept + slope * x_lo_data);
            y_vals.push(intercept + slope * x_hi_data);

            let t_crit = 2.0;
            let denom = if *x_sxx > 0.0 { *x_sxx } else { 1.0 };
            let n_f = (*n_used).max(1) as f64;
            let mut ci_lo = Vec::new();
            let mut ci_hi = Vec::new();
            let mut pi_lo = Vec::new();
            let mut pi_hi = Vec::new();
            if window.show_ci_pi {
                let steps = 32usize;
                for i in 0..=steps {
                    let x = x_lo_data + (x_hi_data - x_lo_data) * (i as f64 / steps as f64);
                    let y_hat = intercept + slope * x;
                    let ci = t_crit * residual_sd * (1.0 / n_f + (x - x_mean).powi(2) / denom).sqrt();
                    let pi = t_crit * residual_sd * (1.0 + 1.0 / n_f + (x - x_mean).powi(2) / denom).sqrt();
                    ci_lo.push((x, y_hat - ci));
                    ci_hi.push((x, y_hat + ci));
                    pi_lo.push((x, y_hat - pi));
                    pi_hi.push((x, y_hat + pi));
                    y_vals.push(y_hat - pi);
                    y_vals.push(y_hat + pi);
                }
            }
            let y_range = padded_bounds(y_vals, 0.08);
            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                    title: window.title.clone(),
                    x_label: axis_with_units(app, x_col),
                    y_label: axis_with_units(app, y_col),
                    x_range,
                    y_range,
                    x_categories: None,
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);
            if window.show_ci_pi {
                frame.draw_band(&mut scene, &pi_lo, &pi_hi, pal.violet.with_alpha(38));
                frame.draw_band(&mut scene, &ci_lo, &ci_hi, pal.green.with_alpha(58));
                frame.draw_polyline(&mut scene, &pi_hi, pal.violet.with_alpha(170), 1.1, true);
                frame.draw_polyline(&mut scene, &pi_lo, pal.violet.with_alpha(170), 1.1, true);
                frame.draw_polyline(&mut scene, &ci_hi, pal.green, 1.3, false);
                frame.draw_polyline(&mut scene, &ci_lo, pal.green, 1.3, false);
            }
            frame.draw_polyline(
                &mut scene,
                &[(x_lo_data, intercept + slope * x_lo_data), (x_hi_data, intercept + slope * x_hi_data)],
                pal.accent,
                2.2,
                false,
            );
            let unsel: Vec<(f64, f64)> = visible
                .iter()
                .filter(|(id, _, _)| !selection.contains(*id))
                .map(|&(_, x, y)| (x, y))
                .collect();
            let sel: Vec<(f64, f64)> = visible
                .iter()
                .filter(|(id, _, _)| selection.contains(*id))
                .map(|&(_, x, y)| (x, y))
                .collect();
            frame.draw_points(&mut scene, &unsel, 3.0, pal.primary, None);
            frame.draw_points(&mut scene, &sel, 4.5, pal.accent, Some((pal.bg, 1.0)));
            frame.pop_clip(&mut scene);

            let mut legend = vec![
                LegendItem { label: "Data".into(), color: pal.primary, kind: LegendKind::Dot },
                LegendItem { label: "OLS Fit".into(), color: pal.accent, kind: LegendKind::Line },
            ];
            if window.show_ci_pi {
                legend.push(LegendItem { label: "95% CI".into(), color: pal.green, kind: LegendKind::Line });
                legend.push(LegendItem { label: "95% PI".into(), color: pal.violet, kind: LegendKind::Line });
            }
            if !sel.is_empty() {
                legend.push(LegendItem { label: "Selected".into(), color: pal.accent, kind: LegendKind::Dot });
            }
            frame.draw_legend(&mut scene, &legend);
            Ok(scene)
        }
        ReportVisual::FitModel {
            y_col,
            fitted,
            actual,
            residuals,
            ..
        } => {
            let is_resid = matches!(chart, Some("residual_fitted" | "residuals"));
            let mut pts: Vec<(RowId, f64, f64)> = Vec::new();
            for (i, &(id, fx)) in fitted.iter().enumerate() {
                if hidden.contains(&id) || !fx.is_finite() {
                    continue;
                }
                let yv = if is_resid {
                    residuals.get(i).copied().unwrap_or(f64::NAN)
                } else {
                    actual.get(i).copied().unwrap_or(f64::NAN)
                };
                if yv.is_finite() {
                    pts.push((id, fx, yv));
                }
            }
            if pts.is_empty() {
                return Err(LeapError::InsufficientData("no visible points in Fit Model".into()));
            }
            let x_range = padded_bounds(pts.iter().map(|p| p.1), 0.06);
            let mut y_vals: Vec<f64> = pts.iter().map(|p| p.2).collect();
            if is_resid {
                y_vals.push(0.0);
            }
            let y_range = padded_bounds(y_vals, 0.08);
            let sub = if is_resid { "Residual vs Fitted" } else { "Actual vs Predicted" };
            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                    title: format!("{} — {sub}", window.title),
                    x_label: format!("Predicted ({y_col})"),
                    y_label: if is_resid {
                        "Residual".to_string()
                    } else {
                        format!("Actual ({y_col})")
                    },
                    x_range,
                    y_range,
                    x_categories: None,
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);
            if is_resid {
                frame.draw_hline(&mut scene, 0.0, pal.muted, 1.5, true);
            } else {
                let lo = x_range.0.max(y_range.0);
                let hi = x_range.1.min(y_range.1);
                frame.draw_polyline(&mut scene, &[(lo, lo), (hi, hi)], pal.muted, 1.5, true);
            }
            let unsel: Vec<(f64, f64)> = pts
                .iter()
                .filter(|(id, _, _)| !selection.contains(*id))
                .map(|&(_, x, y)| (x, y))
                .collect();
            let sel: Vec<(f64, f64)> = pts
                .iter()
                .filter(|(id, _, _)| selection.contains(*id))
                .map(|&(_, x, y)| (x, y))
                .collect();
            frame.draw_points(&mut scene, &unsel, 3.2, pal.primary, None);
            frame.draw_points(&mut scene, &sel, 4.5, pal.accent, Some((pal.bg, 1.0)));
            frame.pop_clip(&mut scene);
            Ok(scene)
        }
        ReportVisual::Multivariate {
            eigenvalues,
            scores,
            ..
        } => {
            let show_scores = matches!(chart, Some("scores" | "pc1_pc2"));
            if !show_scores {
                if eigenvalues.is_empty() {
                    return Err(LeapError::InsufficientData("no eigenvalues in Multivariate".into()));
                }
                let cats: Vec<String> = (1..=eigenvalues.len()).map(|i| format!("PC{i}")).collect();
                let max_ev = eigenvalues.iter().copied().fold(0.0_f64, f64::max).max(1e-6);
                let frame = ChartFrame::begin(
                    &mut scene,
                    &FrameConfig {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                        title: format!("{} — Scree Plot", window.title),
                        x_label: "Principal Component".to_string(),
                        y_label: "Eigenvalue".to_string(),
                        x_range: (-0.6, (eigenvalues.len() as f64) - 0.4),
                        y_range: (0.0, max_ev * 1.15),
                        x_categories: Some(cats),
                        y_categories: None,
                        compact: false,
                    },
                );
                frame.push_clip(&mut scene);
                for (i, &ev) in eigenvalues.iter().enumerate() {
                    frame.draw_bar(&mut scene, i as f64 - 0.3, i as f64 + 0.3, 0.0, ev, pal.accent, None);
                }
                let line: Vec<(f64, f64)> = eigenvalues.iter().enumerate().map(|(i, &v)| (i as f64, v)).collect();
                frame.draw_polyline(&mut scene, &line, pal.primary, 2.0, false);
                frame.draw_points(&mut scene, &line, 3.5, pal.primary, None);
                frame.pop_clip(&mut scene);
                Ok(scene)
            } else {
                let visible: Vec<(RowId, f64, f64)> = scores
                    .iter()
                    .copied()
                    .filter(|(id, x, y)| !hidden.contains(id) && x.is_finite() && y.is_finite())
                    .collect();
                if visible.is_empty() {
                    return Err(LeapError::InsufficientData("no PCA score points".into()));
                }
                let x_range = padded_bounds(visible.iter().map(|p| p.1), 0.08);
                let y_range = padded_bounds(visible.iter().map(|p| p.2), 0.08);
                let frame = ChartFrame::begin(
                    &mut scene,
                    &FrameConfig {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                        title: format!("{} — PC1 vs PC2", window.title),
                        x_label: "PC1".to_string(),
                        y_label: "PC2".to_string(),
                        x_range,
                        y_range,
                        x_categories: None,
                        y_categories: None,
                        compact: false,
                    },
                );
                frame.push_clip(&mut scene);
                frame.draw_hline(&mut scene, 0.0, pal.muted, 1.0, true);
                frame.draw_vline(&mut scene, 0.0, pal.muted, 1.0, true);
                let unsel: Vec<(f64, f64)> = visible
                    .iter()
                    .filter(|(id, _, _)| !selection.contains(*id))
                    .map(|&(_, x, y)| (x, y))
                    .collect();
                let sel: Vec<(f64, f64)> = visible
                    .iter()
                    .filter(|(id, _, _)| selection.contains(*id))
                    .map(|&(_, x, y)| (x, y))
                    .collect();
                frame.draw_points(&mut scene, &unsel, 3.2, pal.primary, None);
                frame.draw_points(&mut scene, &sel, 4.5, pal.accent, Some((pal.bg, 1.0)));
                frame.pop_clip(&mut scene);
                Ok(scene)
            }
        }
        ReportVisual::Contingency {
            x_col,
            y_col,
            x_levels,
            y_levels,
            counts,
            ..
        } => {
            if x_levels.is_empty() || counts.is_empty() {
                return Err(LeapError::InsufficientData("empty contingency table".into()));
            }
            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                    title: window.title.clone(),
                    x_label: x_col.clone(),
                    y_label: format!("Proportion ({y_col})"),
                    x_range: (-0.6, (x_levels.len() as f64) - 0.4),
                    y_range: (0.0, 1.05),
                    x_categories: Some(x_levels.clone()),
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);
            for (i, row) in counts.iter().enumerate() {
                let total: usize = row.iter().sum();
                if total == 0 {
                    continue;
                }
                let mut offset = 0.0;
                for (j, &c) in row.iter().enumerate() {
                    let frac = c as f64 / total as f64;
                    if frac > 0.0 {
                        let color = pal.series[j % pal.series.len()];
                        frame.draw_bar(
                            &mut scene,
                            i as f64 - 0.3,
                            i as f64 + 0.3,
                            offset,
                            offset + frac,
                            color,
                            Some((pal.bg, 1.0)),
                        );
                    }
                    offset += frac;
                }
            }
            frame.pop_clip(&mut scene);
            let legend: Vec<LegendItem> = y_levels
                .iter()
                .enumerate()
                .map(|(j, lbl)| LegendItem {
                    label: lbl.clone(),
                    color: pal.series[j % pal.series.len()],
                    kind: LegendKind::Box,
                })
                .collect();
            frame.draw_legend(&mut scene, &legend);
            Ok(scene)
        }
        ReportVisual::TextOnly { lines } => {
            scene.push_text(24.0, 28.0, &window.title, 16.0, pal.text, TextAnchor::Start, true, false);
            for (i, line) in lines.iter().take(24).enumerate() {
                scene.push_text(
                    24.0,
                    58.0 + i as f64 * 20.0,
                    line,
                    11.5,
                    pal.muted,
                    TextAnchor::Start,
                    false,
                    false,
                );
            }
            Ok(scene)
        }
    }
}

// ── Interactive Graph Builder Scene (all 6 layers + Wrap + Color + Labels) ─

fn build_graph_builder_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let panel = app.graph_builder();
    let spec = panel.build_spec();
    if !spec.is_valid() {
        return Err(LeapError::InvalidInput(
            "Graph Builder requires both X and Y columns assigned".into(),
        ));
    }
    let table = app.table();
    let row_states = app.compact_row_states();
    let x_name = spec.x_col.as_deref().unwrap_or("x");
    let y_name = spec.y_col.as_deref().unwrap_or("y");

    // Fast columnar streaming path for large datasets (> DENSE_SCATTER_THRESHOLD)
    // avoiding materializing millions of `BuilderPoint` structs.
    if table.row_count() > leap_plot::lod::DENSE_SCATTER_THRESHOLD
        && spec.wrap_col.is_none()
        && matches!(
            spec.layer,
            GraphLayer::Scatter | GraphLayer::Smooth | GraphLayer::Line | GraphLayer::Histogram
        )
    {
        return build_graph_builder_scene_dense(app, &spec, options);
    }

    let points = builder_prep_columnar(panel, table, row_states);
    if points.is_empty() {
        return Err(LeapError::InsufficientData(
            "no visible finite points for Graph Builder".into(),
        ));
    }
    let wrap_levels = builder_distinct_wrap_levels(&points);
    let mut color_keys: Vec<String> = Vec::new();
    for p in &points {
        if let Some(ref k) = p.color_key {
            if !color_keys.contains(k) {
                color_keys.push(k.clone());
            }
        }
    }

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let w = f64::from(options.width);
    let h = f64::from(options.height);
    let x_label = axis_with_units(app, x_name);
    let y_label = axis_with_units(app, y_name);
    let selection = app.selection();
    let show_smoother = app.interactive_graph_builder().show_smoother;

    let n_facets = wrap_levels.len().max(1);
    let cols = if n_facets > 1 { 2usize } else { 1usize };
    let rows = n_facets.div_ceil(cols);
    let top_header = if n_facets > 1 { 28.0 } else { 0.0 };
    if n_facets > 1 {
        scene.push_text(
            w * 0.5,
            16.0,
            format!(
                "Graph Builder ({}) — {} vs {}",
                spec.layer.label(),
                y_name,
                x_name
            ),
            14.5,
            pal.text,
            TextAnchor::Middle,
            true,
            false,
        );
    }
    let cell_w = w / cols as f64;
    let cell_h = (h - top_header) / rows as f64;

    for (idx, level) in wrap_levels.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let fx = c as f64 * cell_w;
        let fy = top_header + r as f64 * cell_h;
        let facet: Vec<&BuilderPoint> = match level {
            Some(lvl) => points
                .iter()
                .filter(|p| p.wrap_key.as_deref() == Some(lvl.as_str()))
                .collect(),
            None => points.iter().collect(),
        };
        if facet.is_empty() {
            continue;
        }
        let title = match level {
            Some(lvl) => format!("Wrap: {lvl}"),
            None => format!("{} — {} vs {}", spec.layer.label(), y_name, x_name),
        };
        render_gb_facet(
            &mut scene,
            fx,
            fy,
            cell_w,
            cell_h,
            &title,
            &x_label,
            &y_label,
            &facet,
            spec.layer,
            &color_keys,
            show_smoother,
            &selection,
            n_facets > 1,
        );
    }

    Ok(scene)
}

/// Columnar zero-copy export path for Graph Builder scenes with `N > DENSE_SCATTER_THRESHOLD`.
fn build_graph_builder_scene_dense(
    app: &LeapApp,
    spec: &crate::report::GraphSpec,
    options: ExportOptions,
) -> Result<PlotScene, LeapError> {
    let table = app.table();
    let row_states = app.compact_row_states();
    let x_name = spec.x_col.as_deref().unwrap_or("x");
    let y_name = spec.y_col.as_deref().unwrap_or("y");
    let x_idx = table
        .column_index(x_name)
        .ok_or_else(|| LeapError::InvalidInput(format!("unknown X column {x_name:?}")))?;
    let y_idx = table
        .column_index(y_name)
        .ok_or_else(|| LeapError::InvalidInput(format!("unknown Y column {y_name:?}")))?;
    let hidden_opt = if row_states.hidden_count() > 0 {
        Some(row_states.hidden_words())
    } else {
        None
    };

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let w = f64::from(options.width);
    let h = f64::from(options.height);
    let x_label = axis_with_units(app, x_name);
    let y_label = axis_with_units(app, y_name);
    let title = format!("{} — {} vs {}", spec.layer.label(), y_name, x_name);

    if spec.layer == GraphLayer::Histogram {
        let bins = histogram_bins_columnar(table, y_idx, row_states, 12, true);
        if bins.is_empty() {
            return Err(LeapError::InsufficientData("no visible finite values for histogram".into()));
        }
        let x_lo = bins.first().map(|b| b.x_start).unwrap_or(0.0);
        let x_hi = bins.last().map(|b| b.x_end).unwrap_or(1.0);
        let max_c = bins.iter().map(|b| b.total).max().unwrap_or(1).max(1) as f64;
        let frame = ChartFrame::begin(
            &mut scene,
            &FrameConfig {
                x: 0.0,
                y: 0.0,
                w,
                h,
                title,
                x_label: y_label,
                y_label: "Count".to_string(),
                x_range: (x_lo, x_hi),
                y_range: (0.0, max_c * 1.12),
                x_categories: None,
                y_categories: None,
                compact: false,
            },
        );
        frame.push_clip(&mut scene);
        for b in &bins {
            if b.total == 0 {
                continue;
            }
            let gap = (b.x_end - b.x_start) * 0.06;
            frame.draw_bar(&mut scene, b.x_start + gap, b.x_end - gap, 0.0, b.total as f64, pal.primary, Some((pal.bg, 0.6)));
            if b.selected > 0 {
                frame.draw_bar(&mut scene, b.x_start + gap, b.x_end - gap, 0.0, b.selected as f64, pal.accent, None);
            }
        }
        frame.pop_clip(&mut scene);
        return Ok(scene);
    }

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut count = 0usize;
    table.for_each_finite_xy(x_idx, y_idx, hidden_opt, |_, x, y| {
        if x < x_min { x_min = x; }
        if x > x_max { x_max = x; }
        if y < y_min { y_min = y; }
        if y > y_max { y_max = y; }
        count += 1;
    });
    if count == 0 || !x_min.is_finite() || !y_min.is_finite() {
        return Err(LeapError::InsufficientData("no visible finite points for Graph Builder".into()));
    }
    let x_range = padded_bounds([x_min, x_max], 0.06);
    let y_range = padded_bounds([y_min, y_max], 0.08);
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w,
            h,
            title,
            x_label,
            y_label,
            x_range,
            y_range,
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);

    if spec.layer == GraphLayer::Line {
        let px_w = (options.width as usize).clamp(128, 3840);
        let decimated = if row_states.hidden_count() == 0
            && let (Some(xs), Some(ys)) = (table.f64_slice_if_dense(x_idx), table.f64_slice_if_dense(y_idx))
        {
            leap_plot::lod::decimate_line_m4_slices(xs, ys, px_w)
        } else {
            let mut pts = Vec::new();
            table.for_each_finite_xy(x_idx, y_idx, hidden_opt, |_, x, y| pts.push([x, y]));
            leap_plot::lod::decimate_line_m4(&pts, px_w)
        };
        let poly: Vec<(f64, f64)> = decimated.into_iter().map(|[x, y]| (x, y)).collect();
        frame.draw_polyline(&mut scene, &poly, pal.primary, 2.0, false);
    } else {
        let base_col = if spec.layer == GraphLayer::Smooth { pal.muted } else { pal.primary };
        let img_w = (frame.plot_w.round() as usize).clamp(1, 2048);
        let img_h = (frame.plot_h.round() as usize).clamp(1, 2048);
        let x_span = (frame.x_max - frame.x_min).max(1e-12);
        let y_span = (frame.y_max - frame.y_min).max(1e-12);
        let x_scale = img_w as f64 / x_span;
        let y_scale = img_h as f64 / y_span;
        let mut counts = vec![0u32; img_w * img_h];
        let mut sel_counts = vec![0u32; img_w * img_h];
        let mut max_count = 0u32;
        let mut total_pts = 0u64;
        let mut sel_pts = 0u64;
        let has_sel = row_states.selected_count() > 0;
        table.for_each_finite_xy(x_idx, y_idx, hidden_opt, |row_i, x, y| {
            if x < frame.x_min || x > frame.x_max || y < frame.y_min || y > frame.y_max {
                return;
            }
            let c = (((x - frame.x_min) * x_scale).floor().max(0.0) as usize).min(img_w - 1);
            let r = (((frame.y_max - y) * y_scale).floor().max(0.0) as usize).min(img_h - 1);
            let idx = r * img_w + c;
            let next = counts[idx].saturating_add(1);
            counts[idx] = next;
            if next > max_count { max_count = next; }
            total_pts += 1;
            if has_sel && row_states.is_selected(row_i) {
                sel_counts[idx] = sel_counts[idx].saturating_add(1);
                sel_pts += 1;
            }
        });
        if max_count > 0 {
            let grid = leap_plot::lod::DensityGrid2D {
                width: img_w,
                height: img_h,
                x_min: frame.x_min,
                x_max: frame.x_max,
                y_min: frame.y_min,
                y_max: frame.y_max,
                counts,
                selected_counts: sel_counts,
                max_count,
                total_points: total_pts,
                selected_points: sel_pts,
            };
            let rgba = leap_plot::lod::render_density_rgba(
                &grid,
                options.theme == PlotTheme::Dark,
                [base_col.r, base_col.g, base_col.b],
                [pal.accent.r, pal.accent.g, pal.accent.b],
            );
            scene.push_raster_image(
                frame.plot_x,
                frame.plot_y,
                frame.plot_w,
                frame.plot_h,
                img_w as u32,
                img_h as u32,
                rgba,
            );
        }
        if spec.layer == GraphLayer::Smooth || app.interactive_graph_builder().show_smoother {
            let bin_count = 20usize;
            if x_max > x_min {
                let bw = (x_max - x_min) / bin_count as f64;
                let inv_bw = 1.0 / bw;
                let has_ex = row_states.excluded_count() > 0;
                let mut sums = vec![(0.0_f64, 0usize); bin_count];
                table.for_each_finite_xy(x_idx, y_idx, hidden_opt, |row_i, x, y| {
                    if has_ex && row_states.is_excluded(row_i) {
                        return;
                    }
                    let idx = (((x - x_min) * inv_bw) as usize).min(bin_count - 1);
                    sums[idx].0 += y;
                    sums[idx].1 += 1;
                });
                let sm: Vec<(f64, f64)> = sums
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, n))| *n > 0)
                    .map(|(i, (s, n))| (x_min + (i as f64 + 0.5) * bw, s / *n as f64))
                    .collect();
                frame.draw_polyline(&mut scene, &sm, pal.accent, 2.4, false);
            }
        }
    }

    frame.pop_clip(&mut scene);
    Ok(scene)
}

#[allow(clippy::too_many_arguments)]
fn render_gb_facet(
    scene: &mut PlotScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    title: &str,
    x_label: &str,
    y_label: &str,
    facet: &[&BuilderPoint],
    layer: GraphLayer,
    color_keys: &[String],
    show_smoother: bool,
    selection: &leap_core::SelectionSet,
    compact: bool,
) {
    let pal = scene.palette;
    let has_color = !color_keys.is_empty();

    match layer {
        GraphLayer::Histogram => {
            let pts: Vec<ScatterPoint> = facet
                .iter()
                .filter(|p| !p.excluded)
                .map(|p| ScatterPoint::new(p.row_id, p.x, p.y))
                .collect();
            let bins = histogram_bins(&pts, selection, 12.min(pts.len().max(1)));
            let x_lo = bins.first().map(|b| b.x_start).unwrap_or(0.0);
            let x_hi = bins.last().map(|b| b.x_end).unwrap_or(1.0);
            let max_c = bins.iter().map(|b| b.total).max().unwrap_or(1).max(1) as f64;
            let frame = ChartFrame::begin(
                scene,
                &FrameConfig {
                    x,
                    y,
                    w,
                    h,
                    title: title.to_string(),
                    x_label: y_label.to_string(),
                    y_label: "Count".to_string(),
                    x_range: (x_lo, x_hi),
                    y_range: (0.0, max_c * 1.12),
                    x_categories: None,
                    y_categories: None,
                    compact,
                },
            );
            frame.push_clip(scene);
            for b in &bins {
                if b.total == 0 {
                    continue;
                }
                let gap = (b.x_end - b.x_start) * 0.06;
                frame.draw_bar(scene, b.x_start + gap, b.x_end - gap, 0.0, b.total as f64, pal.primary, Some((pal.bg, 0.6)));
                if b.selected > 0 {
                    frame.draw_bar(scene, b.x_start + gap, b.x_end - gap, 0.0, b.selected as f64, pal.accent, None);
                }
            }
            frame.pop_clip(scene);
        }
        GraphLayer::Box => {
            let mut cats: Vec<f64> = facet.iter().map(|p| p.x).collect();
            cats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            cats.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            let min_gap = cats
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(f64::INFINITY, f64::min);
            let half_w = if min_gap.is_finite() { min_gap * 0.32 } else { 0.3 };
            let x_range = padded_bounds(cats.iter().copied().flat_map(|c| [c - half_w, c + half_w]), 0.08);
            let y_range = padded_bounds(facet.iter().map(|p| p.y), 0.08);
            let frame = ChartFrame::begin(
                scene,
                &FrameConfig {
                    x,
                    y,
                    w,
                    h,
                    title: title.to_string(),
                    x_label: x_label.to_string(),
                    y_label: y_label.to_string(),
                    x_range,
                    y_range,
                    x_categories: None,
                    y_categories: None,
                    compact,
                },
            );
            frame.push_clip(scene);
            for &cat in &cats {
                let mut ys: Vec<f64> = facet
                    .iter()
                    .filter(|p| !p.excluded && (p.x - cat).abs() < 1e-9)
                    .map(|p| p.y)
                    .collect();
                if ys.is_empty() {
                    continue;
                }
                ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let q1 = percentile_sorted(&ys, 0.25);
                let med = percentile_sorted(&ys, 0.50);
                let q3 = percentile_sorted(&ys, 0.75);
                frame.draw_box_whisker(
                    scene,
                    cat,
                    half_w,
                    ys[0],
                    q1,
                    med,
                    q3,
                    *ys.last().unwrap_or(&ys[0]),
                    pal.violet.with_alpha(90),
                    pal.violet,
                );
            }
            frame.pop_clip(scene);
        }
        GraphLayer::Bar => {
            let mut cats: Vec<f64> = facet.iter().map(|p| p.x).collect();
            cats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            cats.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            let mut bars = Vec::new();
            for &cat in &cats {
                let ys: Vec<f64> = facet
                    .iter()
                    .filter(|p| !p.excluded && (p.x - cat).abs() < 1e-9)
                    .map(|p| p.y)
                    .collect();
                if !ys.is_empty() {
                    let mean = ys.iter().sum::<f64>() / ys.len() as f64;
                    bars.push((cat, mean));
                }
            }
            let min_gap = cats.windows(2).map(|w| (w[1] - w[0]).abs()).fold(f64::INFINITY, f64::min);
            let half_w = if min_gap.is_finite() { min_gap * 0.35 } else { 0.3 };
            let x_range = padded_bounds(cats.iter().copied().flat_map(|c| [c - half_w, c + half_w]), 0.08);
            let y_range = padded_bounds(bars.iter().map(|b| b.1).chain(std::iter::once(0.0)), 0.10);
            let frame = ChartFrame::begin(
                scene,
                &FrameConfig {
                    x,
                    y,
                    w,
                    h,
                    title: title.to_string(),
                    x_label: x_label.to_string(),
                    y_label: format!("Mean {y_label}"),
                    x_range,
                    y_range,
                    x_categories: None,
                    y_categories: None,
                    compact,
                },
            );
            frame.push_clip(scene);
            for (cat, mean) in bars {
                frame.draw_bar(scene, cat - half_w, cat + half_w, 0.0, mean, pal.primary, Some((pal.bg, 0.8)));
            }
            frame.pop_clip(scene);
        }
        GraphLayer::Scatter | GraphLayer::Line | GraphLayer::Smooth => {
            let x_range = padded_bounds(facet.iter().map(|p| p.x), 0.06);
            let y_range = padded_bounds(facet.iter().map(|p| p.y), 0.08);
            let frame = ChartFrame::begin(
                scene,
                &FrameConfig {
                    x,
                    y,
                    w,
                    h,
                    title: title.to_string(),
                    x_label: x_label.to_string(),
                    y_label: y_label.to_string(),
                    x_range,
                    y_range,
                    x_categories: None,
                    y_categories: None,
                    compact,
                },
            );
            frame.push_clip(scene);

            if layer == GraphLayer::Line {
                let mut sorted: Vec<&BuilderPoint> = facet.to_vec();
                sorted.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
                let poly: Vec<(f64, f64)> = sorted.iter().map(|p| (p.x, p.y)).collect();
                let line_col = if has_color { pal.series[0] } else { pal.primary };
                frame.draw_polyline(scene, &poly, line_col, 2.0, false);
            }

            if has_color && layer == GraphLayer::Scatter {
                for (gi, key) in color_keys.iter().enumerate() {
                    let color = pal.series[gi % pal.series.len()];
                    let pts: Vec<(f64, f64)> = facet
                        .iter()
                        .filter(|p| p.color_key.as_deref() == Some(key.as_str()))
                        .map(|p| (p.x, p.y))
                        .collect();
                    frame.draw_points(scene, &pts, 3.2, color, None);
                }
            } else {
                let unsel: Vec<(f64, f64)> = facet
                    .iter()
                    .filter(|p| !selection.contains(p.row_id))
                    .map(|p| (p.x, p.y))
                    .collect();
                let sel: Vec<(f64, f64)> = facet
                    .iter()
                    .filter(|p| selection.contains(p.row_id))
                    .map(|p| (p.x, p.y))
                    .collect();
                let base_r = if layer == GraphLayer::Smooth { 2.2 } else { 3.0 };
                let base_col = if layer == GraphLayer::Smooth { pal.muted } else { pal.primary };
                frame.draw_points(scene, &unsel, base_r, base_col, None);
                frame.draw_points(scene, &sel, 4.4, pal.accent, Some((pal.bg, 1.0)));
            }

            if layer == GraphLayer::Smooth || (layer == GraphLayer::Scatter && show_smoother) {
                let bin_count = if layer == GraphLayer::Smooth { 20usize } else { 10usize };
                let (mn, mx) = facet
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)));
                if mx > mn {
                    let bw = (mx - mn) / bin_count as f64;
                    let mut sums = vec![(0.0, 0usize); bin_count];
                    for p in facet {
                        if p.excluded {
                            continue;
                        }
                        let idx = (((p.x - mn) / bw) as usize).min(bin_count - 1);
                        sums[idx].0 += p.y;
                        sums[idx].1 += 1;
                    }
                    let curve: Vec<(f64, f64)> = sums
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, n))| *n > 0)
                        .map(|(i, &(s, n))| (mn + (i as f64 + 0.5) * bw, s / n as f64))
                        .collect();
                    frame.draw_polyline(scene, &curve, pal.accent, 2.4, false);
                }
            }

            for p in facet {
                if p.labeled {
                    frame.draw_point_label(scene, p.x, p.y, &p.row_id.to_string(), pal.text);
                }
            }
            frame.pop_clip(scene);

            if has_color && layer == GraphLayer::Scatter && !compact {
                let items: Vec<LegendItem> = color_keys
                    .iter()
                    .enumerate()
                    .take(6)
                    .map(|(gi, key)| LegendItem {
                        label: key.clone(),
                        color: pal.series[gi % pal.series.len()],
                        kind: LegendKind::Dot,
                    })
                    .collect();
                frame.draw_legend(scene, &items);
            }
        }
    }
}

// ── Engineering Workbench Scenes ────────────────────────────────────────────

fn build_doe_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let doe = app.doe_panel();
    if doe.factors.is_empty() {
        return Err(LeapError::InsufficientData("DOE panel has no factors".into()));
    }
    let pf = doe.profile_factor.min(doe.factors.len() - 1);
    let f = &doe.factors[pf];
    let n_pts = 80usize;
    let mut curve = Vec::with_capacity(n_pts + 1);
    for i in 0..=n_pts {
        let x = f.low + f.range() * (i as f64 / n_pts as f64);
        let mut trial = doe.factor_values.clone();
        if pf < trial.len() {
            trial[pf] = x;
        }
        let d = doe.composite_desirability_at(&trial);
        curve.push((x, d));
    }
    let cur_x = doe.factor_values.get(pf).copied().unwrap_or(f.mid());
    let cur_d = doe.composite_desirability;

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("DOE Composite Desirability — {}", f.name),
            x_label: f.name.clone(),
            y_label: "Composite Desirability (D)".to_string(),
            x_range: (f.low, f.high),
            y_range: (0.0, 1.05),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_vline(&mut scene, cur_x, pal.muted, 1.2, true);
    frame.draw_polyline(&mut scene, &curve, pal.primary, 2.4, false);
    frame.draw_points(&mut scene, &[(cur_x, cur_d)], 5.0, pal.danger, Some((pal.bg, 1.2)));
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "Composite D".into(), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: format!("Current ({cur_d:.3})"), color: pal.danger, kind: LegendKind::Dot },
        ],
    );
    Ok(scene)
}

fn build_quality_spc_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let qp = app.quality_panel();
    let res = qp.spc_result();
    let Some((ucl, cl, lcl)) = res.limits else {
        return Err(LeapError::InsufficientData("no SPC chart data".into()));
    };
    if res.points.is_empty() {
        return Err(LeapError::InsufficientData("no SPC points".into()));
    }
    let xs = (0.0, (res.points.len().saturating_sub(1).max(1)) as f64);
    let y_range = padded_bounds(
        res.points.iter().map(|p| p.value).chain([ucl, cl, lcl]),
        0.10,
    );
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("SPC Control Chart — {}", qp.spc_chart.label()),
            x_label: "Subgroup Index".to_string(),
            y_label: qp.active_source.clone().unwrap_or_else(|| "Value".to_string()),
            x_range: padded_bounds([xs.0, xs.1], 0.04),
            y_range,
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_hline(&mut scene, ucl, pal.danger, 1.8, true);
    frame.draw_hline(&mut scene, cl, pal.green, 1.5, false);
    frame.draw_hline(&mut scene, lcl, pal.danger, 1.8, true);
    let poly: Vec<(f64, f64)> = res.points.iter().map(|p| (p.index as f64, p.value)).collect();
    let ok_pts: Vec<(f64, f64)> = res
        .points
        .iter()
        .filter(|p| !p.out_of_control)
        .map(|p| (p.index as f64, p.value))
        .collect();
    let ooc_pts: Vec<(f64, f64)> = res
        .points
        .iter()
        .filter(|p| p.out_of_control)
        .map(|p| (p.index as f64, p.value))
        .collect();
    frame.draw_polyline(&mut scene, &poly, pal.muted, 1.3, false);
    frame.draw_points(&mut scene, &ok_pts, 3.2, pal.primary, None);
    frame.draw_points(&mut scene, &ooc_pts, 5.0, pal.danger, Some((pal.bg, 1.2)));
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: format!("UCL ({ucl:.3})"), color: pal.danger, kind: LegendKind::Line },
            LegendItem { label: format!("CL ({cl:.3})"), color: pal.green, kind: LegendKind::Line },
            LegendItem { label: "In-control".into(), color: pal.primary, kind: LegendKind::Dot },
            LegendItem { label: "Out-of-control".into(), color: pal.danger, kind: LegendKind::Dot },
        ],
    );
    Ok(scene)
}

fn build_quality_capability_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let qp = app.quality_panel();
    let vals: Vec<f64> = qp.capability_values.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return Err(LeapError::InsufficientData("no capability samples".into()));
    }
    let lsl = qp.lsl.trim().parse::<f64>().ok();
    let usl = qp.usl.trim().parse::<f64>().ok();
    let target = qp.target.trim().parse::<f64>().ok();
    let min_v = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max_v = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max_v - min_v).max(1e-9);
    let bins = 10.min(vals.len()).max(1);
    let bw = span / bins as f64;
    let mut counts = vec![0usize; bins];
    for &v in &vals {
        let idx = (((v - min_v) / span * bins as f64) as usize).min(bins - 1);
        counts[idx] += 1;
    }
    let max_c = counts.iter().copied().max().unwrap_or(1).max(1) as f64;
    let mut x_pts = vec![min_v, max_v];
    if let Some(v) = lsl { x_pts.push(v); }
    if let Some(v) = usl { x_pts.push(v); }
    if let Some(v) = target { x_pts.push(v); }

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: "Process Capability Histogram".to_string(),
            x_label: qp.active_source.clone().unwrap_or_else(|| "Measurement".to_string()),
            y_label: "Count".to_string(),
            x_range: padded_bounds(x_pts, 0.08),
            y_range: (0.0, max_c * 1.15),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    for (i, &c) in counts.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let x0 = min_v + i as f64 * bw + bw * 0.05;
        let x1 = min_v + (i + 1) as f64 * bw - bw * 0.05;
        frame.draw_bar(&mut scene, x0, x1, 0.0, c as f64, pal.primary, Some((pal.bg, 0.8)));
    }
    if let Some(v) = lsl { frame.draw_vline(&mut scene, v, pal.danger, 2.0, true); }
    if let Some(v) = usl { frame.draw_vline(&mut scene, v, pal.danger, 2.0, true); }
    if let Some(v) = target { frame.draw_vline(&mut scene, v, pal.green, 1.8, false); }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "Samples".into(), color: pal.primary, kind: LegendKind::Box },
            LegendItem { label: "LSL / USL".into(), color: pal.danger, kind: LegendKind::Line },
            LegendItem { label: "Target".into(), color: pal.green, kind: LegendKind::Line },
        ],
    );
    Ok(scene)
}

fn build_quality_gage_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let qp = app.quality_panel();
    let Some(res) = qp.gage_result() else {
        return Err(LeapError::InsufficientData("Gage R&R result unavailable".into()));
    };
    let cats: Vec<String> = res.rows.iter().map(|r| r.component.label().to_string()).collect();
    let max_pct = res
        .rows
        .iter()
        .map(|r| r.pct_contribution.max(r.pct_study_var))
        .fold(10.0_f64, f64::max);
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Gage R&R ({}) — ndc = {:.1}", res.mode.label(), res.ndc),
            x_label: "Variance Component".to_string(),
            y_label: "Percent (%)".to_string(),
            x_range: (-0.6, (cats.len() as f64) - 0.4),
            y_range: (0.0, (max_pct * 1.15).min(105.0)),
            x_categories: Some(cats),
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    for (i, row) in res.rows.iter().enumerate() {
        frame.draw_bar(&mut scene, i as f64 - 0.34, i as f64 - 0.02, 0.0, row.pct_contribution, pal.primary, None);
        frame.draw_bar(&mut scene, i as f64 + 0.02, i as f64 + 0.34, 0.0, row.pct_study_var, pal.accent, None);
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "%Contribution".into(), color: pal.primary, kind: LegendKind::Box },
            LegendItem { label: "%StudyVar".into(), color: pal.accent, kind: LegendKind::Box },
        ],
    );
    Ok(scene)
}

fn build_reliability_km_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let rel = app.reliability_panel();
    if rel.survival.is_empty() {
        return Err(LeapError::InsufficientData("no survival observations".into()));
    }
    let mut groups: Vec<String> = rel.survival.iter().map(|o| o.group.clone()).collect();
    groups.sort();
    groups.dedup();
    let mut curves = Vec::new();
    let mut max_t = 1.0_f64;
    for g in &groups {
        let obs: Vec<SurvivalObs> = rel.survival.iter().filter(|o| &o.group == g).cloned().collect();
        let c = km_curve(&obs);
        for &(t, _) in &c.polyline {
            max_t = max_t.max(t);
        }
        curves.push((g.clone(), c));
    }
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: "Kaplan-Meier Survival Curves".to_string(),
            x_label: rel.active_source.clone().unwrap_or_else(|| "Time".to_string()),
            y_label: "Survival Probability S(t)".to_string(),
            x_range: (0.0, max_t * 1.05),
            y_range: (0.0, 1.05),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_hline(&mut scene, 0.5, pal.muted, 1.0, true);
    let mut legend = Vec::new();
    for (gi, (g, curve)) in curves.iter().enumerate() {
        let color = pal.series[gi % pal.series.len()];
        frame.draw_polyline(&mut scene, &curve.polyline, color, 2.2, false);
        frame.draw_plus_markers(&mut scene, &curve.censored, 4.5, color, 1.6);
        legend.push(LegendItem { label: g.clone(), color, kind: LegendKind::Line });
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(&mut scene, &legend);
    Ok(scene)
}

fn build_reliability_lifetest_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let rel = app.reliability_panel();
    let fit = fit_life_test(rel.dist, &rel.survival)
        .map_err(|e| LeapError::InsufficientData(format!("life test fit unavailable: {e}")))?;
    let probs = [0.05, 0.10, 0.25, 0.50, 0.75, 0.90, 0.95];
    let mut pts = Vec::new();
    let mut lo_pts = Vec::new();
    let mut hi_pts = Vec::new();
    let mut x_vals = Vec::new();
    for &p in &probs {
        let (log_t, se_log) = life_log_at_p_se(&fit, p);
        let t = log_t.exp();
        let lo = (log_t - 1.96 * se_log).exp();
        let hi = (log_t + 1.96 * se_log).exp();
        if t.is_finite() {
            pts.push((t, p));
            x_vals.push(t);
            if lo.is_finite() && hi.is_finite() {
                lo_pts.push((lo, p));
                hi_pts.push((hi, p));
                x_vals.push(lo);
                x_vals.push(hi);
            }
        }
    }
    if pts.is_empty() {
        return Err(LeapError::InsufficientData("no finite life-test quantiles".into()));
    }
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Parametric Life Test CDF — {}", rel.dist.label()),
            x_label: "Life Time".to_string(),
            y_label: "Cumulative Failure Probability F(t)".to_string(),
            x_range: padded_bounds(x_vals, 0.06),
            y_range: (0.0, 1.0),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_polyline(&mut scene, &lo_pts, pal.muted, 1.2, true);
    frame.draw_polyline(&mut scene, &hi_pts, pal.muted, 1.2, true);
    frame.draw_polyline(&mut scene, &pts, pal.primary, 2.2, false);
    frame.draw_points(&mut scene, &pts, 4.0, pal.accent, None);
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: format!("{} MLE", rel.dist.label()), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: "95% CI".into(), color: pal.muted, kind: LegendKind::Line },
        ],
    );
    Ok(scene)
}

fn build_reliability_alt_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let rel = app.reliability_panel();
    let ref_s = rel.alt_ref_stress.max(1e-6);
    let use_s = rel.alt_current.trim().parse::<f64>().unwrap_or(ref_s * 0.5).max(1e-6);
    let ref_b10 = rel.alt_ref.trim().parse::<f64>().unwrap_or(rel.alt_ref_b10).max(1e-6);
    let slope = rel.alt_slope_text.trim().parse::<f64>().unwrap_or(rel.alt_slope);
    let lo_s = use_s.min(ref_s) * 0.8;
    let hi_s = use_s.max(ref_s) * 1.2;
    let mut curve = Vec::new();
    for i in 0..=40 {
        let s = lo_s + (hi_s - lo_s) * (i as f64 / 40.0);
        if let Some(pred) = alt_predict(ref_s, ref_b10, slope, s) {
            if pred.predicted_b10.is_finite() {
                curve.push((s, pred.predicted_b10));
            }
        }
    }
    if curve.is_empty() {
        return Err(LeapError::InsufficientData("invalid ALT curve parameters".into()));
    }
    let use_b10 = alt_predict(ref_s, ref_b10, slope, use_s).map(|p| p.predicted_b10);
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: "Accelerated Life Test (ALT) B10 Extrapolation".to_string(),
            x_label: "Stress".to_string(),
            y_label: "Predicted B10 Life".to_string(),
            x_range: padded_bounds(curve.iter().map(|p| p.0), 0.06),
            y_range: padded_bounds(curve.iter().map(|p| p.1), 0.10),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_polyline(&mut scene, &curve, pal.primary, 2.2, false);
    frame.draw_points(&mut scene, &[(ref_s, ref_b10)], 4.5, pal.green, None);
    if let Some(b10) = use_b10 {
        frame.draw_points(&mut scene, &[(use_s, b10)], 5.0, pal.accent, Some((pal.bg, 1.0)));
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "ALT Curve".into(), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: "Ref Stress".into(), color: pal.green, kind: LegendKind::Dot },
            LegendItem { label: "Use Stress".into(), color: pal.accent, kind: LegendKind::Dot },
        ],
    );
    Ok(scene)
}

fn build_ts_forecast_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let ts = app.timeseries_panel();
    let series = ts.active_series();
    if series.len() < 4 {
        return Err(LeapError::InsufficientData("time series requires >= 4 samples".into()));
    }
    let res = compute_forecast(&series, ts.model, ts.season_period, ts.horizon);
    let start_f = series.len() as f64;
    let hist: Vec<(f64, f64)> = series.iter().enumerate().map(|(i, &v)| (i as f64, v)).collect();
    let fc: Vec<(f64, f64)> = res
        .forecast
        .iter()
        .enumerate()
        .map(|(i, &v)| (start_f + i as f64, v))
        .collect();
    let lo: Vec<(f64, f64)> = res
        .lower
        .iter()
        .enumerate()
        .map(|(i, &v)| (start_f + i as f64, v))
        .collect();
    let hi: Vec<(f64, f64)> = res
        .upper
        .iter()
        .enumerate()
        .map(|(i, &v)| (start_f + i as f64, v))
        .collect();

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Time Series Forecast — {}", ts.model.label()),
            x_label: "Time Index".to_string(),
            y_label: "Value".to_string(),
            x_range: (0.0, (series.len() + res.forecast.len()).max(1) as f64),
            y_range: padded_bounds(
                series
                    .iter()
                    .chain(res.forecast.iter())
                    .chain(res.lower.iter())
                    .chain(res.upper.iter())
                    .copied(),
                0.08,
            ),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    if ts.show_fan && lo.len() >= 2 {
        frame.draw_band(&mut scene, &lo, &hi, pal.primary.with_alpha(48));
    }
    if ts.show_historical {
        frame.draw_polyline(&mut scene, &hist, pal.primary, 2.0, false);
    }
    if ts.show_forecast && !fc.is_empty() {
        frame.draw_polyline(&mut scene, &fc, pal.accent, 2.2, false);
        frame.draw_points(&mut scene, &fc, 3.0, pal.accent, None);
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "Historical".into(), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: "Forecast".into(), color: pal.accent, kind: LegendKind::Line },
            LegendItem { label: "95% Fan".into(), color: pal.primary.with_alpha(120), kind: LegendKind::Box },
        ],
    );
    Ok(scene)
}

fn build_ts_acf_pacf_scene(
    app: &LeapApp,
    partial: bool,
    options: ExportOptions,
) -> Result<PlotScene, LeapError> {
    let ts = app.timeseries_panel();
    let series = ts.active_series();
    if series.len() < 4 {
        return Err(LeapError::InsufficientData("time series requires >= 4 samples".into()));
    }
    let max_lag = 20.min(series.len().saturating_sub(1)).max(1);
    let vals = if partial {
        pacf(&series, max_lag)
    } else {
        acf(&series, max_lag)
    };
    let bound = 1.96 / (series.len() as f64).sqrt();
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: if partial {
                "Partial Autocorrelation (PACF)".to_string()
            } else {
                "Autocorrelation (ACF)".to_string()
            },
            x_label: "Lag".to_string(),
            y_label: if partial { "PACF" } else { "ACF" }.to_string(),
            x_range: (-0.6, max_lag as f64 + 0.6),
            y_range: (-1.05, 1.05),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_hline(&mut scene, 0.0, pal.axis, 1.0, false);
    frame.draw_hline(&mut scene, bound, pal.danger, 1.3, true);
    frame.draw_hline(&mut scene, -bound, pal.danger, 1.3, true);
    let bar_col = if partial { pal.primary } else { pal.accent };
    for (i, &v) in vals.iter().enumerate() {
        frame.draw_bar(&mut scene, i as f64 - 0.25, i as f64 + 0.25, 0.0, v, bar_col, None);
    }
    frame.pop_clip(&mut scene);
    Ok(scene)
}

fn build_ts_psd_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let ts = app.timeseries_panel();
    let series = ts.active_series();
    if series.len() < 8 {
        return Err(LeapError::InsufficientData("PSD requires >= 8 samples".into()));
    }
    let seg = (series.len() / 4).clamp(16, 128);
    let spec = spectral_summary(&series, ts.sample_rate, ts.window, seg);
    let pts: Vec<(f64, f64)> = spec
        .freqs
        .iter()
        .zip(spec.psd_db.iter())
        .map(|(&f, &d)| (f, d))
        .collect();
    if pts.is_empty() {
        return Err(LeapError::InsufficientData("empty PSD spectrum".into()));
    }
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Welch PSD ({} window)", ts.window.label()),
            x_label: "Frequency [Hz]".to_string(),
            y_label: "Power Spectral Density [dB]".to_string(),
            x_range: padded_bounds(pts.iter().map(|p| p.0), 0.02),
            y_range: padded_bounds(pts.iter().map(|p| p.1), 0.10),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_polyline(&mut scene, &pts, pal.primary, 1.8, false);
    frame.draw_points(&mut scene, &[(spec.peak_hz, spec.peak_db)], 5.0, pal.danger, Some((pal.bg, 1.0)));
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "Welch PSD".into(), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: format!("Peak {:.2} Hz", spec.peak_hz), color: pal.danger, kind: LegendKind::Dot },
        ],
    );
    Ok(scene)
}

fn build_ts_filter_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let ts = app.timeseries_panel();
    let series = ts.active_series();
    if series.len() < 8 {
        return Err(LeapError::InsufficientData("Filter requires >= 8 samples".into()));
    }
    let filtered = butterworth_lowpass(&series, ts.sample_rate, ts.lowpass_cutoff, 2);
    let raw_pts: Vec<(f64, f64)> = series.iter().enumerate().map(|(i, &v)| (i as f64, v)).collect();
    let filt_pts: Vec<(f64, f64)> = filtered.iter().enumerate().map(|(i, &v)| (i as f64, v)).collect();

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Butterworth Zero-Phase Lowpass (fc = {:.2} Hz)", ts.lowpass_cutoff),
            x_label: "Sample Index".to_string(),
            y_label: "Amplitude".to_string(),
            x_range: (0.0, series.len().saturating_sub(1).max(1) as f64),
            y_range: padded_bounds(series.iter().chain(filtered.iter()).copied(), 0.08),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    if ts.show_raw {
        frame.draw_polyline(&mut scene, &raw_pts, pal.muted, 1.4, false);
    }
    if ts.show_filtered {
        frame.draw_polyline(&mut scene, &filt_pts, pal.accent, 2.4, false);
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "Raw".into(), color: pal.muted, kind: LegendKind::Line },
            LegendItem { label: "Filtered".into(), color: pal.accent, kind: LegendKind::Line },
        ],
    );
    Ok(scene)
}

fn build_bayes_conjugate_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let bp = app.bayes_panel();
    let summary = bp
        .conjugate_summary()
        .ok_or_else(|| LeapError::InsufficientData("invalid Bayesian A/B parameters".into()))?;
    let sd_a = summary.sd_a.max(1e-6);
    let sd_b = summary.sd_b.max(1e-6);
    let mut lo = (summary.mean_a - 4.0 * sd_a).min(summary.mean_b - 4.0 * sd_b);
    let mut hi = (summary.mean_a + 4.0 * sd_a).max(summary.mean_b + 4.0 * sd_b);
    if bp.method == ConjugateMethod::BetaBinomial {
        lo = lo.clamp(0.0, 1.0);
        hi = hi.clamp(0.0, 1.0);
    }
    let n = 120usize;
    let normal_pdf = |x: f64, mu: f64, sd: f64| -> f64 {
        let z = (x - mu) / sd;
        (-0.5 * z * z).exp() / (sd * (2.0 * std::f64::consts::PI).sqrt())
    };
    let mut curve_a = Vec::with_capacity(n + 1);
    let mut curve_b = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let x = lo + (hi - lo) * (i as f64 / n as f64);
        curve_a.push((x, normal_pdf(x, summary.mean_a, sd_a)));
        curve_b.push((x, normal_pdf(x, summary.mean_b, sd_b)));
    }
    let max_y = curve_a
        .iter()
        .chain(curve_b.iter())
        .map(|p| p.1)
        .fold(0.0_f64, f64::max)
        .max(1e-6);

    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!(
                "Bayesian A/B Posterior ({}) — P(B > A) = {:.1}%",
                bp.method.label(),
                summary.p_b_beats_a * 100.0
            ),
            x_label: "Posterior Parameter".to_string(),
            y_label: "Density".to_string(),
            x_range: (lo, hi),
            y_range: (0.0, max_y * 1.12),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    let zero_line: Vec<(f64, f64)> = curve_a.iter().map(|&(x, _)| (x, 0.0)).collect();
    frame.draw_band(&mut scene, &zero_line, &curve_a, pal.primary.with_alpha(55));
    frame.draw_band(&mut scene, &zero_line, &curve_b, pal.accent.with_alpha(55));
    frame.draw_polyline(&mut scene, &curve_a, pal.primary, 2.2, false);
    frame.draw_polyline(&mut scene, &curve_b, pal.accent, 2.2, false);
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: format!("Arm A ({:.3})", summary.mean_a), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: format!("Arm B ({:.3})", summary.mean_b), color: pal.accent, kind: LegendKind::Line },
        ],
    );
    Ok(scene)
}

fn build_bayes_mcmc_scene(app: &mut LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let fit = app
        .bayes_panel_mut()
        .mcmc_fit()
        .ok_or_else(|| LeapError::InsufficientData("MCMC posterior fit unavailable".into()))?;
    if fit.param_names.is_empty() {
        return Err(LeapError::InsufficientData("no MCMC parameters".into()));
    }
    let mut x_vals = vec![0.0];
    for (i, _) in fit.param_names.iter().enumerate() {
        if let Some(&m) = fit.mean.get(i) {
            x_vals.push(m);
        }
        if let Some(&(lo, hi)) = fit.hdi95.get(i) {
            x_vals.push(lo);
            x_vals.push(hi);
        }
    }
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: "MCMC Posterior Means & 95% HDI".to_string(),
            x_label: "Parameter Estimate".to_string(),
            y_label: "Parameter".to_string(),
            x_range: padded_bounds(x_vals, 0.12),
            y_range: (-0.6, (fit.param_names.len() as f64) - 0.4),
            x_categories: None,
            y_categories: Some(fit.param_names.clone()),
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_vline(&mut scene, 0.0, pal.muted, 1.2, true);
    for (i, _) in fit.param_names.iter().enumerate() {
        let y = i as f64;
        if let Some(&(lo, hi)) = fit.hdi95.get(i) {
            frame.draw_polyline(&mut scene, &[(lo, y), (hi, y)], pal.primary, 3.0, false);
        }
        if let Some(&m) = fit.mean.get(i) {
            frame.draw_points(&mut scene, &[(m, y)], 5.0, pal.accent, Some((pal.bg, 1.2)));
        }
    }
    frame.pop_clip(&mut scene);
    frame.draw_legend(
        &mut scene,
        &[
            LegendItem { label: "95% HDI".into(), color: pal.primary, kind: LegendKind::Line },
            LegendItem { label: "Posterior Mean".into(), color: pal.accent, kind: LegendKind::Dot },
        ],
    );
    Ok(scene)
}

fn build_bayes_lmm_scene(app: &mut LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let summary = app
        .bayes_panel_mut()
        .lmm_summary()
        .ok_or_else(|| LeapError::InsufficientData("LMM summary unavailable".into()))?;
    if summary.blup_intervals.is_empty() {
        return Err(LeapError::InsufficientData("no LMM BLUP intercepts".into()));
    }
    let cats: Vec<String> = summary.blup_intervals.iter().map(|(n, _)| n.clone()).collect();
    let x_range = padded_bounds(
        summary.blup_intervals.iter().map(|(_, v)| *v).chain(std::iter::once(0.0)),
        0.15,
    );
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Mixed Models ({}) — BLUP Intercepts (ICC = {:.3})", summary.method, summary.icc),
            x_label: "BLUP Random Intercept".to_string(),
            y_label: "Group".to_string(),
            x_range,
            y_range: (-0.6, (cats.len() as f64) - 0.4),
            x_categories: None,
            y_categories: Some(cats),
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    frame.draw_vline(&mut scene, 0.0, pal.axis, 1.2, false);
    for (i, (_, est)) in summary.blup_intervals.iter().enumerate() {
        let color = if *est >= 0.0 { pal.primary } else { pal.accent };
        frame.draw_hbar(&mut scene, 0.0, *est, i as f64, 0.28, color, None);
    }
    frame.pop_clip(&mut scene);
    Ok(scene)
}

// ── Modern Docked Linked Plots & Prediction Profiler ────────────────────────

fn build_linked_scatter_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let x_col = app.x_col().unwrap_or("x");
    let y_col = app.y_col().unwrap_or("y");
    if app.row_count() > leap_plot::lod::DENSE_SCATTER_THRESHOLD {
        let spec = crate::report::GraphSpec {
            x_col: Some(x_col.to_string()),
            y_col: Some(y_col.to_string()),
            color_col: None,
            wrap_col: None,
            layer: GraphLayer::Scatter,
        };
        return build_graph_builder_scene_dense(app, &spec, options);
    }
    let pts = app.plot_points();
    if pts.is_empty() {
        return Err(LeapError::InsufficientData("no linked scatter points".into()));
    }
    let sel = app.selection();
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Linked Scatter — {y_col} vs {x_col}"),
            x_label: axis_with_units(app, x_col),
            y_label: axis_with_units(app, y_col),
            x_range: padded_bounds(pts.iter().map(|p| p.x), 0.06),
            y_range: padded_bounds(pts.iter().map(|p| p.y), 0.08),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    let unsel: Vec<(f64, f64)> = pts.iter().filter(|p| !sel.contains(p.row_id)).map(|p| (p.x, p.y)).collect();
    let selected: Vec<(f64, f64)> = pts.iter().filter(|p| sel.contains(p.row_id)).map(|p| (p.x, p.y)).collect();
    frame.draw_points(&mut scene, &unsel, 3.0, pal.primary, None);
    frame.draw_points(&mut scene, &selected, 4.5, pal.accent, Some((pal.bg, 1.0)));
    frame.pop_clip(&mut scene);
    Ok(scene)
}

fn build_linked_histogram_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let y_col = app.y_col().unwrap_or("y");
    let bins = if app.row_count() > leap_plot::lod::DENSE_SCATTER_THRESHOLD {
        let table = app.table();
        let y_idx = table
            .column_index(y_col)
            .ok_or_else(|| LeapError::InsufficientData("no linked histogram points".into()))?;
        let b = histogram_bins_columnar(table, y_idx, app.compact_row_states(), 12, false);
        if b.is_empty() {
            return Err(LeapError::InsufficientData("no linked histogram points".into()));
        }
        b
    } else {
        let pts = app.plot_points();
        if pts.is_empty() {
            return Err(LeapError::InsufficientData("no linked histogram points".into()));
        }
        let sel = app.selection();
        histogram_bins(&pts, &sel, 12)
    };
    let x_lo = bins.first().map(|b| b.x_start).unwrap_or(0.0);
    let x_hi = bins.last().map(|b| b.x_end).unwrap_or(1.0);
    let max_c = bins.iter().map(|b| b.total).max().unwrap_or(1).max(1) as f64;
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Linked Histogram — {y_col}"),
            x_label: axis_with_units(app, y_col),
            y_label: "Count".to_string(),
            x_range: (x_lo, x_hi),
            y_range: (0.0, max_c * 1.12),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    for b in &bins {
        if b.total == 0 {
            continue;
        }
        let gap = (b.x_end - b.x_start) * 0.06;
        frame.draw_bar(&mut scene, b.x_start + gap, b.x_end - gap, 0.0, b.total as f64, pal.primary, Some((pal.bg, 0.6)));
        if b.selected > 0 {
            frame.draw_bar(&mut scene, b.x_start + gap, b.x_end - gap, 0.0, b.selected as f64, pal.accent, None);
        }
    }
    frame.pop_clip(&mut scene);
    Ok(scene)
}

fn build_profiler_scene(app: &LeapApp, options: ExportOptions) -> Result<PlotScene, LeapError> {
    let st = app.analysis();
    let result = st
        .result
        .as_ref()
        .ok_or_else(|| LeapError::InsufficientData("fit OLS before exporting profiler".into()))?;
    let (x_min, x_max) = if st.x_max > st.x_min {
        (st.x_min, st.x_max)
    } else {
        (st.x_min - 1.0, st.x_min + 1.0)
    };
    let n = 48usize;
    let xs: Vec<f64> = (0..n)
        .map(|i| x_min + (x_max - x_min) * (i as f64 / (n - 1) as f64))
        .collect();
    let bands = prediction_bands(result, st.x_mean, st.x_sxx, &xs);
    if bands.is_empty() {
        return Err(LeapError::InsufficientData("profiler bands unavailable".into()));
    }
    let y_vals: Vec<f64> = bands
        .iter()
        .flat_map(|b| [b.mean, b.ci_lo, b.ci_hi, b.pi_lo, b.pi_hi])
        .collect();
    let mut scene = PlotScene::new(options.width, options.height, options.theme);
    let pal = scene.palette;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(options.width),
            h: f64::from(options.height),
            title: format!("Prediction Profiler — {} vs {}", st.y_col, st.x_col),
            x_label: axis_with_units(app, &st.x_col),
            y_label: axis_with_units(app, &st.y_col),
            x_range: (x_min, x_max),
            y_range: padded_bounds(y_vals, 0.08),
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    if st.include_pi {
        let lo: Vec<(f64, f64)> = bands.iter().map(|b| (b.x, b.pi_lo)).collect();
        let hi: Vec<(f64, f64)> = bands.iter().map(|b| (b.x, b.pi_hi)).collect();
        frame.draw_band(&mut scene, &lo, &hi, pal.violet.with_alpha(45));
    }
    if st.include_ci {
        let lo: Vec<(f64, f64)> = bands.iter().map(|b| (b.x, b.ci_lo)).collect();
        let hi: Vec<(f64, f64)> = bands.iter().map(|b| (b.x, b.ci_hi)).collect();
        frame.draw_band(&mut scene, &lo, &hi, pal.green.with_alpha(65));
    }
    let mean_pts: Vec<(f64, f64)> = bands.iter().map(|b| (b.x, b.mean)).collect();
    frame.draw_polyline(&mut scene, &mean_pts, pal.accent, 2.4, false);
    frame.pop_clip(&mut scene);
    Ok(scene)
}

/// Draw the unified Export Plot modal window inside `egui::Context`.
pub fn render_export_dialog(
    ctx: &egui::Context,
    dlg: &mut ExportPlotDialogState,
    ui_dark: bool,
) -> Option<(PlotExportTarget, PathBuf, ExportFormat, ExportOptions)> {
    if !dlg.open {
        return None;
    }
    let mut open = dlg.open;
    let mut submit = None;
    let mut close_now = false;

    egui::Window::new(format!("Export Plot — {}", dlg.target.display_name()))
        .id(egui::Id::new("leap_export_plot_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .min_width(440.0)
        .default_width(500.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let (s, c) = render_export_dialog_contents(ui, dlg, ui_dark);
            submit = s;
            close_now = c;
        });

    dlg.open = open && !close_now;
    submit
}

/// Render the inner contents of the Export Plot dialog (reused for detachable native viewports).
pub fn render_export_dialog_contents(
    ui: &mut egui::Ui,
    dlg: &mut ExportPlotDialogState,
    ui_dark: bool,
) -> (Option<(PlotExportTarget, PathBuf, ExportFormat, ExportOptions)>, bool) {
    let mut submit = None;
    let mut close_now = false;
    ui.horizontal(|ui| {
        ui.label("Format:");
        if ui.selectable_label(dlg.format == ExportFormat::Svg, "SVG (Vector)").clicked() {
            dlg.format = ExportFormat::Svg;
            dlg.sync_extension();
        }
        if ui.selectable_label(dlg.format == ExportFormat::Png, "PNG (Raster)").clicked() {
            dlg.format = ExportFormat::Png;
            dlg.sync_extension();
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Theme:");
        ui.selectable_value(&mut dlg.theme, ExportThemeChoice::Light, "Light (Print)");
        ui.selectable_value(&mut dlg.theme, ExportThemeChoice::Dark, "Dark");
        ui.selectable_value(&mut dlg.theme, ExportThemeChoice::FollowUi, "Follow UI");
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Width:");
        ui.add(egui::DragValue::new(&mut dlg.width).range(320..=3840).speed(10.0).suffix(" px"));
        ui.label("Height:");
        ui.add(egui::DragValue::new(&mut dlg.height).range(240..=2160).speed(10.0).suffix(" px"));
        if dlg.format == ExportFormat::Png {
            ui.label("Scale:");
            for s in [1u32, 2, 3] {
                ui.selectable_value(&mut dlg.scale, s, format!("{s}x"));
            }
        }
    });
    if dlg.format == ExportFormat::Png {
        ui.weak(format!(
            "Output resolution: {} x {} px",
            dlg.width * dlg.scale,
            dlg.height * dlg.scale
        ));
    }
    ui.add_space(6.0);
    ui.label("Destination file path:");
    let edit = ui.add(
        egui::TextEdit::singleline(&mut dlg.path_input)
            .desired_width(f32::INFINITY)
            .hint_text("/path/to/plot.svg or plot.png"),
    );
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if let Some(ref err) = dlg.error {
        ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("Export").clicked() || enter {
            let trimmed = dlg.path_input.trim();
            if trimmed.is_empty() {
                dlg.error = Some("Destination path cannot be empty.".to_string());
            } else {
                submit = Some((
                    dlg.target.clone(),
                    PathBuf::from(trimmed),
                    dlg.format,
                    dlg.resolve_options(ui_dark),
                ));
            }
        }
        if ui.button("Cancel (Esc)").clicked() {
            close_now = true;
        }
    });
    (submit, close_now)
}
