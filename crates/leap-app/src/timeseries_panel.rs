//! Time Series & DSP panel (GPL-3.0-or-later).
//!
//! Clean-room panel (ADR-0006): every statistical computation (Holt-Winters,
//! ARIMA(1,1,1), Ljung-Box, ADF, ACF/PACF, Welch PSD, Butterworth lowpass,
//! THD/SNR) is delegated to the shared `leap-stats` engine for exact
//! CLI/GUI parity.
//!
//! Font-safe ASCII glyphs only. Theme-aware through egui (dark_mode). Renders
//! through `egui_plot` and is exercised headlessly via `egui::Context::run`
//! tests.
//!
//! Tabs:
//! 1. Forecast: series selector / built-in seasonal demo signal, Holt-Winters
//!    or ARIMA(1,1,1), horizon slider, live historical + forecast + 95% fan,
//!    Ljung-Box / ADF readout.
//! 2. ACF/PACF: bar chart with +/- Bartlett significance bounds.
//! 3. Spectral & Filter: sample-rate input, window selector (Hann, Hamming,
//!    Blackman-Harris, Flat-Top), Welch PSD in dB with dominant peak Hz and
//!    THD/SNR readout, plus interactive Butterworth lowpass cutoff slider
//!    overlaying raw vs zero-phase filtered signal.

use egui::{Color32, RichText, Ui};
use egui_plot::{Bar, BarChart, Line, Points, Plot};
use std::f64::consts::PI;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSeriesTab {
    Forecast,
    AcfPacf,
    Spectral,
}

impl TimeSeriesTab {
    pub const ALL: [TimeSeriesTab; 3] = [
        TimeSeriesTab::Forecast,
        TimeSeriesTab::AcfPacf,
        TimeSeriesTab::Spectral,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimeSeriesTab::Forecast => "Forecast",
            TimeSeriesTab::AcfPacf => "ACF / PACF",
            TimeSeriesTab::Spectral => "Spectral & Filter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForecastModel {
    HoltWinters,
    Arima11,
}

impl ForecastModel {
    pub const ALL: [ForecastModel; 2] = [ForecastModel::HoltWinters, ForecastModel::Arima11];

