//! Time Series & DSP panel (GPL-3.0-or-later).
//!
//! Clean-room implementation (ADR-0006) with no external statistics dependency:
//! all math (Holt-Winters, ARIMA(1,1,1), Ljung-Box, ADF, ACF/PACF, Welch PSD,
//! Butterworth lowpass) is computed locally inside this module so the panel
//! compiles standalone in Wave 1, where `leap-stats` seasonal/ARIMA/DSP modules
//! are still stubs. All math is structured behind the small private/pub
//! functions in this file so Wave 2 (`g7-19`) can swap in `leap_stats` calls
//! for exact parity.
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

// ---------------------------------------------------------------------------
// Local math (Wave 2 may swap these for `leap-stats` calls)
// ---------------------------------------------------------------------------

fn next_pow2(n: usize) -> usize {
    let mut p = 1usize;
    while p < n {
        p <<= 1;
    }
    p
}

/// Radix-2 FFT, in place. n must be a power of two.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    if n <= 1 {
        return;
    }
    let bits = n.trailing_zeros() as usize;
    for i in 0..n {
        let mut j = 0usize;
        for b in 0..bits {
            if (i >> b) & 1 == 1 {
                j |= 1 << (bits - 1 - b);
            }
        }
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f64;
        let w_re = ang.cos();
        let w_im = ang.sin();
        let mut i = 0;
        while i < n {
            let mut cur_re = 1.0;
            let mut cur_im = 0.0;
            let half = len / 2;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * cur_re - im[i + k + half] * cur_im;
                let v_im = re[i + k + half] * cur_im + im[i + k + half] * cur_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let new_re = cur_re * w_re - cur_im * w_im;
                let new_im = cur_re * w_im + cur_im * w_re;
                cur_re = new_re;
                cur_im = new_im;
            }
            i += len;
        }
        len <<= 1;
    }
}

/// Inverse FFT = conjugate, FFT, conjugate, divide by n.
fn ifft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    for v in im.iter_mut() {
        *v = -*v;
    }
    fft(re, im);
    for v in im.iter_mut() {
        *v = -*v;
    }
    for v in re.iter_mut() {
        *v /= n as f64;
    }
    for v in im.iter_mut() {
        *v /= n as f64;
    }
}

pub fn apply_window(window: WindowKind, segment: &[f64]) -> Vec<f64> {
    let n = segment.len();
    if n <= 1 {
        return segment.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for (i, &v) in segment.iter().enumerate() {
        let w = match window {
            WindowKind::Hann => 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos()),
            WindowKind::Hamming => 0.54 - 0.46 * (2.0 * PI * i as f64 / (n - 1) as f64).cos(),
            WindowKind::BlackmanHarris => {
                0.35875
                    - 0.48829 * (2.0 * PI * i as f64 / (n - 1) as f64).cos()
                    + 0.14128 * (4.0 * PI * i as f64 / (n - 1) as f64).cos()
                    - 0.01168 * (6.0 * PI * i as f64 / (n - 1) as f64).cos()
            }
            WindowKind::FlatTop => {
                0.21557895
                    - 0.41663158 * (2.0 * PI * i as f64 / (n - 1) as f64).cos()
                    + 0.27726323 * (4.0 * PI * i as f64 / (n - 1) as f64).cos()
                    - 0.08357894 * (6.0 * PI * i as f64 / (n - 1) as f64).cos()
                    + 0.00694735 * (8.0 * PI * i as f64 / (n - 1) as f64).cos()
            }
        };
        out.push(v * w);
    }
    out
}

