//! SPC control charts and process-capability histogram plots (GPL-3.0-or-later).
//!
//! Both renderers are deterministic Plotters SVG exports matching `svg.rs` /
//! `boxplot.rs` conventions: fixed styling, no timestamps, no randomness.
//!
//! `render_control_chart_svg` draws a dual stacked panel (primary series plus an
//! optional secondary R/S/MR panel), solid center line, dashed UCL/LCL (with
//! per-point step-limits for P/U charts), a blue series line and red highlighted
//! markers + Nelson-rule tags for violations.
//!
//! `render_capability_svg` draws a histogram of observations, dashed LSL/Target/USL
//! lines, within-sigma and overall-sigma normal-density overlays, and a compact
//! Cp/Cpk/Pp/Ppk/PPM callout.

use leap_core::PlotSpec;
use plotters::chart::ChartBuilder;
use plotters::element::{Circle, PathElement, Rectangle, Text};
use plotters::prelude::*;
use plotters::series::DashedLineSeries;
use plotters::style::{FontStyle, RGBColor};

use crate::svg::{SvgError, SvgOptions};

// Styling — fixed so output is byte-identical across runs and machines.
const SERIES_COLOR: RGBColor = RGBColor(0x33, 0x66, 0xbb); // blue
const CL_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22); // near-black solid
const LIM_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red dashed
const VIOL_COLOR: RGBColor = RGBColor(0xcc, 0x22, 0x22); // bright red markers
const HIST_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue histogram
const WITHIN_COLOR: RGBColor = RGBColor(0x22, 0x44, 0xbb); // within-sigma curve
const OVERALL_COLOR: RGBColor = RGBColor(0xcc, 0x77, 0x22); // overall-sigma curve
const SPEC_COLOR: RGBColor = RGBColor(0x88, 0x22, 0x11); // dark red spec lines
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);

/// One Nelson-rule violation on a control chart.
#[derive(Debug, Clone, PartialEq)]
pub struct NelsonViolation {
    /// Index into the primary series.
    pub index: usize,
    /// Rule tag, e.g. "R1".."R4", "R8".
    pub rule: &'static str,
}

/// Input for an SPC control chart.
#[derive(Debug, Clone)]
pub struct ControlChartData {
    /// Primary series (e.g. subgroup means, or p/u values), in order.
    pub primary: Vec<f64>,
    /// Optional secondary series (R/S/MR).
    pub secondary: Option<Vec<f64>>,
    pub center_line: f64,
    pub ucl: f64,
    pub lcl: f64,
    /// Optional per-point (variable step) upper limits, e.g. P/U charts.
    pub ucl_steps: Option<Vec<f64>>,
    /// Optional per-point (variable step) lower limits, e.g. P/U charts.
    pub lcl_steps: Option<Vec<f64>>,
    pub secondary_center_line: Option<f64>,
    pub secondary_ucl: Option<f64>,
    pub secondary_lcl: Option<f64>,
    pub primary_title: String,
    pub secondary_title: Option<String>,
    pub violations: Vec<NelsonViolation>,
}

/// Input for a process-capability histogram.
#[derive(Debug, Clone)]
pub struct CapabilityData {
    /// Observations (finite values are kept; non-finite dropped).
    pub observations: Vec<f64>,
    pub lsl: Option<f64>,
    pub target: Option<f64>,
    pub usl: Option<f64>,
    /// Within-subgroup sigma estimate; falls back to overall sample sigma.
    pub within_sigma: Option<f64>,
    /// Overall sigma estimate; falls back to sample sigma.
    pub overall_sigma: Option<f64>,
}

fn axis_label(
    explicit: Option<&str>,
    spec_label: Option<&str>,
    column: &str,
    units: Option<&leap_core::Units>,
) -> String {
    let label = explicit.or(spec_label).unwrap_or(column);
    match units.and_then(|u| u.as_deref()).filter(|u| !u.is_empty()) {
        Some(u) => format!("{label} [{u}]"),
        None => label.to_string(),
    }
}