    pub fn label(self) -> &'static str {
        match self {
            ForecastModel::HoltWinters => "Holt-Winters",
            ForecastModel::Arima11 => "ARIMA(1,1,1)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Hann,
    Hamming,
    BlackmanHarris,
    FlatTop,
}

impl WindowKind {
    pub const ALL: [WindowKind; 4] = [
        WindowKind::Hann,
        WindowKind::Hamming,
        WindowKind::BlackmanHarris,
        WindowKind::FlatTop,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WindowKind::Hann => "Hann",
            WindowKind::Hamming => "Hamming",
            WindowKind::BlackmanHarris => "Blackman-Harris",
            WindowKind::FlatTop => "Flat-Top",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ForecastResult {
    /// Fitted values for the historical portion.
    pub fitted: Vec<f64>,
    /// Forecast points (horizon entries).
    pub forecast: Vec<f64>,
    /// Lower 95% fan bound.
    pub lower: Vec<f64>,
    /// Upper 95% fan bound.
    pub upper: Vec<f64>,
    /// Residual standard deviation.
    pub residual_sd: f64,
    /// Innovations (ARIMA) or in-sample residuals; empty means "derive from fitted".
    pub residuals: Vec<f64>,
}

#[derive(Debug, Clone)]
pub struct SpectralResult {
    pub freqs: Vec<f64>,
    pub psd_db: Vec<f64>,
    pub peak_hz: f64,
    pub peak_db: f64,
    pub signal_power: f64,
    pub thd_pct: f64,
    pub snr_db: f64,
}

#[derive(Debug, Clone)]
pub struct TimeSeriesPanel {
    pub tab: TimeSeriesTab,
    /// Selected series index: 0 = demo, 1..N = dataset series (index 0..N-1).
    pub selected_series: usize,
    /// Host-pushed numeric series.
    pub dataset_series: Vec<(String, Vec<f64>)>,
    pub model: ForecastModel,
    pub horizon: usize,
    pub season_period: usize,
    pub sample_rate: f64,
    pub window: WindowKind,
    pub lowpass_cutoff: f64,
    pub show_historical: bool,
    pub show_forecast: bool,
    pub show_fan: bool,
    pub show_raw: bool,
    pub show_filtered: bool,
    pub ljung_box_q: f64,
    pub ljung_box_df: usize,
    pub ljung_box_reject: bool,
    pub adf_stat: f64,
    pub adf_reject: bool,
}

impl Default for TimeSeriesPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl TimeSeriesPanel {
    pub fn new() -> Self {
        Self {
            tab: TimeSeriesTab::Forecast,
            selected_series: 0,
            dataset_series: Vec::new(),
            model: ForecastModel::HoltWinters,
            horizon: 12,
            season_period: 12,
            sample_rate: 100.0,
            window: WindowKind::Hann,
            lowpass_cutoff: 10.0,
            show_historical: true,
            show_forecast: true,
            show_fan: true,
            show_raw: true,
            show_filtered: true,
            ljung_box_q: 0.0,
            ljung_box_df: 10,
            ljung_box_reject: false,
            adf_stat: 0.0,
            adf_reject: false,
        }
    }

    /// Push host dataset numeric series. Resets selection to demo.
    pub fn set_dataset_series(&mut self, series: Vec<(String, Vec<f64>)>) {
        self.dataset_series = series;
        if self.selected_series > 1 && self.selected_series > self.dataset_series.len() + 1 {
            self.selected_series = 0;
        }
    }

    /// Number of selectable series (demo + dataset).
    pub fn series_count(&self) -> usize {
        1 + self.dataset_series.len()
    }

    /// Names for the dropdown (demo first).
    pub fn series_names(&self) -> Vec<String> {
        let mut names = vec!["Demo seasonal".to_string()];
        for (n, _) in &self.dataset_series {
            names.push(n.clone());
        }
        names
    }

    /// The active series (demo signal or the selected dataset column).
    pub fn active_series(&self) -> Vec<f64> {
        if self.selected_series == 0 {
            return demo_signal(self.season_period, 96);
        }
        let idx = self.selected_series - 1;
        self.dataset_series
            .get(idx)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| demo_signal(self.season_period, 96))
    }

    /// Set the series selection index (0 = demo, 1..N = dataset entry N-1).
    pub fn set_selector_value(&mut self, value: usize) {
        self.selected_series = value.min(self.series_count().saturating_sub(1));
    }

    /// Load an active table numeric column as the active series. The column is
    /// stored (replacing any existing entry with the same name) and selected.
    /// Returns `false` when the series is rejected (too short or contains
    /// non-finite values); the panel is left unchanged in that case.
    pub fn load_table_series(&mut self, col_name: &str, values: &[f64]) -> bool {
        if values.len() < 4 || values.iter().any(|v| !v.is_finite()) {
            return false;
        }
        if let Some(entry) = self.dataset_series.iter_mut().find(|(n, _)| n == col_name) {
            entry.1 = values.to_vec();
        } else {
            self.dataset_series.push((col_name.to_string(), values.to_vec()));
        }
        let idx = self.dataset_series.iter().position(|(n, _)| n == col_name);
        if let Some(i) = idx {
            self.selected_series = i + 1;
        }
        true
    }
}

/// Compact "Data Source" bar above [`show`]. The bar selects between the demo
/// preset and an active Data Table column; choosing "Demo Preset" resets the
/// panel to its demo defaults.
pub fn show_with_table(
    ui: &mut Ui,
    panel: &mut TimeSeriesPanel,
    numeric_cols: &[(String, Vec<f64>)],
) {
    let demo_label = "Demo Preset".to_string();
    let mut picked: Option<usize> = None;
    let current = if panel.selected_series == 0 {
        demo_label.clone()
    } else {
        panel
            .dataset_series
            .get(panel.selected_series - 1)
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| demo_label.clone())
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new("Data Source:").strong().small());
        let current_label = current.clone();
        egui::ComboBox::from_id_salt("timeseries_source_bar")
            .selected_text(current_label.clone())
            .show_ui(ui, |ui| {
                if ui.selectable_label(current_label == demo_label, &demo_label).clicked() {
                    picked = Some(0);
                }
                for (i, (name, _)) in numeric_cols.iter().enumerate() {
                    if ui.selectable_label(current_label == *name, name).clicked() {
                        picked = Some(i + 1);
                    }
                }
            });
    });
    if let Some(i) = picked {
        if i == 0 {
            *panel = TimeSeriesPanel::new();
        } else if let Some((name, values)) = numeric_cols.get(i - 1) {
            panel.load_table_series(name, values);
        }
    }
    show(ui, panel);
}

// ---------------------------------------------------------------------------
// Demo signal
// ---------------------------------------------------------------------------

pub fn demo_signal(period: usize, n: usize) -> Vec<f64> {
    let period = period.max(2);
    let mut out = Vec::with_capacity(n);
    for t in 0..n {
        let trend = 8.0 + 0.05 * t as f64;
        let seasonal = 3.0 * (2.0 * PI * t as f64 / period as f64).sin();
        let noise = 0.55 * (t as f64 * 12.9898).sin() * (t as f64 * 78.233).cos();
        out.push(trend + seasonal + noise);
    }
    out
}