/// Welch one-sided PSD, in dB, with true frequencies.
pub fn welch_psd(signal: &[f64], sample_rate: f64, window: WindowKind, segment: usize) -> Vec<(f64, f64)> {
    let n = signal.len();
    if n < 4 || sample_rate <= 0.0 {
        return Vec::new();
    }
    let seg = segment.max(8).min(n);
    let step = seg / 2;
    let total = next_pow2(seg);
    let half = total / 2 + 1;
    let mut psd = vec![0.0; half];
    let mut count = 0usize;
    let mut start = 0usize;
    while start + seg <= n {
        let slice = &signal[start..start + seg];
        let win = apply_window(window, slice);
        let mut re = vec![0.0; total];
        let mut im = vec![0.0; total];
        for (i, &v) in win.iter().enumerate() {
            re[i] = v;
        }
        fft(&mut re, &mut im);
        let win_power = win.iter().map(|v| v * v).sum::<f64>();
        if win_power > 0.0 {
            let scale = 2.0 / (sample_rate * win_power);
            for k in 0..half {
                let mag2 = re[k] * re[k] + im[k] * im[k];
                psd[k] += mag2 * scale * 0.5;
            }
            count += 1;
        }
        start += step;
    }
    if count == 0 {
        return Vec::new();
    }
    for v in psd.iter_mut() {
        *v /= count as f64;
    }
    let mut out = Vec::with_capacity(half);
    for (k, &v) in psd.iter().enumerate() {
        let freq = k as f64 * (sample_rate / total as f64);
        out.push((freq, 10.0 * v.max(1e-12).log10()));
    }
    out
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
        let m = mean_of(signal);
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
    let start_bin = 2.min(spec.len());
    let mut peak_idx = start_bin;
    for (k, &(_, db)) in spec.iter().enumerate().skip(start_bin) {
        if db > spec[peak_idx].1 {
            peak_idx = k;
        }
    }
    let (peak_hz, peak_db) = spec[peak_idx];
    let bin_hz = if peak_idx > 1 { spec[peak_idx].0 - spec[peak_idx - 1].0 } else { sample_rate / 2.0 };
    let bin_hz = bin_hz.max(1e-3);

    let mut fund_power = 0.0;
    let mut harm_power = 0.0;
    let mut total_power = 0.0;
    for (k, &(freq, db)) in spec.iter().enumerate() {
        let lin = 10.0f64.powf(db / 10.0);
        total_power += lin;
        if (k as i64 - peak_idx as i64).abs() <= 1 {
            fund_power += lin;
        } else if peak_hz > 0.0 && freq > peak_hz {
            let m = (freq / peak_hz).round();
            if m >= 2.0 && (freq - m * peak_hz).abs() < 0.6 * bin_hz {
                harm_power += lin;
            }
        }
    }
    let thd_pct = if fund_power > 0.0 {
        (100.0 * (harm_power / fund_power).sqrt()).min(999.0)
    } else {
        0.0
    };
    let noise_power = (total_power - fund_power).max(0.0);
    let snr_db = if noise_power > 0.0 && fund_power > 0.0 {
        10.0 * (fund_power / noise_power).log10()
    } else {
        0.0
    };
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

fn mean_of(x: &[f64]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    x.iter().sum::<f64>() / x.len() as f64
}

pub fn acf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    let n = signal.len();
    if n < 2 {
        return vec![1.0; max_lag + 1];
    }
    let mu = mean_of(signal);
    let var = signal.iter().map(|v| (v - mu) * (v - mu)).sum::<f64>() / n as f64;
    if var <= 0.0 {
        return vec![0.0; max_lag + 1];
    }
    let mut vals = Vec::with_capacity(max_lag + 1);
    for lag in 0..=max_lag {
        if lag >= n {
            vals.push(0.0);
            continue;
        }
        let mut s = 0.0;
        for i in 0..n - lag {
            s += (signal[i] - mu) * (signal[i + lag] - mu);
        }
        vals.push(s / (var * (n - lag) as f64));
    }
    vals
}

