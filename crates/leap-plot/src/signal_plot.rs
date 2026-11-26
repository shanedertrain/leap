//! Time Series & DSP SVG renderers (GPL-3.0-or-later).
//!
//! Four deterministic Plotters-based renderers built on shared helpers:
//!
//! * `render_forecast_svg`: historical line + dashed forecast continuation
//!   with shaded 80% / 95% prediction fan bands.
//! * `render_correlogram_svg`: vertical lollipop bars for ACF/PACF lags with
//!   dashed Bartlett 95% significance bounds.
//! * `render_psd_svg`: Welch PSD (dB vs Hz) with labeled dominant peak markers
//!   (plus `welch_psd_db`, the deterministic Welch estimator behind it).
//! * `render_spectrogram_svg`: 2-D time-frequency STFT heatmap with a color
//!   scale bar (plus `stft_spectrogram`, the deterministic STFT estimator).
//!
//! Output is byte-for-byte deterministic for identical inputs: no timestamps,
//! no randomness, no external state. All text drawn through plotters is
//! XML-escaped by the backend; numbers are formatted with fixed precision.

use plotters::chart::ChartBuilder;
use plotters::element::{Circle, Polygon, Text};
use plotters::prelude::*;
use plotters::series::{DashedLineSeries, LineSeries, PointSeries};
use plotters::style::{FontStyle, RGBColor};

use crate::svg::{SvgError, SvgOptions};

// Styling — fixed so output is byte-identical across runs and machines.
const HIST_COLOR: RGBColor = RGBColor(0x22, 0x44, 0x88); // steel blue historical
const FORECAST_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22); // near-black dashed
const BAND80_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue 80%
const BAND95_COLOR: RGBColor = RGBColor(0x9b, 0xb6, 0xd6); // light steel-blue 95%
const LOLLIPOP_COLOR: RGBColor = RGBColor(0x33, 0x66, 0xbb); // blue
const BOUND_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red dashed
const PEAK_COLOR: RGBColor = RGBColor(0xcc, 0x44, 0x22); // orange markers
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);
const TEXT_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);

fn backend_err<E: std::fmt::Display>(e: E) -> SvgError {
    SvgError::Backend(e.to_string())
}

fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    text.chars().count() as f32 * font_size * 0.62
}

/// Round f32 plot coords to the i32 coordinate space of the root drawing area.
fn i32pt(x: f32, y: f32) -> (i32, i32) {
    (x.round() as i32, y.round() as i32)
}

fn finite_copy(values: &[f64], name: &str) -> Result<Vec<f64>, SvgError> {
    let mut out = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        if !v.is_finite() {
            return Err(SvgError::InvalidSpec(format!("{name}: non-finite value at index {i}")));
        }
        out.push(*v);
    }
    Ok(out)
}

fn finite_history(history: &[(f64, f64)], name: &str) -> Result<Vec<(f64, f64)>, SvgError> {
    let mut out = Vec::with_capacity(history.len());
    for (i, &(x, y)) in history.iter().enumerate() {
        if !x.is_finite() || !y.is_finite() {
            return Err(SvgError::InvalidSpec(format!("{name}: non-finite point at index {i}")));
        }
        out.push((x, y));
    }
    Ok(out)
}

/// Options shared by the signal/DSP SVG renderers.
#[derive(Debug, Clone)]
pub struct SignalPlotOptions<'a> {
    pub width: u32,
    pub height: u32,
    pub title: Option<&'a str>,
    pub x_label: Option<&'a str>,
    pub y_label: Option<&'a str>,
}

impl<'a> SignalPlotOptions<'a> {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, title: None, x_label: None, y_label: None }
    }
}

impl<'a> Default for SignalPlotOptions<'a> {
    fn default() -> Self {
        Self { width: 720, height: 480, title: None, x_label: None, y_label: None }
    }
}

// ---------------------------------------------------------------------------
// 1. Forecast fan chart
// ---------------------------------------------------------------------------

/// One forecast step: median with 80% and 95% prediction band limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForecastBand {
    pub t: f64,
    pub median: f64,
    pub lo80: f64,
    pub hi80: f64,
    pub lo95: f64,
    pub hi95: f64,
}

fn band_polygon(t: &[f64], upper: &[f64], lower: &[f64], anchor: (f64, f64)) -> Vec<(f64, f64)> {
    // Fan starts collapsed at the anchor point (last historical point).
    let mut poly = Vec::new();
    poly.push((anchor.0, anchor.1));
    for (i, &ti) in t.iter().enumerate() {
        poly.push((ti, upper[i]));
    }
    for i in (0..t.len()).rev() {
        poly.push((t[i], lower[i]));
    }
    poly.push((anchor.0, anchor.1));
    poly
}