// Computation — delegates to the shared `leap-stats` engine (exact CLI/GUI
// parity; no divergent in-module reimplementations).
// ---------------------------------------------------------------------------

fn ls_window(window: WindowKind) -> leap_stats::dsp_fft::Window {
    match window {
        WindowKind::Hann => leap_stats::dsp_fft::Window::Hann,
        WindowKind::Hamming => leap_stats::dsp_fft::Window::Hamming,
        WindowKind::BlackmanHarris => leap_stats::dsp_fft::Window::BlackmanHarris,
        WindowKind::FlatTop => leap_stats::dsp_fft::Window::FlatTop,
    }
}

pub fn apply_window(window: WindowKind, segment: &[f64]) -> Vec<f64> {
    let n = segment.len();
    if n <= 1 {
        return segment.to_vec();
    }
    let coeffs = leap_stats::dsp_fft::window_coeffs(ls_window(window), n);
    segment.iter().zip(coeffs.iter()).map(|(&v, &c)| v * c).collect()
}

/// Welch one-sided PSD, in dB, with true frequencies.
pub fn welch_psd(signal: &[f64], sample_rate: f64, window: WindowKind, segment: usize) -> Vec<(f64, f64)> {
    let n = signal.len();
    if n < 4 || sample_rate <= 0.0 {
        return Vec::new();
    }
    let seg = segment.max(4).min(n);
    let overlap = seg / 2;
    let psd_db = leap_stats::dsp_fft::welch_psd_db(signal, sample_rate, seg, overlap, ls_window(window));
    if psd_db.is_empty() {
        return Vec::new();
    }
    let bin_hz = sample_rate / seg as f64;
    psd_db
        .iter()
        .enumerate()
        .map(|(k, &db)| (k as f64 * bin_hz, db))
        .collect()
}

/// Welch PSD summary: dominant peak + THD/SNR (documented heuristics).
pub fn spectral_summary(
    signal: &[f64],
    sample_rate: f64,
    window: WindowKind,
    segment: usize,
) -> SpectralResult {
    let spec = welch_psd(signal, sample_rate, window, segment);
    let n = signal.len();
    let signal_power = if n > 0 {
        let m = signal.iter().sum::<f64>() / n as f64;
        signal.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / n as f64
    } else {
        0.0
    };
    if spec.is_empty() {
        return SpectralResult {
            freqs: Vec::new(),
            psd_db: Vec::new(),
            peak_hz: 0.0,
            peak_db: 0.0,
            signal_power,
            thd_pct: 0.0,
            snr_db: 0.0,
        };
    }
    let mut peak_idx = 0usize;
    for (k, &(_, db)) in spec.iter().enumerate().skip(1) {
        if db > spec[peak_idx].1 {
            peak_idx = k;
        }
    }
    let (peak_hz, peak_db) = spec[peak_idx];
    let thd_pct = if n >= 4 {
        leap_stats::dsp_fft::total_harmonic_distortion(signal, sample_rate)
    } else {
        0.0
    };
    let mut snr_db = if n >= 4 {
        leap_stats::dsp_fft::signal_to_noise_ratio(signal, sample_rate)
    } else {
        0.0
    };
    if !snr_db.is_finite() {
        snr_db = 99.0; // report an upper bound, not infinity, in the UI
    }
    SpectralResult {
        freqs: spec.iter().map(|&(f, _)| f).collect(),
        psd_db: spec.iter().map(|&(_, d)| d).collect(),
        peak_hz,
        peak_db,
        signal_power,
        thd_pct,
        snr_db,
    }
}

pub fn acf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    leap_stats::timeseries::acf(signal, max_lag)
        .unwrap_or_else(|_| vec![0.0; max_lag + 1])
        .iter()
        .map(|&v| if v.is_finite() { v } else { 0.0 })
        .collect()
}

pub fn pacf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    leap_stats::timeseries::pacf(signal, max_lag)
        .unwrap_or_else(|_| vec![0.0; max_lag + 1])
        .iter()
        .map(|&v| if v.is_finite() { v } else { 0.0 })
        .collect()
}

fn degenerate_forecast(signal: &[f64], horizon: usize) -> ForecastResult {
    let level = signal.last().cloned().unwrap_or(0.0);
    ForecastResult {
        fitted: signal.to_vec(),
        forecast: vec![level; horizon],
        lower: vec![level; horizon],
        upper: vec![level; horizon],
        residual_sd: 0.0,
        residuals: Vec::new(),
    }
}