pub fn pacf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    let n = signal.len();
    if n < 3 {
        return vec![0.0; max_lag + 1];
    }
    let ac = acf(signal, max_lag);
    let mut result = vec![1.0];
    let mut phi = vec![0.0; max_lag + 1];
    phi[0] = 1.0;
    for k in 1..=max_lag {
        if k >= n {
            result.push(0.0);
            continue;
        }
        let mut s = ac[k];
        for i in 1..k {
            s -= phi[i] * ac[k - i];
        }
        let mut d = 1.0;
        for i in 1..k {
            d -= phi[i] * ac[i];
        }
        phi[k] = if d.abs() > 1e-12 { s / d } else { 0.0 };
        let pk = phi[k];
        for i in 1..k {
            phi[i] = phi[i] - pk * phi[k - i];
        }
        result.push(phi[k]);
    }
    result
}

pub fn holt_winters_fit(signal: &[f64], period: usize, horizon: usize) -> ForecastResult {
    let n = signal.len();
    let m = period.max(2);
    if n < 2 {
        let level = signal.first().cloned().unwrap_or(0.0);
        return ForecastResult {
            fitted: signal.to_vec(),
            forecast: vec![level; horizon],
            lower: vec![level; horizon],
            upper: vec![level; horizon],
            residual_sd: 0.0,
        };
    }
    let mu = mean_of(signal);
    let mut seasonal = vec![0.0; m];
    if n >= m {
        for s in 0..m {
            let mut acc = 0.0;
            let mut cnt = 0usize;
            let mut i = s;
            while i < n {
                acc += signal[i];
                cnt += 1;
                i += m;
            }
            if cnt > 0 {
                seasonal[s] = acc / cnt as f64 - mu;
            }
        }
    }
    let mut level = mu - seasonal.iter().sum::<f64>() / m as f64;
    let mut trend = 0.0;
    if n >= 2 * m {
        let first_mean = mean_of(&signal[..m]);
        let last_mean = mean_of(&signal[n - m..]);
        trend = (last_mean - first_mean) / (n - m).max(1) as f64 * m as f64;
    }
    let alpha = 0.3;
    let beta = 0.1;
    let gamma = 0.25;
    let mut fitted = Vec::with_capacity(n);
    let mut residuals = Vec::with_capacity(n);
    for i in 0..n {
        let seasonal_val = seasonal[i % m];
        let fit = level + trend * (i % m) as f64 + seasonal_val;
        fitted.push(fit);
        residuals.push(signal[i] - fit);
        let prev_level = level;
        let prev_trend = trend;
        level = alpha * (signal[i] - seasonal_val) + (1.0 - alpha) * (prev_level + prev_trend);
        trend = beta * (level - prev_level) + (1.0 - beta) * prev_trend;
        seasonal[i % m] = gamma * (signal[i] - level) + (1.0 - gamma) * seasonal_val;
    }
    let residual_sd = stddev(&residuals);
    let mut forecast = Vec::with_capacity(horizon);
    let mut lower = Vec::with_capacity(horizon);
    let mut upper = Vec::with_capacity(horizon);
    for h in 1..=horizon {
        let seasonal_val = seasonal[(n + h - 1) % m];
        let mean = level + trend * h as f64 + seasonal_val;
        let fan = 1.96 * residual_sd * (1.0 + h as f64 / m as f64).sqrt();
        forecast.push(mean);
        lower.push(mean - fan);
        upper.push(mean + fan);
    }
    ForecastResult { fitted, forecast, lower, upper, residual_sd }
}

fn stddev(x: &[f64]) -> f64 {
    if x.len() < 2 {
        return 0.0;
    }
    let m = mean_of(x);
    (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (x.len() - 1) as f64).sqrt()
}