/// Render a forecast fan chart: historical solid line, dashed forecast
/// continuation, shaded 95% and 80% prediction bands. Returns an error if
/// inputs are empty or non-finite.
pub fn render_forecast_svg(
    history: &[(f64, f64)],
    forecast: &[ForecastBand],
    options: &SignalPlotOptions<'_>,
) -> Result<String, SvgError> {
    let hist = finite_history(history, "history")?;
    if hist.is_empty() {
        return Err(SvgError::EmptyData);
    }
    if forecast.is_empty() {
        return Err(SvgError::EmptyData);
    }
    let mut forecast_v: Vec<ForecastBand> = Vec::with_capacity(forecast.len());
    for (i, b) in forecast.iter().enumerate() {
        if !b.t.is_finite() || !b.median.is_finite()
            || !b.lo80.is_finite() || !b.hi80.is_finite()
            || !b.lo95.is_finite() || !b.hi95.is_finite()
        {
            return Err(SvgError::InvalidSpec(format!("forecast band at index {i}: non-finite")));
        }
        if b.lo95 > b.lo80 || b.hi80 > b.hi95 || b.lo80 > b.hi80 || b.lo95 > b.hi95 {
            return Err(SvgError::InvalidSpec(format!(
                "forecast band at index {i}: band limits out of order"
            )));
        }
        if b.median < b.lo80 || b.median > b.hi80 {
            return Err(SvgError::InvalidSpec(format!(
                "forecast band at index {i}: median outside 80% band"
            )));
        }
        if b.median < b.lo95 || b.median > b.hi95 {
            return Err(SvgError::InvalidSpec(format!(
                "forecast band at index {i}: median outside 95% band"
            )));
        }
        forecast_v.push(*b);
    }
    forecast_v.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
    if !hist.windows(2).all(|w| w[0].0 < w[1].0) {
        return Err(SvgError::InvalidSpec("history must be strictly increasing in x".into()));
    }
    if !forecast_v.windows(2).all(|w| w[0].t < w[1].t) {
        return Err(SvgError::InvalidSpec("forecast times must be strictly increasing".into()));
    }

    let mut x_min = hist[0].0;
    let mut x_max = forecast_v.last().unwrap().t;
    for p in &hist { x_min = x_min.min(p.0); x_max = x_max.max(p.0); }
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &(_, y) in &hist { y_min = y_min.min(y); y_max = y_max.max(y); }
    for b in &forecast_v {
        y_min = y_min.min(b.lo95);
        y_max = y_max.max(b.hi95);
    }
    if x_min == x_max { x_min -= 0.5; x_max += 0.5; }
    if y_min == y_max { y_min -= 0.5; y_max += 0.5; }
    let y_pad = (y_max - y_min) * 0.05;
    y_min -= y_pad;
    y_max += y_pad;

    let anchor = hist.last().unwrap();
    let title = options.title.unwrap_or("").to_string();
    let x_label = options.x_label.unwrap_or("t").to_string();
    let y_label = options.y_label.unwrap_or("y").to_string();

    let t: Vec<f64> = forecast_v.iter().map(|b| b.t).collect();
    let median: Vec<f64> = forecast_v.iter().map(|b| b.median).collect();
    let lo80: Vec<f64> = forecast_v.iter().map(|b| b.lo80).collect();
    let hi80: Vec<f64> = forecast_v.iter().map(|b| b.hi80).collect();
    let lo95: Vec<f64> = forecast_v.iter().map(|b| b.lo95).collect();
    let hi95: Vec<f64> = forecast_v.iter().map(|b| b.hi95).collect();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(6)
            .y_labels(6)
            .draw()
            .map_err(backend_err)?;

        // 95% fan band first (behind everything), then 80% band.
        let poly95 = band_polygon(&t, &hi95, &lo95, (anchor.0, anchor.1));
        let poly80 = band_polygon(&t, &hi80, &lo80, (anchor.0, anchor.1));
        chart
            .draw_series(std::iter::once(Polygon::new(
                poly95,
                ShapeStyle::from(BAND95_COLOR.mix(0.85)).filled().stroke_width(0),
            )))
            .map_err(backend_err)?;
        chart
            .draw_series(std::iter::once(Polygon::new(
                poly80,
                ShapeStyle::from(BAND80_COLOR.mix(0.70)).filled().stroke_width(0),
            )))
            .map_err(backend_err)?;

        // Historical line (solid).
        let hist_pts: Vec<(f64, f64)> = hist.clone();
        chart
            .draw_series(LineSeries::new(
                hist_pts,
                ShapeStyle::from(HIST_COLOR).stroke_width(2),
            ))
            .map_err(backend_err)?;

        // Forecast continuation (dashed), anchored at last historical point.
        let mut fc_pts = vec![(anchor.0, anchor.1)];
        for (i, b) in forecast_v.iter().enumerate() {
            fc_pts.push((b.t, median[i]));
        }
        chart
            .draw_series(DashedLineSeries::new(
                fc_pts,
                6,
                4,
                ShapeStyle::from(FORECAST_COLOR).stroke_width(2),
            ))
            .map_err(backend_err)?;
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 2. Correlogram (ACF / PACF)
// ---------------------------------------------------------------------------

/// Compute the Bartlett 95% significance bound for the entry at `k_idx`.
///
/// `lags[i]` is the lag of `values[i]`; the sum of squares runs over every
/// entry whose lag is in `[1, lags[k_idx]]` (i.e. lag 0 is excluded by design).
/// Uses var(rho_k) ~ (1/n) (1 + 2 * sum_{j=1..k} rho_j^2), so the requested lag
/// does not need to start at 0.
pub fn bartlett_bound(lags: &[usize], values: &[f64], k_idx: usize, n: usize) -> f64 {
    if n < 2 || k_idx >= lags.len() || k_idx >= values.len() {
        return 1.96;
    }
    let k = lags[k_idx];
    let mut sum_sq = 0.0;
    for j in 0..=k_idx {
        if lags[j] >= 1 && lags[j] <= k {
            sum_sq += values[j] * values[j];
        }
    }
    let var = 1.0 / n as f64 + (2.0 * sum_sq) / n as f64;
    1.96 * var.sqrt()
}

/// Render an ACF/PACF correlogram: vertical lollipops at `lags` with dashed
/// +/- Bartlett 95% significance bounds. `n` is the sample size used for the
/// Bartlett bound.
pub fn render_correlogram_svg(
    lags: &[usize],
    values: &[f64],
    n: usize,
    options: &SignalPlotOptions<'_>,
) -> Result<String, SvgError> {
    if lags.is_empty() || values.is_empty() {
        return Err(SvgError::EmptyData);
    }
    if lags.len() != values.len() {
        return Err(SvgError::InvalidSpec(
            "lags and values must have equal length".into(),
        ));
    }
    let vals = finite_copy(values, "values")?;
    if !lags.windows(2).all(|w| w[0] < w[1]) {
        return Err(SvgError::InvalidSpec("lags must be strictly increasing".into()));
    }

    let mut y_min = 0.0f64;
    let mut y_max = 0.0f64;
    let mut upper_bounds = Vec::with_capacity(lags.len());
    let mut lower_bounds = Vec::with_capacity(lags.len());
    for (i, &lag) in lags.iter().enumerate() {
        let b = bartlett_bound(lags, &vals, i, n);
        upper_bounds.push((lag as f64, b));
        lower_bounds.push((lag as f64, -b));
        let _ = lag;
        y_min = y_min.min(vals[i]);
        y_max = y_max.max(vals[i]);
        y_min = y_min.min(-b);
        y_max = y_max.max(b);
    }
    if y_min == y_max { y_min -= 0.5; y_max += 0.5; }
    let y_pad = (y_max - y_min) * 0.05;
    y_min -= y_pad;
    y_max += y_pad;

    let x_min = lags[0] as f64;
    let x_max = *lags.last().unwrap() as f64;
    let pad = (x_max - x_min).max(1.0) * 0.08;
    let x_min = x_min - pad;
    let x_max = x_max + pad;

    let title = options.title.unwrap_or("").to_string();
    let x_label = options.x_label.unwrap_or("lag").to_string();
    let y_label = options.y_label.unwrap_or("correlation").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(lags.len().min(12))
            .y_labels(6)
            .draw()
            .map_err(backend_err)?;

        // Zero line.
        let zero = LineSeries::new(
            vec![(x_min, 0.0), (x_max, 0.0)],
            ShapeStyle::from(TEXT_COLOR).stroke_width(1),
        );
        chart.draw_series(zero).map_err(backend_err)?;

        // Bartlett bounds (dashed).
        chart
            .draw_series(DashedLineSeries::new(
                upper_bounds,
                6,
                4,
                ShapeStyle::from(BOUND_COLOR).stroke_width(2),
            ))
            .map_err(backend_err)?;
        chart
            .draw_series(DashedLineSeries::new(
                lower_bounds,
                6,
                4,
                ShapeStyle::from(BOUND_COLOR).stroke_width(2),
            ))
            .map_err(backend_err)?;

        // Lollipops.
        for (i, &lag) in lags.iter().enumerate() {
            let xf = lag as f64;
            let yv = vals[i];
            let lo = yv.min(0.0);
            let hi = yv.max(0.0);
            chart
                .draw_series(LineSeries::new(
                    vec![(xf, lo), (xf, hi)],
                    ShapeStyle::from(LOLLIPOP_COLOR).stroke_width(2),
                ))
                .map_err(backend_err)?;
            chart
                .draw_series(PointSeries::of_element(
                    vec![(xf, yv)],
                    3.0,
                    LOLLIPOP_COLOR.filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 3. Welch PSD
// ---------------------------------------------------------------------------

/// Deterministic Welch PSD estimate (one-sided: interior bins doubled, Hann
/// window, 50% overlap unless `overlap` is given). Returns `(freq_hz, psd_db)`
/// pairs.
pub fn welch_psd_db(
    series: &[f64],
    sample_rate: f64,
    nperseg: usize,
    overlap: Option<usize>,
) -> Result<Vec<(f64, f64)>, SvgError> {
    if !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Err(SvgError::InvalidSpec("sample_rate must be positive".into()));
    }
    if nperseg < 2 {
        return Err(SvgError::InvalidSpec("nperseg must be >= 2".into()));
    }
    let data = finite_copy(series, "series")?;
    if data.len() < nperseg {
        return Err(SvgError::InvalidSpec(
            "series shorter than nperseg".into(),
        ));
    }
    let overlap = overlap.unwrap_or(nperseg / 2);
    if overlap >= nperseg {
        return Err(SvgError::InvalidSpec("overlap must be < nperseg".into()));
    }
    let hop = nperseg - overlap;

    // Hann window.
    let win: Vec<f64> = (0..nperseg)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (nperseg - 1) as f64).cos())
        .collect();
    let win_sum_sq: f64 = win.iter().map(|w| w * w).sum();

    let m = nperseg / 2 + 1;
    let mut acc = vec![0.0; m];
    let mut count = 0usize;

    let mut start = 0usize;
    while start + nperseg <= data.len() {
        let mut re = vec![0.0f64; m];
        let mut im = vec![0.0f64; m];
        for (k, &w) in win.iter().enumerate() {
            let x = data[start + k] * w;
            for j in 0..m {
                let theta = 2.0 * std::f64::consts::PI * j as f64 * k as f64 / nperseg as f64;
                re[j] += x * theta.cos();
                im[j] -= x * theta.sin();
            }
        }
        for j in 0..m {
            let power = re[j] * re[j] + im[j] * im[j];
            let psd = power / (sample_rate * win_sum_sq);
            acc[j] += psd;
        }
        count += 1;
        start += hop;
    }
    if count == 0 {
        return Err(SvgError::InvalidSpec("insufficient data".into()));
    }
    let mut out = Vec::with_capacity(m);
    for (j, &a) in acc.iter().enumerate() {
        let mut psd = a / count as f64;
        // One-sided correction: interior bins (not DC, not Nyquist) represent
        // two two-sided bins, so they are doubled.
        if j > 0 && (j as f64 * 2.0) < (nperseg as f64) {
            psd *= 2.0;
        }
        let db = 10.0 * psd.max(1e-300).log10();
        out.push((j as f64 * sample_rate / nperseg as f64, db));
    }
    Ok(out)
}

/// Render a Welch PSD plot (dB vs Hz) with labeled dominant peak markers.
pub fn render_psd_svg(
    freqs: &[f64],
    psd_db: &[f64],
    options: &SignalPlotOptions<'_>,
) -> Result<String, SvgError> {
    if freqs.is_empty() || psd_db.is_empty() {
        return Err(SvgError::EmptyData);
    }
    if freqs.len() != psd_db.len() {
        return Err(SvgError::InvalidSpec(
            "freqs and psd_db must have equal length".into(),
        ));
    }
    let freqs = finite_copy(freqs, "freqs")?;
    let psd_db = finite_copy(psd_db, "psd_db")?;
    if !freqs.windows(2).all(|w| w[0] < w[1]) {
        return Err(SvgError::InvalidSpec("freqs must be strictly increasing".into()));
    }

    // Dominant peaks: strict local maxima, top 3 by height, ordered by freq.
    let mut peaks: Vec<usize> = Vec::new();
    if psd_db.len() >= 3 {
        for i in 1..psd_db.len() - 1 {
            if psd_db[i] > psd_db[i - 1] && psd_db[i] >= psd_db[i + 1] {
                peaks.push(i);
            }
        }
    }
    peaks.sort_by(|&a, &b| psd_db[b].partial_cmp(&psd_db[a]).unwrap());
    peaks.truncate(3);
    peaks.sort_by(|&a, &b| freqs[a].partial_cmp(&freqs[b]).unwrap());

    let mut x_min = freqs[0];
    let mut x_max = freqs[freqs.len() - 1];
    let mut y_min = psd_db.iter().copied().fold(f64::INFINITY, f64::min);
    let mut y_max = psd_db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if x_min == x_max { x_min -= 0.5; x_max += 0.5; }
    if y_min == y_max { y_min -= 1.0; y_max += 1.0; }
    let y_pad = (y_max - y_min) * 0.08;
    y_min -= y_pad;
    y_max += y_pad;

    let title = options.title.unwrap_or("").to_string();
    let x_label = options.x_label.unwrap_or("frequency (Hz)").to_string();
    let y_label = options.y_label.unwrap_or("PSD (dB)").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(6)
            .y_labels(6)
            .draw()
            .map_err(backend_err)?;

        let line_style = ShapeStyle::from(LOLLIPOP_COLOR).stroke_width(2);
        let pts: Vec<(f64, f64)> = freqs.iter().zip(psd_db.iter()).map(|(&f, &p)| (f, p)).collect();
        chart
            .draw_series(LineSeries::new(pts, line_style))
            .map_err(backend_err)?;

        for &i in &peaks {
            chart
                .draw_series(PointSeries::of_element(
                    vec![(freqs[i], psd_db[i])],
                    4.0,
                    PEAK_COLOR.filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
            let label = format!("{:.1} Hz ({:.1} dB)", freqs[i], psd_db[i]);
            let y_off = psd_db[i] + (y_max - y_min) * 0.05;
            let text = Text::new(
                label.clone(),
                (freqs[i], y_off),
                ("sans-serif", 10, &PEAK_COLOR).into_text_style(&root),
            );
            chart.plotting_area().draw(&text).map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 4. STFT spectrogram
// ---------------------------------------------------------------------------

/// One-sided STFT spectrogram result. `db[frame][bin]` is 10*log10 magnitude.
#[derive(Debug, Clone)]
pub struct Stft {
    /// Frame mid-times in seconds (i*hop + nperseg/2) / sample_rate.
    pub times: Vec<f64>,
    /// One-sided frequency bins in Hz (0 ..= fs/2).
    pub freqs: Vec<f64>,
    /// Intensity in dB; `db[i][j]` = frame i, bin j.
    pub db: Vec<Vec<f64>>,
}

/// Deterministic STFT spectrogram (Hann window, one-sided magnitude spectrum).
pub fn stft_spectrogram(
    series: &[f64],
    sample_rate: f64,
    nperseg: usize,
    hop: usize,
) -> Result<Stft, SvgError> {
    if !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Err(SvgError::InvalidSpec("sample_rate must be positive".into()));
    }
    if nperseg < 4 {
        return Err(SvgError::InvalidSpec("nperseg must be >= 4".into()));
    }
    if hop < 1 {
        return Err(SvgError::InvalidSpec("hop must be >= 1".into()));
    }
    let data = finite_copy(series, "series")?;
    if data.len() < nperseg {
        return Err(SvgError::InvalidSpec("series shorter than nperseg".into()));
    }

    let win: Vec<f64> = (0..nperseg)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (nperseg - 1) as f64).cos())
        .collect();

    let m = nperseg / 2 + 1;
    let mut times = Vec::new();
    let mut db = Vec::new();

    let mut start = 0usize;
    while start + nperseg <= data.len() {
        let mut re = vec![0.0f64; m];
        let mut im = vec![0.0f64; m];
        for (k, &w) in win.iter().enumerate() {
            let x = data[start + k] * w;
            for j in 0..m {
                let theta = 2.0 * std::f64::consts::PI * j as f64 * k as f64 / nperseg as f64;
                re[j] += x * theta.cos();
                im[j] -= x * theta.sin();
            }
        }
        let mut row = Vec::with_capacity(m);
        for j in 0..m {
            let mag = (re[j] * re[j] + im[j] * im[j]).sqrt() / (nperseg as f64);
            row.push(20.0 * mag.max(1e-12).log10());
        }
        db.push(row);
        times.push((start + nperseg / 2) as f64 / sample_rate);
        start += hop;
    }

    let freqs: Vec<f64> = (0..m).map(|j| j as f64 * sample_rate / nperseg as f64).collect();

    Ok(Stft { times, freqs, db })
}

/// Jet-like deterministic colormap: dark blue -> cyan -> yellow -> red.
fn heat_color(t: f64) -> RGBColor {
    let t = t.clamp(0.0, 1.0);
    let r: u8;
    let g: u8;
    let b: u8;
    if t < 0.25 {
        let u = t / 0.25;
        r = 0x00;
        g = (0.87 * u * 255.0) as u8;
        b = (0x66 as f64 + 0x33 as f64 * u) as u8;
    } else if t < 0.5 {
        let u = (t - 0.25) / 0.25;
        r = (0.87 * u * 255.0) as u8;
        g = 0xff;
        b = (0x99 as f64 * (1.0 - u)) as u8;
    } else if t < 0.75 {
        let u = (t - 0.5) / 0.25;
        r = 0xff;
        g = (255.0 - 119.0 * u) as u8;
        b = 0x00;
    } else {
        let u = (t - 0.75) / 0.25;
        r = 0xff;
        g = (136.0 * (1.0 - u)) as u8;
        b = 0x00;
    }
    RGBColor(r, g, b)
}

/// Render a spectrogram heatmap with a labeled color scale bar.
pub fn render_spectrogram_svg(
    spec: &Stft,
    options: &SignalPlotOptions<'_>,
) -> Result<String, SvgError> {
    if spec.db.is_empty() || spec.freqs.is_empty() {
        return Err(SvgError::EmptyData);
    }
    if spec.db.iter().any(|row| row.len() != spec.freqs.len()) {
        return Err(SvgError::InvalidSpec(
            "every STFT frame must have one entry per frequency bin".into(),
        ));
    }
    if spec.times.len() != spec.db.len() {
        return Err(SvgError::InvalidSpec("times/db length mismatch".into()));
    }
    for row in &spec.db {
        for &v in row {
            if !v.is_finite() {
                return Err(SvgError::InvalidSpec("STFT frame has non-finite value".into()));
            }
        }
    }

    let n_frames = spec.db.len();
    let n_bins = spec.freqs.len();
    let mut db_min = f64::INFINITY;
    let mut db_max = f64::NEG_INFINITY;
    for row in &spec.db {
        for &v in row {
            db_min = db_min.min(v);
            db_max = db_max.max(v);
        }
    }
    if (db_max - db_min) < 1e-9 {
        db_max = db_min + 1.0;
    }
    let db_span = db_max - db_min;

    let width = options.width.max(320);
    let height = options.height.max(240);
    let margin_left = 74.0_f32;
    let margin_top = 52.0_f32;
    let margin_right = 104.0_f32;
    let margin_bottom = 48.0_f32;
    let plot_w = (width as f32 - margin_left - margin_right).max(16.0);
    let plot_h = (height as f32 - margin_top - margin_bottom).max(16.0);
    let cell_w = plot_w / n_frames as f32;
    let cell_h = plot_h / n_bins as f32;

    let title = options.title.unwrap_or("").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (width, height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        if !title.is_empty() {
            let style = ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);
            let x = (width as f32 - estimate_text_width(&title, 16.0)) / 2.0;
            root.draw_text(&title, &style, i32pt(x.max(4.0), 14.0)).map_err(backend_err)?;
        }

        // Cells.
        for (i, row) in spec.db.iter().enumerate() {
            for (j, &v) in row.iter().enumerate() {
                let t = (v - db_min) / db_span;
                let color = heat_color(t as f64);
                let x = margin_left + i as f32 * cell_w;
                // Highest frequency at top (axis builds bottom-up).
                let y = margin_top + (n_bins - 1 - j) as f32 * cell_h;
                let rect = plotters::element::Rectangle::new(
                    [i32pt(x, y), i32pt(x + cell_w, y + cell_h)],
                    ShapeStyle::from(color).stroke_width(0).filled(),
                );
                root.draw(&rect).map_err(backend_err)?;
            }
        }

        // Frame ticks (time) along the bottom.
        let tick_style = ("sans-serif", 9, &TEXT_COLOR).into_text_style(&root);
        let n_ticks = n_frames.min(6);
        for k in 0..n_ticks {
            let i = if n_ticks <= 1 { 0 } else { (k as f32 * (n_frames - 1) as f32 / (n_ticks - 1) as f32).round() as usize };
            let tx = margin_left + (i as f32 + 0.5) * cell_w;
            let label = format!("{:.2}s", spec.times[i]);
            let w = estimate_text_width(&label, 9.0);
            root.draw_text(&label, &tick_style, i32pt(tx - w / 2.0, margin_top + plot_h + 16.0)).map_err(backend_err)?;
        }
        // Frequency ticks along the left.
        let n_freq_ticks = n_bins.min(6);
        for k in 0..n_freq_ticks {
            let j = if n_freq_ticks <= 1 { 0 } else { (k as f32 * (n_bins - 1) as f32 / (n_freq_ticks - 1) as f32).round() as usize };
            let ty = margin_top + (n_bins - 1 - j) as f32 * cell_h + cell_h / 2.0;
            let label = format!("{:.0}", spec.freqs[j]);
            let w = estimate_text_width(&label, 9.0);
            root.draw_text(&label, &tick_style, i32pt(margin_left - 8.0 - w, ty - 5.0)).map_err(backend_err)?;
        }

        // Axis captions.
        let cap_style = ("sans-serif", 11, &TEXT_COLOR).into_text_style(&root);
        let x_caption = options.x_label.unwrap_or("time (s)");
        let xlbl = format!("{x_caption}");
        root.draw_text(&xlbl, &cap_style, i32pt(margin_left + plot_w / 2.0 - estimate_text_width(&xlbl, 11.0) / 2.0, margin_top + plot_h + 34.0)).map_err(backend_err)?;
        let y_caption = options.y_label.unwrap_or("frequency (Hz)");
        let ylbl = format!("{y_caption}");
        let w = estimate_text_width(&ylbl, 11.0);
        // Vertically centered left edge text drawn horizontally (plotters SVG
        // text rotation is font-metric dependent; horizontal is deterministic).
        root.draw_text(&ylbl, &cap_style, i32pt(margin_left - 58.0, margin_top - 12.0)).map_err(backend_err)?;
        let _ = w;

        // Color scale bar (right side).
        let bar_x = margin_left + plot_w + 26.0;
        let bar_w = 18.0_f32;
        let bar_h = plot_h;
        let bar_y = margin_top;
        let n_cells = 24usize;
        for i in 0..n_cells {
            let t = 1.0 - i as f64 / (n_cells - 1) as f64; // top = max
            let color = heat_color(t);
            let y = bar_y + i as f32 * (bar_h / n_cells as f32);
            let x = bar_x;
            let rect = plotters::element::Rectangle::new(
                [i32pt(x, y), i32pt(x + bar_w, y + bar_h / n_cells as f32)],
                ShapeStyle::from(color).stroke_width(0).filled(),
            );
            root.draw(&rect).map_err(backend_err)?;
        }
        // Scale bar ticks.
        let scale_style = ("sans-serif", 9, &TEXT_COLOR).into_text_style(&root);
        for k in 0..=4usize {
            let t = k as f64 / 4.0;
            let y = bar_y + (1.0 - t as f32) * bar_h;
            let value = db_min + t * db_span;
            let label = format!("{:.0}", value);
            root.draw_text(&label, &scale_style, i32pt(bar_x + bar_w + 6.0, y - 5.0)).map_err(backend_err)?;
        }
        // Title of the scale bar.
        let sb_title = "dB";
        let sb_style = ("sans-serif", 10, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);
        root.draw_text(sb_title, &sb_style, i32pt(bar_x + bar_w / 2.0 - estimate_text_width(sb_title, 10.0) / 2.0, bar_y - 20.0)).map_err(backend_err)?;
    }
    Ok(buffer)
}

// Silence unused warnings for the unused import shim retained for symmetry.
#[allow(dead_code)]
fn _unused(_: Option<&SvgOptions<'_>>) {}

#[cfg(test)]
mod tests {
    use super::*;

    const EVIL: &str = "<script>alert(1)</script> & \"'";

    fn assert_clean_svg(svg: &str) {
        assert!(svg.contains("<svg"), "missing <svg> root");
        assert!(svg.trim_end().ends_with("</svg>"), "missing </svg>");
        assert!(!svg.contains("<script"), "raw <script> tag present");
        assert!(!svg.contains("alert(1)</script>"), "raw script body present");
    }

    fn sample_history() -> Vec<(f64, f64)> {
        (0..12).map(|i| (i as f64, 10.0 + (i as f64 * 0.8).sin() * 3.0)).collect()
    }

    fn sample_forecast() -> Vec<ForecastBand> {
        (0..8)
            .map(|i| {
                let t = 12.0 + i as f64;
                let med = 12.0 + i as f64 * 0.4;
                ForecastBand {
                    t,
                    median: med,
                    lo80: med - 1.0,
                    hi80: med + 1.2,
                    lo95: med - 2.5,
                    hi95: med + 2.8,
                }
            })
            .collect()
    }

    #[test]
    fn forecast_renders_and_deterministic() {
        let opts = SignalPlotOptions { title: Some(EVIL), ..Default::default() };
        let a = render_forecast_svg(&sample_history(), &sample_forecast(), &opts).unwrap();
        let b = render_forecast_svg(&sample_history(), &sample_forecast(), &opts).unwrap();
        assert_eq!(a, b);
        assert_clean_svg(&a);
    }

    #[test]
    fn forecast_rejects_bad_input() {
        let opts = SignalPlotOptions::default();
        assert!(render_forecast_svg(&[], &sample_forecast(), &opts).is_err());
        assert!(render_forecast_svg(&sample_history(), &[], &opts).is_err());
        let bad = vec![ForecastBand { t: 1.0, median: 1.0, lo80: 5.0, hi80: 6.0, lo95: 0.0, hi95: 7.0 }];
        assert!(render_forecast_svg(&sample_history(), &bad, &opts).is_err());
        let nonfinite = vec![ForecastBand { t: f64::NAN, median: 1.0, lo80: 0.0, hi80: 2.0, lo95: -1.0, hi95: 3.0 }];
        assert!(render_forecast_svg(&sample_history(), &nonfinite, &opts).is_err());
    }

    #[test]
    fn correlogram_renders_and_deterministic() {
        let lags: Vec<usize> = (0..10).collect();
        let values: Vec<f64> = (0..10).map(|i| 1.0 / (1.0 + i as f64)).collect();
        let opts = SignalPlotOptions { title: Some(EVIL), ..Default::default() };
        let a = render_correlogram_svg(&lags, &values, 200, &opts).unwrap();
        let b = render_correlogram_svg(&lags, &values, 200, &opts).unwrap();
        assert_eq!(a, b);
        assert_clean_svg(&a);
        assert!(a.contains("<polyline"), "expected dashed bounds polyline");
    }

    #[test]
    fn correlogram_rejects_bad_input() {
        let opts = SignalPlotOptions::default();
        assert!(render_correlogram_svg(&[], &[], 10, &opts).is_err());
        assert!(render_correlogram_svg(&vec![1], &vec![0.5, 0.4], 10, &opts).is_err());
        assert!(render_correlogram_svg(&vec![2, 1], &vec![0.5, 0.4], 10, &opts).is_err());
        assert!(render_correlogram_svg(&vec![1], &vec![f64::NAN], 10, &opts).is_err());
    }

    #[test]
    fn bartlett_bounds_shrink_with_n() {
        let lags = vec![0usize, 1, 2, 3];
        let values = vec![1.0, 0.8, 0.5, 0.3];
        let small = bartlett_bound(&lags, &values, 3, 20);
        let large = bartlett_bound(&lags, &values, 3, 2000);
        assert!(large < small);
        assert!(large > 0.0);
    }

    #[test]
    fn bartlett_bound_uses_explicit_lags_not_array_position() {
        // Same values at lags 5,6,7 must give the same bound as lags 0..2
        // only if the sum range is lag-based, not position-based. Compare
        // lags 3..5 (arbitrary start) against the equivalent shifted window.
        let lags = vec![3usize, 4, 5, 6];
        let values = vec![0.9, 0.6, 0.4, 0.2];
        // Bound at lag 6 should sum squares over lags 3..=6 (all entries).
        let b_full = bartlett_bound(&lags, &values, 3, 100);
        let sum_sq: f64 = values.iter().map(|v| v * v).sum();
        let expected = 1.96 * (1.0 / 100.0 + 2.0 * sum_sq / 100.0).sqrt();
        assert!((b_full - expected).abs() < 1e-12);
        // Bound at lag 4 should sum only the lag-3..=4 entries.
        let b_partial = bartlett_bound(&lags, &values, 1, 100);
        let partial: f64 = values[0] * values[0] + values[1] * values[1];
        let expected_partial = 1.96 * (1.0 / 100.0 + 2.0 * partial / 100.0).sqrt();
        assert!((b_partial - expected_partial).abs() < 1e-12);
    }

    #[test]
    fn welch_psd_finds_sinusoid_peak() {
        let fs = 1000.0;
        let n = 512;
        let f0 = 50.0;
        let series: Vec<f64> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * f0 * i as f64 / fs).sin())
            .collect();
        let psd = welch_psd_db(&series, fs, 128, Some(64)).unwrap();
        let peak = psd.iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).unwrap();
        assert!((peak.0 - f0).abs() < 20.0, "peak at {:.1} Hz", peak.0);
    }

    #[test]
    fn psd_renders_with_peak_labels_deterministic() {
        let fs = 1000.0;
        let n = 256;
        let series: Vec<f64> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * 80.0 * i as f64 / fs).sin())
            .collect();
        let psd = welch_psd_db(&series, fs, 64, Some(32)).unwrap();
        let freqs: Vec<f64> = psd.iter().map(|&(f, _)| f).collect();
        let dbs: Vec<f64> = psd.iter().map(|&(_, d)| d).collect();
        let opts = SignalPlotOptions { title: Some(EVIL), ..Default::default() };
        let a = render_psd_svg(&freqs, &dbs, &opts).unwrap();
        let b = render_psd_svg(&freqs, &dbs, &opts).unwrap();
        assert_eq!(a, b);
        assert_clean_svg(&a);
        // One dominant peak label present.
        assert!(a.contains("Hz"), "expected peak label text");
    }

    #[test]
    fn psd_rejects_mismatch_and_bad_data() {
        let opts = SignalPlotOptions::default();
        assert!(render_psd_svg(&[], &[], &opts).is_err());
        assert!(render_psd_svg(&vec![1.0, 2.0], &vec![1.0], &opts).is_err());
        assert!(render_psd_svg(&vec![2.0, 1.0], &vec![1.0, 2.0], &opts).is_err());
        assert!(render_psd_svg(&vec![1.0, f64::NAN], &vec![1.0, 2.0], &opts).is_err());
        assert!(welch_psd_db(&vec![1.0, 2.0], 100.0, 8, None).is_err());
        assert!(welch_psd_db(&vec![0.0; 16], 0.0, 8, None).is_err());
    }

    #[test]
    fn stft_peak_at_sinusoid_frequency() {
        let fs = 500.0;
        let nperseg = 128;
        let hop = 32;
        let f0 = 40.0;
        let series: Vec<f64> = (0..256)
            .map(|i| (2.0 * std::f64::consts::PI * f0 * i as f64 / fs).sin())
            .collect();
        let spec = stft_spectrogram(&series, fs, nperseg, hop).unwrap();
        assert!(!spec.db.is_empty());
        for row in &spec.db {
            let (j, _) = row.iter().enumerate().max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap()).unwrap();
            let f = spec.freqs[j];
            assert!((f - f0).abs() < 15.0, "bin {:.1} Hz vs f0 {f0}", f);
        }
    }

    #[test]
    fn spectrogram_renders_and_deterministic() {
        let fs = 100.0;
        let series: Vec<f64> = (0..200)
            .map(|i| (2.0 * std::f64::consts::PI * 5.0 * i as f64 / fs).sin())
            .collect();
        let spec = stft_spectrogram(&series, fs, 64, 16).unwrap();
        let opts = SignalPlotOptions { title: Some(EVIL), ..Default::default() };
        let a = render_spectrogram_svg(&spec, &opts).unwrap();
        let b = render_spectrogram_svg(&spec, &opts).unwrap();
        assert_eq!(a, b);
        assert_clean_svg(&a);
        assert!(a.contains("<svg"));
    }

    #[test]
    fn spectrogram_rejects_bad_input() {
        let opts = SignalPlotOptions::default();
        let empty = Stft { times: vec![], freqs: vec![], db: vec![] };
        assert!(render_spectrogram_svg(&empty, &opts).is_err());
        let mismatch = Stft { times: vec![0.5], freqs: vec![1.0, 2.0], db: vec![vec![1.0]] };
        assert!(render_spectrogram_svg(&mismatch, &opts).is_err());
        let nonfinite = Stft { times: vec![0.5], freqs: vec![1.0], db: vec![vec![f64::NAN]] };
        assert!(render_spectrogram_svg(&nonfinite, &opts).is_err());
        assert!(stft_spectrogram(&vec![0.0; 10], 100.0, 64, 16).is_err());
        assert!(stft_spectrogram(&vec![0.0; 64], 0.0, 32, 16).is_err());
    }
}