pub fn holt_winters_fit(signal: &[f64], period: usize, horizon: usize) -> ForecastResult {
    let model = leap_stats::timeseries::HoltWintersModel::TripleAdditive;
    let output = match leap_stats::timeseries::holt_winters(signal, model, None, period) {
        Ok(o) => o,
        Err(_) => return degenerate_forecast(signal, horizon),
    };
    let forecasts =
        leap_stats::timeseries::holt_winters_forecast(&output, model, horizon, period)
            .unwrap_or_else(|_| Vec::new());
    let intervals =
        leap_stats::timeseries::holt_winters_predict_interval(&output, model, horizon, period, 0.95)
            .unwrap_or_else(|_| Vec::new());
    let n = signal.len();
    let residual_sd = (output.sse / n.saturating_sub(1).max(1) as f64).sqrt();
    let mut forecast = Vec::with_capacity(horizon);
    let mut lower = Vec::with_capacity(horizon);
    let mut upper = Vec::with_capacity(horizon);
    for h in 0..horizon {
        let f = forecasts
            .get(h)
            .copied()
            .unwrap_or_else(|| signal.last().copied().unwrap_or(0.0));
        let (lo, hi) = intervals
            .get(h)
            .map(|iv| (iv.lower, iv.upper))
            .unwrap_or((f, f));
        forecast.push(f);
        lower.push(lo);
        upper.push(hi);
    }
    ForecastResult {
        fitted: output.fitted,
        forecast,
        lower,
        upper,
        residual_sd,
        residuals: Vec::new(),
    }
}

pub fn arima_11_fit(signal: &[f64], horizon: usize) -> ForecastResult {
    let spec = match leap_stats::arima::ArimaSpec::new(1, 1, 1) {
        Ok(s) => s,
        Err(_) => return degenerate_forecast(signal, horizon),
    };
    let token = leap_core::CancelToken::new();
    let result = match leap_stats::arima::fit_arima(signal, &spec, &token) {
        Ok(r) => r,
        Err(_) => return degenerate_forecast(signal, horizon),
    };
    let points = match leap_stats::arima::forecast(&result, horizon, &token) {
        Ok(p) => p,
        Err(_) => return degenerate_forecast(signal, horizon),
    };
    let forecast: Vec<f64> = points.iter().map(|p| p.mean).collect();
    let lower: Vec<f64> = points.iter().map(|p| p.lo95).collect();
    let upper: Vec<f64> = points.iter().map(|p| p.hi95).collect();
    ForecastResult {
        fitted: signal.to_vec(),
        forecast,
        lower,
        upper,
        residual_sd: result.sigma2.sqrt(),
        residuals: result.residuals.clone(),
    }
}

pub fn ljung_box(residuals: &[f64], lags: usize) -> (f64, usize, bool) {
    match leap_stats::timeseries::ljung_box_test(residuals, lags) {
        Ok(r) => (r.q, r.df, r.p_value < 0.05),
        Err(_) => (0.0, lags, false),
    }
}

pub fn adf_test(signal: &[f64]) -> (f64, bool) {
    match leap_stats::timeseries::adf_test(signal, leap_stats::timeseries::AdjModel::Constant) {
        Ok(r) => (r.tau, r.reject_unit_root_5pct),
        Err(_) => (0.0, false),
    }
}

pub fn butterworth_lowpass(signal: &[f64], sample_rate: f64, cutoff_hz: f64, order: usize) -> Vec<f64> {
    if signal.len() < 4 || sample_rate <= 0.0 || cutoff_hz <= 0.0 {
        return signal.to_vec();
    }
    let nyquist = sample_rate / 2.0;
    let cutoff_norm = (cutoff_hz / nyquist).clamp(1e-4, 0.999);
    let filter = match leap_stats::dsp_filter::butterworth(
        order.max(1),
        &[cutoff_norm],
        sample_rate,
        leap_stats::dsp_filter::FilterType::Lowpass,
    ) {
        Ok(f) => f,
        Err(_) => return signal.to_vec(),
    };
    filter.filtfilt(signal)
}

pub fn compute_forecast(
    series: &[f64],
    model: ForecastModel,
    season: usize,
    horizon: usize,
) -> ForecastResult {
    match model {
        ForecastModel::HoltWinters => holt_winters_fit(series, season, horizon),
        ForecastModel::Arima11 => arima_11_fit(series, horizon),
    }
}