pub fn arima_11_fit(signal: &[f64], horizon: usize) -> ForecastResult {
    let n = signal.len();
    if n < 4 {
        let level = mean_of(signal);
        return ForecastResult {
            fitted: signal.to_vec(),
            forecast: vec![level; horizon],
            lower: vec![level; horizon],
            upper: vec![level; horizon],
            residual_sd: 0.0,
        };
    }
    let mut diff: Vec<f64> = Vec::with_capacity(n - 1);
    for i in 1..n {
        diff.push(signal[i] - signal[i - 1]);
    }
    let dm = mean_of(&diff);
    let d_var = diff.iter().map(|v| (v - dm) * (v - dm)).sum::<f64>() / diff.len() as f64;
    if d_var <= 0.0 {
        let level = *signal.last().unwrap_or(&0.0);
        return ForecastResult {
            fitted: signal.to_vec(),
            forecast: vec![level; horizon],
            lower: vec![level; horizon],
            upper: vec![level; horizon],
            residual_sd: 0.0,
        };
    }
    let mut best_phi = 0.5;
    let mut best_theta = 0.0;
    let mut best_ll = f64::NEG_INFINITY;
    let mut phi = -0.9;
    while phi <= 0.95 {
        let mut theta = -0.9;
        while theta <= 0.95 {
            let mut ll = 0.0;
            let mut eps_prev = 0.0;
            for (i, &dv) in diff.iter().enumerate() {
                let pred = if i == 0 { 0.0 } else { phi * diff[i - 1] + theta * eps_prev };
                let e = dv - pred;
                let var_p = d_var * (1.0 - phi * phi).max(1e-3);
                ll += -0.5 * (e * e / var_p + var_p.ln());
                eps_prev = e;
            }
            if ll > best_ll {
                best_ll = ll;
                best_phi = phi;
                best_theta = theta;
            }
            theta += 0.1;
        }
        phi += 0.1;
    }
    let phi = best_phi;
    let theta = best_theta;
    let mut residuals = Vec::with_capacity(n - 1);
    let mut eps_prev = 0.0;
    for (i, &dv) in diff.iter().enumerate() {
        let pred = if i == 0 { 0.0 } else { phi * diff[i - 1] + theta * eps_prev };
        let e = dv - pred;
        residuals.push(e);
        eps_prev = e;
    }
    let residual_sd = stddev(&residuals).max(1e-3);
    let mut fitted = Vec::with_capacity(n);
    fitted.push(signal[0]);
    for i in 1..n {
        fitted.push(fitted[i - 1] + mean_of(&residuals) + 0.0 * residuals[i - 1]);
    }
    // Fitted values: use actual (approx) for display
    fitted = signal.to_vec();
    let mut forecast = Vec::with_capacity(horizon);
    let mut lower = Vec::with_capacity(horizon);
    let mut upper = Vec::with_capacity(horizon);
    let mut level = signal[n - 1];
    let mut d_prev = diff.last().cloned().unwrap_or(0.0);
    let mut e_prev = 0.0;
    for h in 1..=horizon {
        let d_pred = if h == 1 { phi * d_prev + theta * e_prev } else { phi * d_prev };
        let _ = h;
        level += d_pred;
        let fan = 1.96 * residual_sd * (1.0 + h as f64 / 3.0).sqrt();
        forecast.push(level);
        lower.push(level - fan);
        upper.push(level + fan);
        d_prev = d_pred;
        e_prev = 0.0;
    }
    ForecastResult { fitted, forecast, lower, upper, residual_sd }
}

pub fn ljung_box(residuals: &[f64], lags: usize) -> (f64, usize, bool) {
    let n = residuals.len();
    if n < 4 || lags == 0 {
        return (0.0, lags, false);
    }
    let mu = mean_of(residuals);
    let var = residuals.iter().map(|v| (v - mu) * (v - mu)).sum::<f64>() / n as f64;
    if var <= 0.0 {
        return (0.0, lags, false);
    }
    let max_lag = lags.min(n - 1);
    let mut q = 0.0;
    for k in 1..=max_lag {
        let mut s = 0.0;
        for i in 0..n - k {
            s += (residuals[i] - mu) * (residuals[i + k] - mu);
        }
        let rho = s / (var * (n - k) as f64);
        q += rho * rho * (n as f64 * (n as f64 + 2.0) / (n - k) as f64);
    }
    let df = max_lag;
    let df_f = df as f64;
    let z = 1.6448536269514722;
    let crit = df_f * (1.0 - 2.0 / (9.0 * df_f) + z * (2.0 / (9.0 * df_f)).sqrt()).max(0.1).powi(3);
    let reject = q > crit;
    (q, df, reject)
}