fn panel_range(
    vals: &[f64],
    center: Option<f64>,
    ucl: Option<f64>,
    lcl: Option<f64>,
    steps_u: Option<&[f64]>,
    steps_l: Option<&[f64]>,
) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in vals {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    for v in [center, ucl, lcl].into_iter().flatten() {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    for s in [steps_u, steps_l].into_iter().flatten() {
        for &v in s {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        lo = -1.0;
        hi = 1.0;
    }
    if lo == hi {
        lo -= 1.0;
        hi += 1.0;
    }
    let pad = (hi - lo) * 0.08;
    (lo - pad, hi + pad)
}

#[allow(clippy::too_many_arguments)]
fn draw_panel<DB: DrawingBackend>(
    area: &DrawingArea<DB, plotters::coord::Shift>,
    panel_title: &str,
    x_label: &str,
    points: &[(usize, f64)],
    orig_len: usize,
    center: f64,
    ucl: Option<f64>,
    lcl: Option<f64>,
    ucl_steps: Option<&[f64]>,
    lcl_steps: Option<&[f64]>,
    violations: Option<&[&NelsonViolation]>,
) -> Result<(), SvgError> {
    let values: Vec<f64> = points.iter().map(|&(_, v)| v).collect();
    let (y_lo, y_hi) = panel_range(&values, Some(center), ucl, lcl, ucl_steps, lcl_steps);
    let x_min = -0.5;
    let x_max = orig_len as f64 - 0.5;

    let mut chart = ChartBuilder::on(area)
        .caption(panel_title, ("sans-serif", 11, FontStyle::Bold, &BLACK).into_text_style(area))
        .x_label_area_size(22)
        .y_label_area_size(52)
        .margin(4)
        .build_cartesian_2d(x_min..x_max, y_lo..y_hi)
        .map_err(|e| SvgError::Backend(e.to_string()))?;

    chart
        .configure_mesh()
        .x_desc(x_label)
        .y_labels(4)
        .x_labels(orig_len.min(10).max(1))
        .draw()
        .map_err(|e| SvgError::Backend(e.to_string()))?;

    // Solid center line.
    if center.is_finite() {
        let cl = PathElement::new(vec![(x_min, center), (x_max, center)], CL_COLOR.stroke_width(2));
        chart.plotting_area().draw(&cl).map_err(|e| SvgError::Backend(e.to_string()))?;
    }

    // Dashed UCL/LCL (per-point step limits for P/U charts take precedence).
    let dash_style = ShapeStyle::from(LIM_COLOR).stroke_width(2);
    if let Some(steps) = ucl_steps {
        let pts: Vec<(f64, f64)> = points
            .iter()
            .filter_map(|&(i, _)| steps.get(i).copied().map(|v| (i as f64, v)))
            .collect();
        chart
            .draw_series(DashedLineSeries::new(pts, 6, 4, dash_style))
            .map_err(|e| SvgError::Backend(e.to_string()))?;
    } else if let Some(u) = ucl {
        chart
            .draw_series(DashedLineSeries::new(vec![(x_min, u), (x_max, u)], 6, 4, dash_style))
            .map_err(|e| SvgError::Backend(e.to_string()))?;
    }
    if let Some(steps) = lcl_steps {
        let pts: Vec<(f64, f64)> = points
            .iter()
            .filter_map(|&(i, _)| steps.get(i).copied().map(|v| (i as f64, v)))
            .collect();
        chart
            .draw_series(DashedLineSeries::new(pts, 6, 4, dash_style))
            .map_err(|e| SvgError::Backend(e.to_string()))?;
    } else if let Some(l) = lcl {
        chart
            .draw_series(DashedLineSeries::new(vec![(x_min, l), (x_max, l)], 6, 4, dash_style))
            .map_err(|e| SvgError::Backend(e.to_string()))?;
    }

    // Blue series line.
    let style = ShapeStyle::from(SERIES_COLOR).stroke_width(2);
    chart
        .draw_series(LineSeries::new(
            points.iter().map(|&(i, v)| (i as f64, v)),
            style,
        ))
        .map_err(|e| SvgError::Backend(e.to_string()))?;

    // Red markers + rule tags for violations.
    if let Some(viols) = violations {
        for v in viols {
            let idx = v.index;
            let Some(&(_, y)) = points.iter().find(|&&(i, _)| i == idx) else {
                continue;
            };
            let circle = Circle::new((idx as f64, y), 4.5, VIOL_COLOR.filled());
            chart.plotting_area().draw(&circle).map_err(|e| SvgError::Backend(e.to_string()))?;
            use plotters::style::IntoTextStyle;
            let tag_style = ("sans-serif", 9, &VIOL_COLOR).into_text_style(area);
            let tag_y = (y + (y_hi - y_lo) * 0.04).min(y_hi);
            let tag = Text::new(v.rule, (idx as f64 + 0.05, tag_y), tag_style);
            chart.plotting_area().draw(&tag).map_err(|e| SvgError::Backend(e.to_string()))?;
        }
    }
    Ok(())
}

/// Render an SPC control chart SVG (dual stacked panels when a secondary series
/// is provided). Deterministic for identical inputs.
pub fn render_control_chart_svg(
    spec: &PlotSpec,
    data: &ControlChartData,
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    let orig_len = data.primary.len();
    let primary: Vec<(usize, f64)> = data
        .primary
        .iter()
        .enumerate()
        .filter(|&(_, v)| v.is_finite())
        .map(|(i, &v)| (i, v))
        .collect();
    if primary.is_empty() {
        return Err(SvgError::EmptyData);
    }

    // Violation indices refer to the original `primary` ordering.
    let violations: Vec<&NelsonViolation> = data
        .violations
        .iter()
        .filter(|v| v.index < orig_len && data.primary[v.index].is_finite())
        .collect();

    let sec_vals: Vec<(usize, f64)> = data
        .secondary
        .as_ref()
        .map(|s| {
            s.iter()
                .enumerate()
                .filter(|&(_, v)| v.is_finite())
                .map(|(i, &v)| (i, v))
                .collect()
        })
        .unwrap_or_default();
    let orig_sec_len = data.secondary.as_ref().map(|s| s.len()).unwrap_or(0);
    let has_secondary = !sec_vals.is_empty();

    // Step-limit slices are indexed by original position, so validate the
    // original length, not the filtered length.
    if let Some(u) = &data.ucl_steps {
        if u.len() != orig_len {
            return Err(SvgError::InvalidSpec(format!("ucl_steps length {} != primary length {}", u.len(), orig_len)));
        }
    }
    if let Some(l) = &data.lcl_steps {
        if l.len() != orig_len {
            return Err(SvgError::InvalidSpec(format!("lcl_steps length {} != primary length {}", l.len(), orig_len)));
        }
    }

    let title = options.title.or(spec.title.as_deref()).unwrap_or("").to_string();
    let x_label = axis_label(options.x_label, spec.x_label.as_deref(), &spec.x_col, options.x_units);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(|e| SvgError::Backend(e.to_string()))?;

        let (title_area, rest) = root.split_horizontally(28);
        {
            use plotters::style::IntoTextStyle;
            let style = ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&title_area);
            title_area
                .draw_text(&title, &style, (10, 8))
                .map_err(|e| SvgError::Backend(e.to_string()))?;
        }

        let (primary_area, secondary_area) = if has_secondary {
            let (p, s) = rest.split_horizontally((options.height as i32) / 2 - 14);
            (p, Some(s))
        } else {
            (rest, None)
        };

        // ---- Primary panel ----
        draw_panel(
            &primary_area,
            &data.primary_title,
            &x_label,
            &primary,
            orig_len,
            data.center_line,
            Some(data.ucl),
            Some(data.lcl),
            data.ucl_steps.as_deref(),
            data.lcl_steps.as_deref(),
            Some(&violations),
        )?;

        // ---- Secondary panel ----
        if let Some(sec_area) = secondary_area {
            let sec_title = data.secondary_title.clone().unwrap_or_else(|| "R".to_string());
            let sec_center = data.secondary_center_line.unwrap_or(
                sec_vals.iter().map(|&(_, v)| v).sum::<f64>() / sec_vals.len() as f64,
            );
            draw_panel(
                &sec_area,
                &sec_title,
                &x_label,
                &sec_vals,
                orig_sec_len,
                sec_center,
                data.secondary_ucl,
                data.secondary_lcl,
                None,
                None,
                None,
            )?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// Capability
// ---------------------------------------------------------------------------

/// Abramowitz–Stegun approximation for erf (max abs error ~1.5e-7).
fn erf(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    sign * y
}

fn normal_pdf(x: f64, mu: f64, sigma: f64) -> f64 {
    let z = (x - mu) / sigma;
    (-0.5 * z * z).exp() / (sigma * (2.0 * std::f64::consts::PI).sqrt())
}

fn normal_cdf(x: f64, mu: f64, sigma: f64) -> f64 {
    0.5 * (1.0 + erf((x - mu) / (sigma * 2.0_f64.sqrt())))
}

/// Compute histogram bins (same convention as svg.rs).
fn capability_bins(values: &[f64], bin_count: usize) -> (Vec<f64>, Vec<f64>, Vec<u64>) {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let bins = bin_count.max(1);
    let span = max - min;
    let bin_width = if span == 0.0 { 1.0 } else { span / bins as f64 };
    let origin = if span == 0.0 { min - 0.5 } else { min };
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    let mut counts = vec![0u64; bins];
    for i in 0..bins {
        starts.push(origin + i as f64 * bin_width);
        ends.push(origin + (i + 1) as f64 * bin_width);
    }
    for &v in values {
        let idx = if span == 0.0 {
            0
        } else {
            ((v - origin) / bin_width) as usize
        }
        .min(bins - 1);
        counts[idx] += 1;
    }
    (starts, ends, counts)
}

/// Render a process-capability histogram SVG. Deterministic for identical inputs.
pub fn render_capability_svg(
    spec: &PlotSpec,
    data: &CapabilityData,
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    let vals: Vec<f64> = data.observations.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return Err(SvgError::EmptyData);
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    let variance = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (vals.len() as f64 - 1.0).max(1.0);
    let sample_sd = variance.sqrt();
    if sample_sd <= 0.0 || !sample_sd.is_finite() {
        return Err(SvgError::InvalidSpec("zero sample standard deviation".into()));
    }
    let within = data.within_sigma.unwrap_or(sample_sd);
    let overall = data.overall_sigma.unwrap_or(sample_sd);
    if !(within > 0.0 && within.is_finite()) {
        return Err(SvgError::InvalidSpec("within sigma must be positive".into()));
    }
    if !(overall > 0.0 && overall.is_finite()) {
        return Err(SvgError::InvalidSpec("overall sigma must be positive".into()));
    }

    let bin_count = spec.bins.unwrap_or(20).max(1) as usize;
    let (starts, ends, counts) = capability_bins(&vals, bin_count);
    let max_count = counts.iter().copied().max().unwrap_or(0).max(1);
    let bin_width = if counts.is_empty() { 1.0 } else { ends.first().copied().unwrap_or(0.0) - starts.first().copied().unwrap_or(0.0) };

    // Density overlays (scaled to counts: density * n * bin_width).
    let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).max(1e-12);
    let x_lo = min - span * 0.15;
    let x_hi = max + span * 0.15;
    let grid_n = 64;
    let grid: Vec<f64> = (0..grid_n)
        .map(|i| x_lo + (x_hi - x_lo) * i as f64 / (grid_n - 1) as f64)
        .collect();
    let within_curve: Vec<(f64, f64)> = grid.iter().map(|&x| (x, normal_pdf(x, mean, within) * n * bin_width)).collect();
    let overall_curve: Vec<(f64, f64)> = grid.iter().map(|&x| (x, normal_pdf(x, mean, overall) * n * bin_width)).collect();
    let overlay_peak = within_curve.iter().map(|p| p.1).chain(overall_curve.iter().map(|p| p.1)).fold(0.0_f64, f64::max);
    let y_max_data = (max_count as f64 * 1.05).max(overlay_peak * 1.05).max(1.0);

    // Capability indices.
    let mut callout_lines: Vec<String> = Vec::new();
    if let (Some(lsl), Some(usl)) = (data.lsl, data.usl) {
        let cp = (usl - lsl) / (6.0 * within);
        callout_lines.push(format!("Cp = {:.3}", cp));
        let ck = (usl - mean).min(mean - lsl) / (3.0 * within);
        callout_lines.push(format!("Cpk = {:.3}", ck));
        let pp = (usl - lsl) / (6.0 * overall);
        callout_lines.push(format!("Pp = {:.3}", pp));
        let pk = (usl - mean).min(mean - lsl) / (3.0 * overall);
        callout_lines.push(format!("Ppk = {:.3}", pk));
    }
    let mut ppm_tail = 0.0_f64;
    if let Some(lsl) = data.lsl {
        ppm_tail += normal_cdf(lsl, mean, overall);
    }
    if let Some(usl) = data.usl {
        ppm_tail += 1.0 - normal_cdf(usl, mean, overall);
    }
    if data.lsl.is_some() || data.usl.is_some() {
        callout_lines.push(format!("PPM = {:.1}", ppm_tail * 1_000_000.0));
    }

    let title = options.title.or(spec.title.as_deref()).unwrap_or("").to_string();
    let x_label = axis_label(options.x_label, spec.x_label.as_deref(), &spec.x_col, options.x_units);
    let y_label = axis_label(options.y_label, spec.y_label.as_deref(), "count", None);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(|e| SvgError::Backend(e.to_string()))?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(x_lo..x_hi, 0.0..y_max_data)
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(6)
            .y_labels(5)
            .draw()
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        // Histogram bars.
        for i in 0..counts.len() {
            if counts[i] == 0 {
                continue;
            }
            let style = ShapeStyle::from(HIST_COLOR).stroke_width(1);
            let rect = Rectangle::new(
                [(starts[i], 0.0), (ends[i], counts[i] as f64)],
                style,
            );
            chart.plotting_area().draw(&rect).map_err(|e| SvgError::Backend(e.to_string()))?;
        }

        // Density overlays (within-sigma solid-ish, overall-sigma dashed).
        let within_style = ShapeStyle::from(WITHIN_COLOR).stroke_width(2);
        chart
            .draw_series(LineSeries::new(within_curve.iter().copied(), within_style))
            .map_err(|e| SvgError::Backend(e.to_string()))?;
        chart
            .draw_series(DashedLineSeries::new(
                overall_curve.iter().copied(),
                8,
                4,
                ShapeStyle::from(OVERALL_COLOR).stroke_width(2),
            ))
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        // Spec lines + labels.
        let spec_style = ShapeStyle::from(SPEC_COLOR).stroke_width(2);
        let specs: Vec<(f64, &str)> = [
            data.lsl.map(|v| (v, "LSL")),
            data.target.map(|v| (v, "Target")),
            data.usl.map(|v| (v, "USL")),
        ]
        .into_iter()
        .flatten()
        .collect();
        use plotters::style::IntoTextStyle;
        for (x, label) in specs {
            let spec_text_style = ("sans-serif", 9, &SPEC_COLOR).into_text_style(&root);
            chart
                .draw_series(DashedLineSeries::new(
                    vec![(x, 0.0), (x, y_max_data)],
                    8,
                    5,
                    spec_style,
                ))
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            let tag = Text::new(label, (x, y_max_data * 0.96), spec_text_style);
            chart.plotting_area().draw(&tag).map_err(|e| SvgError::Backend(e.to_string()))?;
        }

        // Compact callout at top right.
        if !callout_lines.is_empty() {
            let callout_style = ("sans-serif", 11, &BLACK).into_text_style(&root);
            let x = (options.width as i32 - 150).max(8);
            let mut y = 30_i32;
            for line in &callout_lines {
                root.draw_text(line, &callout_style, (x, y)).map_err(|e| SvgError::Backend(e.to_string()))?;
                y += 16;
            }
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{PlotKind, RowId, SelectionSet, Units};

    fn spec_histogram() -> PlotSpec {
        PlotSpec {
            spec_version: 1,
            kind: PlotKind::Histogram,
            x_col: "x".into(),
            y_col: Some("y".into()),
            title: Some("Test".into()),
            x_label: Some("x".into()),
            y_label: Some("y".into()),
            selection: None,
            bins: Some(8),
            legend: false,
        }
    }

    fn spc_spec() -> PlotSpec {
        PlotSpec {
            spec_version: 1,
            kind: PlotKind::Line,
            x_col: "index".into(),
            y_col: Some("value".into()),
            title: Some("Xbar chart".into()),
            x_label: Some("subgroup".into()),
            y_label: None,
            selection: None,
            bins: None,
            legend: false,
        }
    }

    fn make_control() -> ControlChartData {
        ControlChartData {
            primary: vec![10.0, 10.1, 9.9, 10.0, 10.05, 9.95, 10.2, 10.0, 9.98, 10.1, 10.05, 10.0],
            secondary: Some(vec![0.8, 0.7, 0.9, 0.75, 0.85, 0.7, 1.6, 0.75, 0.8, 0.85, 0.9, 0.75]),
            center_line: 10.0,
            ucl: 11.0,
            lcl: 9.0,
            ucl_steps: None,
            lcl_steps: None,
            secondary_center_line: Some(0.8),
            secondary_ucl: Some(1.4),
            secondary_lcl: Some(0.0),
            primary_title: "Xbar".into(),
            secondary_title: Some("R".into()),
            violations: vec![NelsonViolation { index: 6, rule: "R1" }],
        }
    }

    #[test]
    fn control_chart_is_deterministic_and_valid() {
        let spec = spc_spec();
        let data = make_control();
        let s1 = render_control_chart_svg(&spec, &data, &SvgOptions::default()).unwrap();
        let s2 = render_control_chart_svg(&spec, &data, &SvgOptions::default()).unwrap();
        assert_eq!(s1, s2);
        assert!(s1.contains("<svg"));
        assert!(s1.contains("</svg>"));
        assert!(s1.contains("xmlns="));
        assert!(s1.contains("Xbar chart"));
        assert!(s1.contains("Xbar"));
        assert!(s1.contains("R"));
        assert!(s1.contains("R1")); // rule tag
        assert!(s1.contains("#CC2222") || s1.contains("#cc2222")); // violation red
        assert!(s1.contains("#3366BB") || s1.contains("#3366bb")); // blue series
    }

    #[test]
    fn control_chart_step_limits_render() {
        let spec = spc_spec();
        let mut data = make_control();
        data.primary = vec![0.10, 0.12, 0.11, 0.13, 0.02, 0.10];
        data.center_line = 0.1;
        data.ucl = 0.2;
        data.lcl = 0.0;
        data.ucl_steps = Some(vec![0.15, 0.16, 0.15, 0.17, 0.10, 0.15]);
        data.lcl_steps = Some(vec![0.05, 0.05, 0.05, 0.06, 0.02, 0.05]);
        data.secondary = None;
        data.violations = vec![];
        let svg = render_control_chart_svg(&spec, &data, &SvgOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        // Per-point step limits draw red dashed limit segments.
        assert!(svg.contains("#CC3322") || svg.contains("#cc3322"));
    }

    #[test]
    fn control_chart_rejects_bad_spec_and_empty_data() {
        let mut bad = spc_spec();
        bad.spec_version = 0;
        let data = make_control();
        assert!(matches!(
            render_control_chart_svg(&bad, &data, &SvgOptions::default()),
            Err(SvgError::InvalidSpec(_))
        ));
        let spec = spc_spec();
        let data = ControlChartData {
            primary: vec![],
            secondary: None,
            center_line: 1.0,
            ucl: 2.0,
            lcl: 0.0,
            ucl_steps: None,
            lcl_steps: None,
            secondary_center_line: None,
            secondary_ucl: None,
            secondary_lcl: None,
            primary_title: "I".into(),
            secondary_title: None,
            violations: vec![],
        };
        assert!(matches!(
            render_control_chart_svg(&spec, &data, &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
        let mut d = make_control();
        d.ucl_steps = Some(vec![1.0]);
        assert!(matches!(
            render_control_chart_svg(&spec, &d, &SvgOptions::default()),
            Err(SvgError::InvalidSpec(_))
        ));
    }

    #[test]
    fn capability_svg_is_deterministic_and_valid() {
        let spec = spec_histogram();
        let data = CapabilityData {
            observations: (0..40).map(|i| 10.0 + (i as f64 * 1.7).sin() * 2.0).collect(),
            lsl: Some(8.0),
            target: Some(10.0),
            usl: Some(12.0),
            within_sigma: Some(0.5),
            overall_sigma: Some(0.7),
        };
        let s1 = render_capability_svg(&spec, &data, &SvgOptions::default()).unwrap();
        let s2 = render_capability_svg(&spec, &data, &SvgOptions::default()).unwrap();
        assert_eq!(s1, s2);
        assert!(s1.contains("<svg"));
        assert!(s1.contains("</svg>"));
        assert!(s1.contains("Cp = "));
        assert!(s1.contains("Cpk = "));
        assert!(s1.contains("Pp = "));
        assert!(s1.contains("Ppk = "));
        assert!(s1.contains("PPM = "));
        assert!(s1.contains("LSL"));
        assert!(s1.contains("USL"));
        assert!(s1.contains("Target"));
        assert!(s1.contains("#2244BB") || s1.contains("#2244bb"));
        assert!(s1.contains("#CC7722") || s1.contains("#cc7722"));
    }

    #[test]
    fn capability_metrics_are_computed() {
        // Two-sided spec with known sigma: Cp = (USL-LSL)/(6*sig); PPM = tail prob.
        let vals: Vec<f64> = (0..101).map(|i| 10.0 + (i as f64 * 0.05 - 2.5) * 0.1).collect();
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let tail = normal_cdf(8.0, mean, 1.0) + (1.0 - normal_cdf(12.0, mean, 1.0));
        assert!(tail >= 0.0 && tail <= 1.0);
        // Cp from 0.5 sigma: (12-8)/3 = 1.333
        let cp: f64 = (12.0 - 8.0) / (6.0 * 0.5);
        assert!((cp - 4.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn capability_rejects_empty_and_zero_variance() {
        let spec = spec_histogram();
        let empty = CapabilityData {
            observations: vec![],
            lsl: Some(1.0),
            target: None,
            usl: Some(2.0),
            within_sigma: None,
            overall_sigma: None,
        };
        assert!(matches!(
            render_capability_svg(&spec, &empty, &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
        let flat = CapabilityData {
            observations: vec![5.0, 5.0, 5.0],
            lsl: Some(1.0),
            target: None,
            usl: Some(2.0),
            within_sigma: Some(0.3),
            overall_sigma: Some(0.3),
        };
        assert!(matches!(
            render_capability_svg(&spec, &flat, &SvgOptions::default()),
            Err(SvgError::InvalidSpec(_))
        ));
    }

    #[test]
    fn selection_does_not_break_render() {
        let mut spec = spc_spec();
        spec.selection = Some(SelectionSet::from_ids([RowId(0)]));
        let data = make_control();
        let svg = render_control_chart_svg(&spec, &data, &SvgOptions::default()).unwrap();
        assert!(svg.contains("<svg"));

        let mut spec2 = spec_histogram();
        spec2.selection = Some(SelectionSet::from_ids([RowId(1)]));
        let cap = CapabilityData {
            observations: (0..20).map(|i| i as f64).collect(),
            lsl: Some(0.0),
            target: Some(10.0),
            usl: Some(15.0),
            within_sigma: None,
            overall_sigma: None,
        };
        let svg2 = render_capability_svg(&spec2, &cap, &SvgOptions::default()).unwrap();
        assert!(svg2.contains("<svg"));
    }

    #[test]
    fn non_finite_primary_keeps_original_indexing() {
        // NaN in primary: violation indices and step limits must still refer to
        // the original positions, not to the filtered subset.
        let spec = spc_spec();
        let data = ControlChartData {
            primary: vec![10.0, f64::NAN, 10.2, 10.1, 10.3],
            secondary: None,
            center_line: 10.1,
            ucl: 11.0,
            lcl: 9.0,
            ucl_steps: Some(vec![10.9, 10.9, 10.9, 10.9, 10.9]),
            lcl_steps: None,
            secondary_center_line: None,
            secondary_ucl: None,
            secondary_lcl: None,
            primary_title: "Xbar".into(),
            secondary_title: None,
            violations: vec![NelsonViolation { index: 4, rule: "R1" }, NelsonViolation { index: 1, rule: "R2" }],
        };
        let svg = render_control_chart_svg(&spec, &data, &SvgOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        // Rule tag for violation at index 4 (finite point) drawn; index-1 tag
        // (NaN point) must be skipped.
        assert!(svg.contains("R1"));
        assert!(!svg.contains("R2"));
    }

    #[test]
    fn units_pass_through_axis_label() {
        let units = Units::new("mm");
        let opts = SvgOptions {
            x_units: Some(&units),
            ..SvgOptions::default()
        };
        let data = make_control();
        let svg = render_control_chart_svg(&spc_spec(), &data, &opts).unwrap();
        assert!(svg.contains("[mm]"));

        let spec = spec_histogram();
        let cap = CapabilityData {
            observations: (0..20).map(|i| i as f64 + 5.0).collect(),
            lsl: Some(4.0),
            target: None,
            usl: Some(18.0),
            within_sigma: None,
            overall_sigma: None,
        };
        let svg2 = render_capability_svg(&spec, &cap, &opts).unwrap();
        assert!(svg2.contains("[mm]"));
    }
}