fn residuals_of(series: &[f64], result: &ForecastResult) -> Vec<f64> {
    if !result.residuals.is_empty() {
        return result.residuals.clone();
    }
    let n = series.len().min(result.fitted.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(series[i] - result.fitted[i]);
    }
    out
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

pub fn show(ui: &mut Ui, state: &mut TimeSeriesPanel) {
    ui.horizontal(|ui| {
        ui.heading("Time Series & DSP");
        ui.weak("(clean-room)");
    });
    ui.separator();
    ui.horizontal(|ui| {
        for tab in TimeSeriesTab::ALL {
            if ui.selectable_label(state.tab == tab, tab.label()).clicked() {
                state.tab = tab;
            }
        }
    });
    ui.add_space(4.0);
    match state.tab {
        TimeSeriesTab::Forecast => render_forecast(ui, state),
        TimeSeriesTab::AcfPacf => render_acf_pacf(ui, state),
        TimeSeriesTab::Spectral => render_spectral(ui, state),
    }
}

fn accent_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x5a, 0x9e, 0xe0)
    } else {
        Color32::from_rgb(0x1f, 0x4e, 0x96)
    }
}

fn muted_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x9a, 0xa4, 0xb0)
    } else {
        Color32::from_rgb(0x66, 0x6c, 0x7a)
    }
}

fn risk_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0xe0, 0x5a, 0x5a)
    } else {
        Color32::from_rgb(0xc0, 0x20, 0x20)
    }
}

fn series_dropdown(ui: &mut Ui, state: &mut TimeSeriesPanel) {
    let names = state.series_names();
    let label = names.get(state.selected_series).cloned().unwrap_or_else(|| "Demo seasonal".to_string());
    egui::ComboBox::from_label("Series")
        .selected_text(label)
        .show_ui(ui, |ui| {
            for i in 0..names.len() {
                if ui.selectable_label(state.selected_series == i, &names[i]).clicked() {
                    state.selected_series = i;
                }
            }
        });
}

fn render_forecast(ui: &mut Ui, state: &mut TimeSeriesPanel) {
    let series = state.active_series();
    ui.horizontal(|ui| {
        series_dropdown(ui, state);
        egui::ComboBox::from_label("Model")
            .selected_text(state.model.label())
            .show_ui(ui, |ui| {
                for m in ForecastModel::ALL {
                    if ui.selectable_label(state.model == m, m.label()).clicked() {
                        state.model = m;
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        ui.label("Horizon:");
        ui.add(egui::Slider::new(&mut state.horizon, 1..=48).text("steps"));
        ui.label(format!("period {}", state.season_period));
    });

    if series.len() < 4 {
        ui.weak("Need at least 4 samples (demo signal loads automatically).");
        return;
    }

    let result = compute_forecast(&series, state.model, state.season_period, state.horizon);
    let resid = residuals_of(&series, &result);
    let (q, df, reject) = ljung_box(&resid, 10);
    state.ljung_box_q = q;
    state.ljung_box_df = df;
    state.ljung_box_reject = reject;
    let (adf, adf_reject) = adf_test(&series);
    state.adf_stat = adf;
    state.adf_reject = adf_reject;

    let accent = accent_color(ui);
    let muted = muted_color(ui);
    let n = series.len();
    let start_f = n as f64;

    let fc_h = (ui.available_height() * 0.58).clamp(240.0, 680.0);
    Plot::new("ts_forecast_plot")
        .legend(egui_plot::Legend::default())
        .height(fc_h)
        .show(ui, |plot_ui| {
            if state.show_historical {
                let pts: Vec<[f64; 2]> = series
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [i as f64, v])
                    .collect();
                plot_ui.line(Line::new(pts).name("historical").color(accent).width(2.0_f32));
            }
            if state.show_forecast && !result.forecast.is_empty() {
                let pts: Vec<[f64; 2]> = result
                    .forecast
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [start_f + i as f64, v])
                    .collect();
                plot_ui.line(Line::new(pts.clone()).name("forecast").color(Color32::from_rgb(0xd9, 0x7a, 0x3d)).width(2.0_f32));
                plot_ui.points(
                    Points::new(pts).color(Color32::from_rgb(0xd9, 0x7a, 0x3d)).radius(3.0_f32),
                );
            }
            if state.show_fan && !result.lower.is_empty() {
                let upper_pts: Vec<[f64; 2]> = result
                    .upper
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [start_f + i as f64, v])
                    .collect();
                let lower_pts: Vec<[f64; 2]> = result
                    .lower
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [start_f + i as f64, v])
                    .collect();
                let fan_color = Color32::from_rgba_unmultiplied(0x5a, 0x9e, 0xe0, 90);
                plot_ui.line(Line::new(upper_pts).name("+95% fan").color(fan_color).width(1.0_f32));
                plot_ui.line(Line::new(lower_pts).name("-95% fan").color(fan_color).width(1.0_f32));
            }
            let _ = muted;
        });

    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Diagnostics").strong());
        ui.weak(format!("residual sd: {:.3}", result.residual_sd));
    });
    ui.label(format!(
        "Ljung-Box: Q({} df) = {:.2}  ({})",
        state.ljung_box_df,
        state.ljung_box_q,
        if state.ljung_box_reject { "reject normal (p<0.05)" } else { "consistent with normal" }
    ));
    ui.label(format!(
        "ADF: t = {:.2}  ({})",
        state.adf_stat,
        if state.adf_reject { "stationary (p<0.05)" } else { "not conclusive" }
    ));
    ui.label(
        RichText::new(format!(
            "Model: {} | Horizon: {} steps | Demo/Dataset",
            state.model.label(),
            state.horizon
        ))
        .weak()
        .small(),
    );
}