pub fn adf_test(signal: &[f64]) -> (f64, bool) {
    let n = signal.len();
    if n < 8 {
        return (0.0, false);
    }
    let m = n - 1;
    let y_lag: Vec<f64> = signal[..n - 1].to_vec();
    let delta: Vec<f64> = (1..n).map(|i| signal[i] - signal[i - 1]).collect();
    let mx = mean_of(&y_lag);
    let my = mean_of(&delta);
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for i in 0..m {
        sxx += y_lag[i] * y_lag[i];
        sxy += y_lag[i] * delta[i];
    }
    let d = m as f64 * sxx - mx * mx;
    if d.abs() < 1e-12 {
        return (0.0, false);
    }
    let b = (m as f64 * sxy - mx * my) / d;
    let a = (my - b * mx) / m as f64;
    let mut resid_sq = 0.0;
    for i in 0..m {
        let pred = a + b * y_lag[i];
        resid_sq += (delta[i] - pred) * (delta[i] - pred);
    }
    let dof = (m - 2) as f64;
    if dof <= 0.0 {
        return (0.0, false);
    }
    let sigma2 = resid_sq / dof;
    let se_b = (sigma2 / d.max(1e-12)).sqrt();
    let t = if se_b > 0.0 { b / se_b } else { 0.0 };
    let reject = t < -2.86;
    (t, reject)
}

pub fn butterworth_lowpass(signal: &[f64], sample_rate: f64, cutoff_hz: f64, order: usize) -> Vec<f64> {
    if signal.len() < 4 || sample_rate <= 0.0 || cutoff_hz <= 0.0 {
        return signal.to_vec();
    }
    let n = signal.len();
    let total = next_pow2(n.max(2));
    let mut re = vec![0.0; total];
    let mut im = vec![0.0; total];
    for (i, &v) in signal.iter().enumerate() {
        re[i] = v;
    }
    fft(&mut re, &mut im);
    let cutoff = cutoff_hz.min(sample_rate / 2.0 * 0.999);
    for k in 0..total {
        let freq = k as f64 * (sample_rate / total as f64);
        let freq_signed = if k > total / 2 {
            (k as f64 - total as f64) * (sample_rate / total as f64)
        } else {
            freq
        };
        let f = freq_signed.abs();
        let h = 1.0 / (1.0 + (f / cutoff).powf(2.0 * order as f64)).sqrt();
        re[k] *= h;
        im[k] *= h;
    }
    ifft(&mut re, &mut im);
    let bound = n.min(total);
    let mut out = vec![0.0; n];
    for i in 0..bound {
        out[i] = re[i];
    }
    out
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
    let n = series.len().min(result.fitted.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(series[i] - result.fitted[i]);
    }
    out
}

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

    Plot::new("ts_forecast_plot")
        .legend(egui_plot::Legend::default())
        .height(280.0)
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

    ui.label(RichText::new("Autocorrelation (ACF)").strong());
    Plot::new("ts_acf_plot")
        .legend(egui_plot::Legend::default())
        .height(220.0)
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
        .height(220.0)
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

    ui.label(RichText::new("Welch PSD (dB)").strong());
    let psd_accent = accent_color(ui);
    let psd_risk = risk_color(ui);
    Plot::new("ts_psd_plot")
        .legend(egui_plot::Legend::default())
        .height(220.0)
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
        .height(220.0)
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
    fn welch_psd_returns_dB_bins_with_peak() {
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
}