fn render_acf_pacf(ui: &mut Ui, state: &mut TimeSeriesPanel) {
    let series = state.active_series();
    ui.horizontal(|ui| {
        series_dropdown(ui, state);
        let max_lag = 20.min(series.len().saturating_sub(1)).max(1);
        ui.label(format!("lags 0..{}", max_lag));
    });

    if series.len() < 4 {
        ui.weak("Need at least 4 samples.");
        return;
    }
    let max_lag = 20.min(series.len().saturating_sub(1)).max(1);
    let ac = acf(&series, max_lag);
    let pc = pacf(&series, max_lag);
    let bounds = 1.96 / (series.len() as f64).sqrt();

    let accent = accent_color(ui);
    let risk = risk_color(ui);
    let muted = muted_color(ui);

    let acf_h = (ui.available_height() * 0.42).clamp(190.0, 480.0);
    ui.label(RichText::new("Autocorrelation (ACF)").strong());
    Plot::new("ts_acf_plot")
        .legend(egui_plot::Legend::default())
        .height(acf_h)
        .show(ui, |plot_ui| {
            let bars: Vec<Bar> = ac
                .iter()
                .enumerate()
                .map(|(i, &v)| Bar::new(i as f64, v).fill(accent))
                .collect();
            plot_ui.bar_chart(BarChart::new(bars));
            let upper: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, bounds]).collect();
            let lower: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, -bounds]).collect();
            let zero: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, 0.0]).collect();
            plot_ui.line(Line::new(upper).name("+95% bound").color(risk).width(1.0_f32));
            plot_ui.line(Line::new(lower).name("-95% bound").color(risk).width(1.0_f32));
            plot_ui.line(Line::new(zero).color(muted).width(1.0_f32));
        });

    ui.label(RichText::new("Partial autocorrelation (PACF)").strong());
    Plot::new("ts_pacf_plot")
        .legend(egui_plot::Legend::default())
        .height(acf_h)
        .show(ui, |plot_ui| {
            let bars: Vec<Bar> = pc
                .iter()
                .enumerate()
                .map(|(i, &v)| Bar::new(i as f64, v).fill(Color32::from_rgb(0x4f, 0x6f, 0x9e)))
                .collect();
            plot_ui.bar_chart(BarChart::new(bars));
            let upper: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, bounds]).collect();
            let lower: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, -bounds]).collect();
            let zero: Vec<[f64; 2]> = (0..=max_lag).map(|i| [i as f64, 0.0]).collect();
            plot_ui.line(Line::new(upper).name("+95% bound").color(risk).width(1.0_f32));
            plot_ui.line(Line::new(lower).name("-95% bound").color(risk).width(1.0_f32));
            plot_ui.line(Line::new(zero).color(muted).width(1.0_f32));
        });

    ui.weak(format!(
        "Bartlett bounds +/-{:.3} = +/-1.96/sqrt(n), n={}",
        bounds,
        series.len()
    ));
}

fn render_spectral(ui: &mut Ui, state: &mut TimeSeriesPanel) {
    let series = state.active_series();
    ui.horizontal(|ui| {
        series_dropdown(ui, state);
        ui.label("Sample rate:");
        ui.add(egui::DragValue::new(&mut state.sample_rate).range(1.0..=1000.0).speed(1.0).suffix(" Hz"));
    });
    ui.horizontal(|ui| {
        egui::ComboBox::from_label("Window")
            .selected_text(state.window.label())
            .show_ui(ui, |ui| {
                for w in WindowKind::ALL {
                    if ui.selectable_label(state.window == w, w.label()).clicked() {
                        state.window = w;
                    }
                }
            });
        ui.label(format!("cutoff {:.2} Hz", state.lowpass_cutoff));
    });

    if series.len() < 8 {
        ui.weak("Need at least 8 samples.");
        return;
    }

    let segment = (series.len() / 4).max(16).min(128);
    let spec = spectral_summary(&series, state.sample_rate, state.window, segment);

    let spec_h = (ui.available_height() * 0.40).clamp(190.0, 460.0);
    ui.label(RichText::new("Welch PSD (dB)").strong());
    let psd_accent = accent_color(ui);
    let psd_risk = risk_color(ui);
    Plot::new("ts_psd_plot")
        .legend(egui_plot::Legend::default())
        .height(spec_h)
        .show(ui, |plot_ui| {
            let pts: Vec<[f64; 2]> = spec
                .freqs
                .iter()
                .zip(spec.psd_db.iter())
                .map(|(&f, &d)| [f, d])
                .collect();
            plot_ui.line(Line::new(pts).name("Welch PSD").color(psd_accent).width(1.5_f32));
            if !spec.freqs.is_empty() {
                let pk = vec![[spec.peak_hz, spec.peak_db]];
                plot_ui.points(
                    Points::new(pk).name("peak").color(psd_risk).radius(4.0_f32),
                );
            }
        });
    ui.label(format!(
        "Dominant peak: {:.2} Hz ({:.1} dB) | signal power {:.2}",
        spec.peak_hz, spec.peak_db, spec.signal_power
    ));
    ui.label(format!("THD: {:.1}% | SNR: {:.1} dB", spec.thd_pct, spec.snr_db));

    ui.separator();
    ui.label(RichText::new("Butterworth lowpass (zero-phase)").strong());
    let max_cut = (state.sample_rate / 2.0).max(0.5);
    ui.add(
        egui::Slider::new(&mut state.lowpass_cutoff, 0.5..=max_cut)
            .text("cutoff Hz"),
    );
    let lowpass = butterworth_lowpass(&series, state.sample_rate, state.lowpass_cutoff, 2);

    let filt_accent = accent_color(ui);
    let filt_muted = muted_color(ui);
    Plot::new("ts_filter_plot")
        .legend(egui_plot::Legend::default())
        .height(spec_h)
        .show(ui, |plot_ui| {
            if state.show_raw {
                let pts: Vec<[f64; 2]> = series
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [i as f64, v])
                    .collect();
                plot_ui.line(Line::new(pts).name("raw").color(filt_muted).width(1.5_f32));
            }
            if state.show_filtered {
                let pts: Vec<[f64; 2]> = lowpass
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| [i as f64, v])
                    .collect();
                plot_ui.line(Line::new(pts).name("filtered").color(filt_accent).width(2.5_f32));
            }
        });
    ui.weak(format!(
        "Order 2, zero-phase (symmetric frequency response), cutoff {:.2} Hz (Nyquist {:.2} Hz)",
        state.lowpass_cutoff,
        state.sample_rate / 2.0
    ));
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> egui::Vec2 {
        egui::vec2(1000.0, 1200.0)
    }

    fn frame(ctx: &egui::Context, state: &mut TimeSeriesPanel, tick: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    #[test]
    fn demo_signal_is_deterministic_and_seasonal() {
        let a = demo_signal(12, 96);
        let b = demo_signal(12, 96);
        assert_eq!(a.len(), 96);
        assert_eq!(a, b);
        let m = a.iter().sum::<f64>() / a.len() as f64;
        assert!(m > 5.0 && m < 25.0);
    }

    #[test]
    fn acf_starts_at_one_and_bounds_are_tight() {
        let sig = demo_signal(12, 96);
        let ac = acf(&sig, 10);
        assert_eq!(ac.len(), 11);
        assert!((ac[0] - 1.0).abs() < 1e-9);
        let pc = pacf(&sig, 10);
        assert_eq!(pc.len(), 11);
        assert!((pc[0] - 1.0).abs() < 1e-9);
        for v in pc.iter().skip(1) {
            assert!(v.abs() <= 2.5, "pacf out of range: {v}");
        }
    }

    #[test]
    fn holt_winters_produces_fan_with_growing_width() {
        let sig = demo_signal(12, 96);
        let r = holt_winters_fit(&sig, 12, 12);
        assert_eq!(r.forecast.len(), 12);
        assert_eq!(r.lower.len(), 12);
        assert_eq!(r.upper.len(), 12);
        assert!(r.residual_sd.is_finite());
        let w_last = r.upper[11] - r.lower[11];
        let w_first = r.upper[0] - r.lower[0];
        assert!(w_last >= w_first);
    }

    #[test]
    fn arima_11_produces_finite_forecast() {
        let sig = demo_signal(12, 96);
        let r = arima_11_fit(&sig, 8);
        assert_eq!(r.forecast.len(), 8);
        for v in &r.forecast {
            assert!(v.is_finite());
        }
        for v in &r.lower {
            assert!(v.is_finite());
        }
    }

    #[test]
    fn ljung_box_and_adf_run_on_demo() {
        let sig = demo_signal(12, 96);
        let r = holt_winters_fit(&sig, 12, 12);
        let resid = residuals_of(&sig, &r);
        let (q, df, _reject) = ljung_box(&resid, 10);
        assert!(q.is_finite());
        assert!(df > 0);
        let (t, _) = adf_test(&sig);
        assert!(t.is_finite());
    }

    #[test]
    fn welch_psd_returns_db_bins_with_peak() {
        let sig = demo_signal(12, 96);
        let out = spectral_summary(&sig, 100.0, WindowKind::Hann, 32);
        assert!(!out.freqs.is_empty());
        assert_eq!(out.freqs.len(), out.psd_db.len());
        assert!(out.peak_hz >= 0.0);
        assert!(out.peak_db.is_finite());
    }

    #[test]
    fn butterworth_lowpass_reduces_high_frequency_energy() {
        let n = 64;
        let fs = 64.0;
        let mut sig = Vec::with_capacity(n);
        for i in 0..n {
            sig.push((2.0 * PI * 4.0 * i as f64 / fs).sin() + 0.5 * (2.0 * PI * 12.0 * i as f64 / fs).sin());
        }
        let filtered = butterworth_lowpass(&sig, fs, 5.0, 2);
        assert_eq!(filtered.len(), n);
        let raw_var = sig.iter().map(|v| v * v).sum::<f64>() / n as f64;
        let fil_var = filtered.iter().map(|v| v * v).sum::<f64>() / n as f64;
        assert!(fil_var < raw_var, "filter should reduce energy");
    }

    #[test]
    fn headless_render_forecast_tab() {
        let ctx = egui::Context::default();
        let mut state = TimeSeriesPanel::new();
        state.tab = TimeSeriesTab::Forecast;
        frame(&ctx, &mut state, 0.0);
        assert!(state.ljung_box_q >= 0.0);
        assert!(state.adf_stat.is_finite());
    }

    #[test]
    fn headless_render_acf_pacf_tab() {
        let ctx = egui::Context::default();
        let mut state = TimeSeriesPanel::new();
        state.tab = TimeSeriesTab::AcfPacf;
        frame(&ctx, &mut state, 0.0);
        frame(&ctx, &mut state, 0.01);
    }

    #[test]
    fn headless_render_spectral_tab() {
        let ctx = egui::Context::default();
        let mut state = TimeSeriesPanel::new();
        state.tab = TimeSeriesTab::Spectral;
        frame(&ctx, &mut state, 0.0);
        assert!(state.sample_rate > 0.0);
    }

    #[test]
    fn dataset_series_switching_works() {
        let mut state = TimeSeriesPanel::new();
        let series = vec![
            ("a".to_string(), (0..50).map(|i| (i as f64 * 0.3).sin()).collect::<Vec<f64>>()),
            ("b".to_string(), (0..50).map(|i| (i as f64 * 0.7 + 1.0).sin()).collect::<Vec<f64>>()),
        ];
        state.set_dataset_series(series);
        assert_eq!(state.series_count(), 3);
        state.set_selector_value(2);
        assert_eq!(state.active_series().len(), 50);
        state.set_selector_value(0);
        assert_eq!(state.active_series().len(), 96); // demo
    }
    #[test]
    fn load_table_series_loads_active_column() {
        let mut state = TimeSeriesPanel::new();
        let values: Vec<f64> = (0..40).map(|i| (i as f64 * 0.25).sin()).collect();
        assert!(state.load_table_series("my_col", &values));
        assert_eq!(state.series_count(), 2);
        assert_eq!(state.selected_series, 1);
        assert_eq!(state.active_series(), values);
        // Re-loading the same column replaces, not duplicates.
        let updated: Vec<f64> = (0..40).map(|i| (i as f64 * 0.5 + 1.0).sin()).collect();
        assert!(state.load_table_series("my_col", &updated));
        assert_eq!(state.series_count(), 2);
        assert_eq!(state.selected_series, 1);
        assert_eq!(state.active_series(), updated);
        // Invalid loads are rejected.
        assert!(!state.load_table_series("bad", &[1.0, 2.0]));
        assert!(!state.load_table_series("bad", &(0..20).map(|_| f64::NAN).collect::<Vec<f64>>()));
    }

    #[test]
    fn show_with_table_renders_source_bar_and_panel() {
        let ctx = egui::Context::default();
        let mut state = TimeSeriesPanel::new();
        let cols = vec![
            ("seriesA".to_string(), (0..60).map(|i| (i as f64 * 0.2).sin()).collect::<Vec<f64>>()),
            ("seriesB".to_string(), (0..60).map(|i| (i as f64 * 0.4 + 1.0).cos()).collect::<Vec<f64>>()),
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(0.0),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show_with_table(ui, &mut state, &cols));
        });
        assert_eq!(state.selected_series, 0);
        assert_eq!(state.active_series().len(), 96);
    }
}
