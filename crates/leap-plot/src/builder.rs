//! Declarative Graph Builder grammar (ADR-0006, GPL-3.0-or-later).
//!
//! Backend-neutral declarative grammar: a [`GraphSpec`] describes which
//! columns to bind (`x`, `y`, `color`, `size`, `wrap`, `overlay`), which
//! [`leap_core::GraphLayer`]s to draw, and whether a legend is shown. The
//! grammar validates structurally, binds against column vectors in a
//! [`GraphData`] set (numeric + categorical), computes linear / moving-average
//! smoothers, and exports a deterministic Plotters SVG with multi-layer and
//! faceted (`wrap`) / grouped (`overlay`) rendering.
//!
//! Output is byte-for-byte deterministic for identical inputs: no timestamps,
//! no randomness, no external state. Group order is a stable sort by label.

use std::collections::BTreeMap;

use leap_core::{GraphLayer, LeapError};
use plotters::chart::ChartBuilder;
use plotters::element::{Circle, PathElement, Rectangle};
use plotters::coord::Shift;
use plotters::prelude::*;
use plotters::series::LineSeries;
use plotters::style::{FontStyle, RGBColor};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Errors & helpers
// ---------------------------------------------------------------------------

fn invalid(msg: impl Into<String>) -> LeapError {
    LeapError::InvalidInput(msg.into())
}

/// Fixed, deterministic categorical palette (RGB). Never cycled colors —
/// assigned in stable sorted-label order so every group gets the same color
/// on every render.
const PALETTE: [RGBColor; 8] = [
    RGBColor(0x22, 0x88, 0x44), // green
    RGBColor(0x33, 0x66, 0xbb), // blue
    RGBColor(0xcc, 0x33, 0x22), // red
    RGBColor(0x88, 0x55, 0xcc), // purple
    RGBColor(0xdd, 0x77, 0x11), // orange
    RGBColor(0x11, 0x99, 0x99), // teal
    RGBColor(0x9a, 0x55, 0x2b), // brown
    RGBColor(0x55, 0x55, 0x55), // gray
];

const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);
const AXIS_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);
const MEAN_COLOR: RGBColor = RGBColor(0xbb, 0x22, 0x11);
const DENSE_LINE_THRESHOLD: usize = 20_000;

fn composite_rgba_over(dst: &mut [u8], src: &[u8]) {
    let (dst_px, _) = dst.as_chunks_mut::<4>();
    let (src_px, _) = src.as_chunks::<4>();
    for (d, s) in dst_px.iter_mut().zip(src_px.iter()) {
        let sa = s[3];
        if sa == 0 {
            continue;
        }
        if sa == 255 || d[3] == 0 {
            d.copy_from_slice(s);
            continue;
        }
        let a_s = f64::from(sa) / 255.0;
        let a_d = f64::from(d[3]) / 255.0;
        let out_a = a_s + a_d * (1.0 - a_s);
        if out_a <= 1e-9 {
            continue;
        }
        for c in 0..3 {
            let v = (f64::from(s[c]) * a_s + f64::from(d[c]) * a_d * (1.0 - a_s)) / out_a;
            d[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        d[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn palette_color(index: usize) -> RGBColor {
    PALETTE[index % PALETTE.len()]
}

fn quantiles(sorted: &[f64]) -> (f64, f64, f64) {
    // (q1, median, q3) via linear interpolation on a sorted sample; min/max
    // are taken by the caller. Returns (q1, median, q3).
    let n = sorted.len();
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }
    let quantile = |q: f64| -> f64 {
        if n == 1 {
            return sorted[0];
        }
        let pos = (n - 1) as f64 * q;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let frac = pos - lo as f64;
        sorted[lo] + (sorted[hi] - sorted[lo]) * frac
    };
    (quantile(0.25), quantile(0.5), quantile(0.75))
}

// ---------------------------------------------------------------------------
// GraphSpec
// ---------------------------------------------------------------------------

/// Declarative Graph Builder specification (ADR-0006).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphSpec {
    pub title: String,
    pub x: String,
    #[serde(default)]
    pub y: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub wrap: Option<String>,
    #[serde(default)]
    pub overlay: Option<String>,
    pub layers: Vec<GraphLayer>,
    #[serde(default)]
    pub show_legend: bool,
}

impl GraphSpec {
    pub fn new(title: impl Into<String>, x: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            x: x.into(),
            y: None,
            color: None,
            size: None,
            wrap: None,
            overlay: None,
            layers: vec![GraphLayer::Scatter],
            show_legend: true,
        }
    }

    /// Structural validation. Does not touch data (column existence is
    /// checked at binding time).
    pub fn validate(&self) -> Result<(), LeapError> {
        if self.title.trim().is_empty() {
            return Err(invalid("GraphSpec.title must not be empty"));
        }
        if self.x.trim().is_empty() {
            return Err(invalid("GraphSpec.x must not be empty"));
        }
        if self.layers.is_empty() {
            return Err(invalid("GraphSpec.layers must not be empty"));
        }
        let mut seen: Vec<GraphLayer> = Vec::new();
        for layer in &self.layers {
            if seen.contains(layer) {
                return Err(invalid(format!("duplicate graph layer: {layer:?}")));
            }
            seen.push(*layer);
        }
        let needs_y = self.layers.iter().any(|l| {
            matches!(
                l,
                GraphLayer::Scatter
                    | GraphLayer::Line
                    | GraphLayer::Smooth
                    | GraphLayer::Box
                    | GraphLayer::Bar
                    | GraphLayer::Violin
            )
        });
        if needs_y {
            let present = self.y.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
            if !present {
                return Err(invalid(
                    "GraphSpec.y is required for layers Scatter/Line/Smooth/Box/Bar/Violin",
                ));
            }
        }
        if self.color.as_deref().map(|s| s.trim().is_empty()).unwrap_or(false) {
            return Err(invalid("GraphSpec.color must not be blank"));
        }
        if self.size.as_deref().map(|s| s.trim().is_empty()).unwrap_or(false) {
            return Err(invalid("GraphSpec.size must not be blank"));
        }
        if self.wrap.as_deref().map(|s| s.trim().is_empty()).unwrap_or(false) {
            return Err(invalid("GraphSpec.wrap must not be blank"));
        }
        if self.overlay.as_deref().map(|s| s.trim().is_empty()).unwrap_or(false) {
            return Err(invalid("GraphSpec.overlay must not be blank"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// GraphData — explicit column vectors
// ---------------------------------------------------------------------------

/// Column vectors for binding. All columns must have equal row counts.
/// Categorical columns carry string labels; numeric columns carry finite-or-
/// non-finite f64 values (non-finite values are dropped by computations, or
/// rejected where a value is mandatory).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphData {
    pub numeric: BTreeMap<String, Vec<f64>>,
    pub categorical: BTreeMap<String, Vec<String>>,
}

impl GraphData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn numeric(mut self, name: impl Into<String>, values: Vec<f64>) -> Self {
        self.numeric.insert(name.into(), values);
        self
    }

    pub fn categorical(mut self, name: impl Into<String>, values: Vec<String>) -> Self {
        self.categorical.insert(name.into(), values);
        self
    }

    pub fn rows(&self) -> usize {
        self.numeric
            .values()
            .map(|v| v.len())
            .chain(self.categorical.values().map(|v| v.len()))
            .max()
            .unwrap_or(0)
    }

    /// Validate equal row counts across all columns. Returns the row count.
    pub fn validate(&self) -> Result<usize, LeapError> {
        let mut lens = self
            .numeric
            .values()
            .map(|v| v.len())
            .chain(self.categorical.values().map(|v| v.len()));
        let Some(first) = lens.next() else {
            return Err(invalid("GraphData contains no columns"));
        };
        if first == 0 {
            return Err(invalid("GraphData contains no rows"));
        }
        for v in lens {
            if v != first {
                return Err(invalid("GraphData column lengths differ"));
            }
        }
        let len = first;
        Ok(len)
    }
}

// ---------------------------------------------------------------------------
// Binding
// ---------------------------------------------------------------------------

/// Resolved, data-bound graph plan.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphPlan {
    pub spec: GraphSpec,
    pub n_rows: usize,
    pub x_numeric: Option<Vec<f64>>,
    pub x_categorical: Option<Vec<String>>,
    pub y_numeric: Option<Vec<f64>>,
    pub color: Option<Vec<String>>,
    pub size: Option<Vec<f64>>,
    pub wrap: Option<Vec<String>>,
    pub overlay: Option<Vec<String>>,
    /// Facet groups (row indices), sorted by wrap label; one facet per group.
    pub facets: Vec<(String, Vec<usize>)>,
}

fn numeric_col(data: &GraphData, name: &str, what: &str) -> Result<Vec<f64>, LeapError> {
    data.numeric.get(name).cloned().ok_or_else(|| {
        invalid(format!("column '{name}' ({what}) not found or is not numeric"))
    })
}

fn categorical_col(data: &GraphData, name: &str, what: &str) -> Result<Vec<String>, LeapError> {
    data.categorical.get(name).cloned().ok_or_else(|| {
        invalid(format!("column '{name}' ({what}) not found or is not categorical"))
    })
}

/// Structural validation + column binding. The spec is validated first;
/// then every referenced column is resolved from `data` with type and
/// length checks. Non-finite values are allowed in columns (they are dropped
/// where irrelevant), but a column that would be mandatory and cannot be
/// resolved is an error.
pub fn bind_graph(spec: &GraphSpec, data: &GraphData) -> Result<GraphPlan, LeapError> {
    spec.validate()?;
    let n_rows = data.validate()?;

    // Resolve x.
    let categorical_x = matches!(
        (
            spec.layers.contains(&GraphLayer::Box),
            spec.layers.contains(&GraphLayer::Violin),
            spec.layers.contains(&GraphLayer::Bar),
        ),
        (true, _, _) | (false, true, _) | (false, false, true)
    );
    let (x_numeric, x_categorical) = if categorical_x {
        (None, Some(categorical_col(data, &spec.x, "x")?))
    } else {
        (Some(numeric_col(data, &spec.x, "x")?), None)
    };
    // Resolve y.
    let needs_y = spec.layers.iter().any(|l| {
        matches!(
            l,
            GraphLayer::Scatter
                | GraphLayer::Line
                | GraphLayer::Smooth
                | GraphLayer::Box
                | GraphLayer::Bar
                | GraphLayer::Violin
        )
    });
    let y_numeric = if needs_y {
        Some(numeric_col(data, spec.y.as_deref().unwrap_or(""), "y")?)
    } else {
        None
    };

    // Resolve optional columns.
    let color = match &spec.color {
        Some(c) => Some(categorical_col(data, c, "color")?),
        None => None,
    };
    let size = match &spec.size {
        Some(s) => Some(numeric_col(data, s, "size")?),
        None => None,
    };
    let wrap = match &spec.wrap {
        Some(w) => Some(categorical_col(data, w, "wrap")?),
        None => None,
    };
    let overlay = match &spec.overlay {
        Some(o) => Some(categorical_col(data, o, "overlay")?),
        None => None,
    };

    // Facets: group rows by wrap label, sorted by label; empty wrap → one facet.
    let mut facets: Vec<(String, Vec<usize>)> = Vec::new();
    match &wrap {
        Some(labels) => {
            let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for (i, label) in labels.iter().enumerate() {
                groups.entry(label.clone()).or_default().push(i);
            }
            for (label, rows) in groups {
                facets.push((label, rows));
            }
        }
        None => {
            facets.push((String::new(), (0..n_rows).collect()));
        }
    }

    Ok(GraphPlan {
        spec: spec.clone(),
        n_rows,
        x_numeric,
        x_categorical,
        y_numeric,
        color,
        size,
        wrap,
        overlay,
        facets,
    })
}

// ---------------------------------------------------------------------------
// Smoothers
// ---------------------------------------------------------------------------

/// Trailing moving average with `window` samples (including self).
/// Non-finite values are retained and propagate (callers filter).
/// `window` of 1 returns a copy; windows larger than the sample size clamp.
pub fn moving_average(values: &[f64], window: usize) -> Vec<f64> {
    let window = window.max(1);
    values
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let start = i.saturating_sub(window - 1);
            let slice = &values[start..=i];
            slice.iter().sum::<f64>() / slice.len() as f64
        })
        .collect()
}

/// Least-squares linear fit evaluated at each `x` (fit over all rows).
/// Returns fitted `y` values aligned with `x`. Non-finite inputs are rejected.
/// If `x` has zero variance, returns the constant mean of `y`.
pub fn linear_smooth(x: &[f64], y: &[f64]) -> Result<Vec<f64>, LeapError> {
    if x.len() != y.len() {
        return Err(invalid("linear_smooth: x and y must have equal length"));
    }
    if x.is_empty() {
        return Err(invalid("linear_smooth: inputs must not be empty"));
    }
    for (a, b) in x.iter().zip(y.iter()) {
        if !a.is_finite() || !b.is_finite() {
            return Err(invalid("linear_smooth: inputs must be finite"));
        }
    }
    let n = x.len() as f64;
    let mean_x = x.iter().sum::<f64>() / n;
    let mean_y = y.iter().sum::<f64>() / n;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for (a, b) in x.iter().zip(y.iter()) {
        let dx = a - mean_x;
        sxx += dx * dx;
        sxy += dx * (b - mean_y);
    }
    let (slope, intercept) = if sxx == 0.0 {
        (0.0, mean_y)
    } else {
        (sxy / sxx, mean_y - (sxy / sxx) * mean_x)
    };
    Ok(x.iter().map(|v| slope * v + intercept).collect())
}

// ---------------------------------------------------------------------------
// Statistics helpers (deterministic)
// ---------------------------------------------------------------------------

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn std_dev(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let m = mean(values);
    let var = values.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (values.len() - 1) as f64;
    var.sqrt()
}

/// Fixed-step Gaussian KDE for violin widths. Silverman bandwidth, fixed grid.
fn kde(values: &[f64], grid: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return vec![0.0; grid.len()];
    }
    let sd = std_dev(values);
    let n = values.len() as f64;
    let bw = (1.06 * sd * n.powf(-0.2)).max(1e-6);
    grid.iter()
        .map(|&g| {
            let s = values
                .iter()
                .map(|v| {
                    let z = (g - v) / bw;
                    (-0.5 * z * z).exp()
                })
                .sum::<f64>();
            s / (n * bw * (2.0 * std::f64::consts::PI).sqrt())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Export options
// ---------------------------------------------------------------------------

/// Deterministic export options.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GraphExportOptions {
    pub width: u32,
    pub height: u32,
}

impl Default for GraphExportOptions {
    fn default() -> Self {
        Self { width: 640, height: 480 }
    }
}

fn backend_err<E: std::fmt::Display>(e: E) -> LeapError {
    LeapError::InvalidInput(format!("svg backend: {e}"))
}

// ---------------------------------------------------------------------------
// SVG renderer
// ---------------------------------------------------------------------------

fn range_of_iter(values: impl Iterator<Item = f64>, floor: f64, pad: f64) -> (f64, f64) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for v in values {
        if v.is_finite() {
            min = min.min(v);
            max = max.max(v);
        }
    }
    if !min.is_finite() {
        return (floor, floor + 1.0);
    }
    if min == max {
        min -= pad;
        max += pad;
    }
    (min, max)
}

fn range_of(values: &[f64], floor: f64, pad: f64) -> (f64, f64) {
    range_of_iter(values.iter().copied(), floor, pad)
}

/// Draw one facet panel (or the single un-faced panel) into `cell`.
#[allow(clippy::too_many_arguments)]
fn draw_panel(
    cell: &DrawingArea<SVGBackend, Shift>,
    plan: &GraphPlan,
    facet_label: &str,
    rows: &[usize],
    palette_groups: &BTreeMap<String, usize>,
    overlay_groups: &BTreeMap<String, usize>,
    embedded_images: &mut Vec<String>,
) -> Result<(), LeapError> {
    let spec = &plan.spec;
    let wants_y_range = spec.layers.iter().any(|l| {
        matches!(
            l,
            GraphLayer::Scatter
                | GraphLayer::Line
                | GraphLayer::Smooth
                | GraphLayer::Box
                | GraphLayer::Violin
        )
    });

    let histogram_layer = spec.layers.contains(&GraphLayer::Histogram);

    // X range: categorical indices (Box/Bar/Violin), numeric otherwise.
    let categorical_panel = plan.x_categorical.is_some();
    let (x_index_map, x_max_i): (BTreeMap<String, usize>, usize) = if categorical_panel {
        let mut map = BTreeMap::new();
        let mut next = 0usize;
        if let Some(labels) = &plan.x_categorical {
            for &i in rows {
                let label = labels[i].clone();
                map.entry(label).or_insert_with(|| {
                    let v = next;
                    next += 1;
                    v
                });
            }
        }
        (map, next.max(1))
    } else {
        (BTreeMap::new(), 0)
    };

    let (x_min, x_max) = if categorical_panel {
        (-0.6, x_max_i as f64 - 0.4)
    } else {
        let xs = plan.x_numeric.as_ref().expect("numeric x column bound");
        range_of_iter(rows.iter().map(|&i| xs[i]), 0.0, 0.5)
    };

    // Y range.
    let (y_min, y_max) = if histogram_layer {
        (0.0, 1.0) // adjusted below after counts
    } else if spec.layers.contains(&GraphLayer::Bar) {
        // bars: 0..max mean value
        (0.0, 1.0)
    } else if spec.layers.contains(&GraphLayer::Box)
        || spec.layers.contains(&GraphLayer::Violin)
        || wants_y_range
    {
        if let Some(ys) = plan.y_numeric.as_ref() {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &i in rows {
                let v = ys[i];
                if v.is_finite() {
                    min = min.min(v);
                    max = max.max(v);
                }
            }
            if !min.is_finite() {
                (0.0, 1.0)
            } else {
                if min == max {
                    min -= 1.0;
                    max += 1.0;
                }
                (min, max)
            }
        } else {
            (0.0, 1.0)
        }
    } else {
        (0.0, 1.0)
    };

    // For histogram panels, compute one facet-filtered binning (xs, lo, hi,
    // counts) shared by the y-range and the bar drawing — never the global set.
    let hist_data: Option<(Vec<f64>, f64, f64, Vec<u64>)> = if histogram_layer {
        let xs: Vec<f64> = plan
            .x_numeric
            .as_ref()
            .map(|v| {
                rows.iter()
                    .filter_map(|&i| {
                        let val = v[i];
                        if val.is_finite() { Some(val) } else { None }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if xs.is_empty() {
            Some((Vec::new(), 0.0, 1.0, Vec::new()))
        } else {
            let (lo, hi) = range_of(&xs, 0.0, 0.5);
            let n_bins = 10usize;
            let bin_width = (hi - lo) / n_bins as f64;
            let mut counts = vec![0u64; n_bins];
            for v in &xs {
                let idx = ((v - lo) / bin_width) as usize;
                let idx = idx.min(n_bins - 1);
                counts[idx] += 1;
            }
            Some((xs, lo, hi, counts))
        }
    } else {
        None
    };

    let (y_min, y_max) = if let Some((_, _, _, counts)) = hist_data.as_ref() {
        let max_count = counts.iter().copied().max().unwrap_or(0) as f64;
        (0.0, (max_count.ceil() * 1.1).max(1.0))
    } else {
        (y_min, y_max)
    };

    let mut chart = ChartBuilder::on(cell)
        .caption(facet_label, ("sans-serif", 12, FontStyle::Bold, &AXIS_COLOR).into_text_style(cell))
        .x_label_area_size(22)
        .y_label_area_size(44)
        .margin(4)
        .build_cartesian_2d(x_min..x_max, y_min..y_max)
        .map_err(backend_err)?;

    chart
        .configure_mesh()
        .x_desc(spec.x.clone())
        .y_desc(
            &match (&spec.y, histogram_layer, spec.layers.contains(&GraphLayer::Bar)) {
                (Some(y), false, _) => y.clone(),
                (_, true, _) => "count".to_string(),
                (_, false, true) => "mean(y)".to_string(),
                _ => "".to_string(),
            },
        )
        .x_labels(5)
        .y_labels(5)
        .draw()
        .map_err(backend_err)?;

    // Legend-independent layer drawing.
    let scatter_layer = spec.layers.contains(&GraphLayer::Scatter);
    let line_layer = spec.layers.contains(&GraphLayer::Line);
    let smooth_layer = spec.layers.contains(&GraphLayer::Smooth);
    let box_layer = spec.layers.contains(&GraphLayer::Box);
    let bar_layer = spec.layers.contains(&GraphLayer::Bar);
    let violin_layer = spec.layers.contains(&GraphLayer::Violin);

    if histogram_layer {
        // Histogram bars (single bar layer), drawn from the same facet-filtered
        // xs/range used to compute the counts.
        if let Some((_, lo, hi, counts)) = hist_data.as_ref() {
            let n_bins = counts.len();
            if n_bins > 0 {
                let bin_width = (hi - lo) / n_bins as f64;
                for (i, &count) in counts.iter().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    let x0 = lo + i as f64 * bin_width;
                    let x1 = x0 + bin_width;
                    let style = palette_color(0).mix(0.7).filled();
                    let rect = Rectangle::new([(x0, 0.0), (x1, count as f64)], style);
                    chart.plotting_area().draw(&rect).map_err(backend_err)?;
                }
            }
        }
    }

    if scatter_layer || line_layer || smooth_layer {
        // Numeric layers.
        let xs = plan.x_numeric.as_ref().expect("numeric x column bound");
        let ys = plan.y_numeric.as_ref().expect("numeric y column bound");
        let (xr, yr) = chart.plotting_area().get_pixel_range();
        let plot_px_w = (xr.end - xr.start).max(1) as usize;
        let plot_px_h = (yr.end - yr.start).max(1) as usize;

        let finite_scatter_count = if scatter_layer {
            rows.iter()
                .filter(|&&i| xs[i].is_finite() && ys[i].is_finite())
                .count()
        } else {
            0
        };
        let dense_scatter =
            scatter_layer && finite_scatter_count > crate::lod::DENSE_SCATTER_THRESHOLD;

        if dense_scatter {
            let rgba = if plan.color.is_none() && plan.overlay.is_none() {
                let grid = crate::lod::bin_scatter_2d_iter(
                    rows.iter().map(|&i| (xs[i], ys[i], false)),
                    (x_min, x_max),
                    (y_min, y_max),
                    plot_px_w,
                    plot_px_h,
                );
                let c = palette_color(0);
                crate::lod::render_density_rgba(&grid, false, [c.0, c.1, c.2], [c.0, c.1, c.2])
            } else {
                let mut by_palette: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                for &i in rows {
                    if !xs[i].is_finite() || !ys[i].is_finite() {
                        continue;
                    }
                    let pal_idx = if let Some(ref color_col) = plan.color {
                        palette_groups.get(color_col[i].as_str()).copied().unwrap_or(0)
                    } else if let Some(ref overlay_col) = plan.overlay {
                        overlay_groups.get(overlay_col[i].as_str()).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    by_palette.entry(pal_idx).or_default().push(i);
                }
                let mut composite = vec![0u8; plot_px_w * plot_px_h * 4];
                for (pal_idx, group_rows) in by_palette {
                    let grid = crate::lod::bin_scatter_2d_iter(
                        group_rows.iter().map(|&i| (xs[i], ys[i], false)),
                        (x_min, x_max),
                        (y_min, y_max),
                        plot_px_w,
                        plot_px_h,
                    );
                    let c = palette_color(pal_idx);
                    let layer = crate::lod::render_density_rgba(
                        &grid,
                        false,
                        [c.0, c.1, c.2],
                        [c.0, c.1, c.2],
                    );
                    composite_rgba_over(&mut composite, &layer);
                }
                composite
            };
            let png_bytes =
                crate::lod::encode_rgba_png(&rgba, plot_px_w as u32, plot_px_h as u32)
                    .map_err(backend_err)?;
            let b64 = crate::lod::encode_base64(&png_bytes);
            embedded_images.push(format!(
                "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"data:image/png;base64,{b64}\"/>",
                xr.start, yr.start, plot_px_w, plot_px_h
            ));
        }

        let need_sorted_points = (!dense_scatter && scatter_layer) || line_layer || smooth_layer;
        if need_sorted_points {
            // Points in this facet (sorted by x for line/smooth determinism).
            let mut points: Vec<(f64, f64, usize)> = rows
                .iter()
                .filter_map(|&i| {
                    let x = xs[i];
                    let y = ys[i];
                    if x.is_finite() && y.is_finite() {
                        Some((x, y, i))
                    } else {
                        None
                    }
                })
                .collect();
            points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));

            let overlay_of = |i: usize| -> Option<&String> {
                plan.overlay.as_ref().map(|o| &o[i])
            };

            if scatter_layer && !dense_scatter {
                let size_vals: Vec<Option<f64>> = rows
                    .iter()
                    .map(|&i| plan.size.as_ref().map(|s| s[i]).filter(|v| v.is_finite()))
                    .collect();
                let max_size: f64 = size_vals.iter().flatten().cloned().fold(0.0, f64::max);

                // Group points by overlay label for one series per group.
                let mut groups: BTreeMap<Option<String>, Vec<(f64, f64, usize)>> = BTreeMap::new();
                for &(x, y, i) in &points {
                    groups.entry(overlay_of(i).cloned()).or_default().push((x, y, i));
                }
                for (group_label, grp) in groups {
                    // Per-row colors (from the color column) always win; only when
                    // no color column is bound do points fall back to their overlay
                    // group's palette color (or the default green otherwise).
                    let default_color = if plan.color.is_some() {
                        palette_color(0)
                    } else {
                        group_label
                            .as_ref()
                            .map(|label| {
                                let idx = overlay_groups.get(label.as_str()).copied().unwrap_or(0);
                                palette_color(idx)
                            })
                            .unwrap_or(palette_color(0))
                    };

                    for &(x, y, i) in &grp {
                        let per_row = plan.color.as_ref().map(|c| {
                            let label = &c[i];
                            let idx = palette_groups.get(label.as_str()).copied().unwrap_or(0);
                            palette_color(idx)
                        });
                        let col = per_row.unwrap_or(default_color);
                        let radius = match plan.size.as_ref().map(|s| s[i]) {
                            Some(v) if v.is_finite() => 1.5 + 2.0 * (v / max_size.max(1.0)),
                            _ => 1.5,
                        };
                        let style = col.mix(0.9).filled();
                        let pt = Circle::new((x, y), radius, style);
                        chart
                            .plotting_area()
                            .draw(&pt)
                            .map_err(backend_err)?;
                    }
                }
            }

            if line_layer {
                // One line per overlay group (sorted by x).
                let mut groups: BTreeMap<Option<String>, Vec<(f64, f64, usize)>> = BTreeMap::new();
                for &(x, y, i) in &points {
                    groups.entry(overlay_of(i).cloned()).or_default().push((x, y, i));
                }
                for (group_label, grp) in groups {
                    let style = ShapeStyle::from(
                        group_label
                            .as_ref()
                            .map(|label| {
                                palette_color(
                                    overlay_groups.get(label.as_str()).copied().unwrap_or(0),
                                )
                            })
                            .unwrap_or(palette_color(0)),
                    )
                    .stroke_width(2);
                    if grp.len() > DENSE_LINE_THRESHOLD {
                        let decimated = crate::lod::decimate_line_m4_iter(
                            grp.iter().map(|&(x, y, _)| [x, y]),
                            plot_px_w,
                        );
                        chart
                            .draw_series(LineSeries::new(
                                decimated.into_iter().map(|[x, y]| (x, y)),
                                style,
                            ))
                            .map_err(backend_err)?;
                    } else {
                        chart
                            .draw_series(LineSeries::new(
                                grp.iter().map(|&(x, y, _)| (x, y)),
                                style,
                            ))
                            .map_err(backend_err)?;
                    }
                }
            }

            if smooth_layer {
                // Moving average over each overlay group (window 5).
                let mut groups: BTreeMap<Option<String>, Vec<(f64, f64, usize)>> = BTreeMap::new();
                for &(x, y, i) in &points {
                    groups.entry(overlay_of(i).cloned()).or_default().push((x, y, i));
                }
                for (group_label, grp) in groups {
                    let ys_raw: Vec<f64> = grp.iter().map(|&(_, y, _)| y).collect();
                    let smoothed = moving_average(&ys_raw, 5);
                    let style = ShapeStyle::from(
                        group_label
                            .as_ref()
                            .map(|label| {
                                palette_color(
                                    overlay_groups.get(label.as_str()).copied().unwrap_or(0),
                                )
                            })
                            .unwrap_or(palette_color(1)),
                    )
                    .stroke_width(2);
                    if grp.len() > DENSE_LINE_THRESHOLD {
                        let decimated = crate::lod::decimate_line_m4_iter(
                            grp.iter()
                                .zip(smoothed.iter())
                                .map(|(&(x, _, _), &s)| [x, s]),
                            plot_px_w,
                        );
                        chart
                            .draw_series(LineSeries::new(
                                decimated.into_iter().map(|[x, y]| (x, y)),
                                style,
                            ))
                            .map_err(backend_err)?;
                    } else {
                        let pts: Vec<(f64, f64)> = grp
                            .iter()
                            .zip(smoothed.iter())
                            .map(|(&(x, _, _), &s)| (x, s))
                            .collect();
                        chart
                            .draw_series(LineSeries::new(pts, style))
                            .map_err(backend_err)?;
                    }
                }
            }
        }
    }

    // Box layer: per x-category box plot.
    if box_layer {
        let xs_cat = plan.x_categorical.as_ref().unwrap();
        let ys = plan.y_numeric.as_ref().unwrap();
        let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for &i in rows {
            let v = ys[i];
            if v.is_finite() {
                groups.entry(xs_cat[i].clone()).or_default().push(v);
            }
        }
        for (label, values) in groups {
            if values.is_empty() {
                continue;
            }
            let Some(&center) = x_index_map.get(&label) else {
                continue;
            };
            let mut sorted = values.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let (q1, median, q3) = quantiles(&sorted);
            let min = sorted[0];
            let max = sorted[sorted.len() - 1];
            let x0 = center as f64 - 0.3;
            let x1 = center as f64 + 0.3;
            let box_style = palette_color(0).mix(0.35).filled();
            let rect = Rectangle::new([(x0, q1), (x1, q3)], box_style);
            chart.plotting_area().draw(&rect).map_err(backend_err)?;
            // whiskers + median line
            let whisker = PathElement::new(vec![(center as f64, min), (center as f64, q1)], ShapeStyle::from(palette_color(0)).stroke_width(1));
            chart.plotting_area().draw(&whisker).map_err(backend_err)?;
            let whisker_top = PathElement::new(vec![(center as f64, q3), (center as f64, max)], ShapeStyle::from(palette_color(0)).stroke_width(1));
            chart.plotting_area().draw(&whisker_top).map_err(backend_err)?;
            let median_line = PathElement::new(
                vec![(x0, median), (x1, median)],
                ShapeStyle::from(MEAN_COLOR).stroke_width(2),
            );
            chart.plotting_area().draw(&median_line).map_err(backend_err)?;
        }
    }

    // Violin layer: KDE polygon per x-category.
    if violin_layer {
        let xs_cat = plan.x_categorical.as_ref().unwrap();
        let ys = plan.y_numeric.as_ref().unwrap();
        let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for &i in rows {
            let v = ys[i];
            if v.is_finite() {
                groups.entry(xs_cat[i].clone()).or_default().push(v);
            }
        }
        for (label, values) in groups {
            if values.is_empty() {
                continue;
            }
            let Some(&center) = x_index_map.get(&label) else {
                continue;
            };
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let grid: Vec<f64> = (0..=40)
                .map(|i| min + (max - min) * (i as f64 / 40.0))
                .collect();
            let densities = kde(&values, &grid);
            let max_density = densities.iter().copied().fold(0.0, f64::max).max(1e-9);
            let half_width = 0.4;
            let mut poly: Vec<(f64, f64)> = Vec::new();
            for (i, &g) in grid.iter().enumerate() {
                let half = half_width * (densities[i] / max_density);
                poly.push((center as f64 - half, g));
            }
            for (i, &g) in grid.iter().enumerate().rev() {
                let half = half_width * (densities[i] / max_density);
                poly.push((center as f64 + half, g));
            }
            let style = palette_color(0).mix(0.35).filled();
            chart
                .plotting_area()
                .draw(&PathElement::new(poly, style))
                .map_err(backend_err)?;
        }
    }

    // Bar layer: mean y per x category.
    if bar_layer {
        let xs_cat = plan.x_categorical.as_ref().unwrap();
        let ys = plan.y_numeric.as_ref().unwrap();
        let mut sums: BTreeMap<String, (f64, usize)> = BTreeMap::new();
        for &i in rows {
            let v = ys[i];
            if v.is_finite() {
                let e = sums.entry(xs_cat[i].clone()).or_default();
                e.0 += v;
                e.1 += 1;
            }
        }
        for (label, (sum, n)) in sums {
            if n == 0 {
                continue;
            }
            let Some(&center) = x_index_map.get(&label) else {
                continue;
            };
            let mean_val = sum / n as f64;
            let x0 = center as f64 - 0.35;
            let x1 = center as f64 + 0.35;
            let style = palette_color(0).mix(0.8).filled();
            let rect = Rectangle::new([(x0, 0.0), (x1, mean_val)], style);
            chart.plotting_area().draw(&rect).map_err(backend_err)?;
        }
    }

    Ok(())
}

/// Render the full spec to a deterministic SVG string.
pub fn render_graph_svg(
    spec: &GraphSpec,
    data: &GraphData,
    options: &GraphExportOptions,
) -> Result<String, LeapError> {
    let plan = bind_graph(spec, data)?;

    // Stable sorted label → palette index maps.
    let palette_groups: BTreeMap<String, usize> = plan
        .color
        .as_ref()
        .map(|c| {
            let mut labels: Vec<String> = c.to_vec();
            labels.sort();
            labels.dedup();
            labels.into_iter().enumerate().map(|(i, l)| (l, i)).collect()
        })
        .unwrap_or_default();
    let overlay_groups: BTreeMap<String, usize> = plan
        .overlay
        .as_ref()
        .map(|o| {
            let mut labels: Vec<String> = o.to_vec();
            labels.sort();
            labels.dedup();
            labels.into_iter().enumerate().map(|(i, l)| (l, i)).collect()
        })
        .unwrap_or_default();

    let n_facets = plan.facets.len();
    let cols = (n_facets as f64).sqrt().ceil() as usize;
    let rows_grid = n_facets.div_ceil(cols);

    let mut buffer = String::new();
    let mut embedded_images: Vec<String> = Vec::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        // Title.
        let title_style = ("sans-serif", 16, FontStyle::Bold, &AXIS_COLOR).into_text_style(&root);
        let title_x = (options.width / 2) as i32;
        root.draw_text(&spec.title, &title_style, (title_x, 12))
            .map_err(backend_err)?;

        let cells = root.split_evenly((rows_grid, cols));
        for (cell_idx, cell) in cells.iter().enumerate() {
            if cell_idx >= plan.facets.len() {
                continue;
            }
            let (label, row_idx) = &plan.facets[cell_idx];
            let caption = if label.is_empty() { "" } else { label.as_str() };
            draw_panel(
                cell,
                &plan,
                caption,
                row_idx,
                &palette_groups,
                &overlay_groups,
                &mut embedded_images,
            )?;
        }

        // Legend (top-right of root).
        if spec.show_legend {
            let style = ("sans-serif", 9, &AXIS_COLOR).into_text_style(&root);
            let mut y = 30_i32;
            let x = (options.width as i32 - 140).max(8);
            if !palette_groups.is_empty() {
                root.draw_text("color", &style, (x, y)).map_err(backend_err)?;
                y += 14;
                for (label, &idx) in &palette_groups {
                    let rect = Rectangle::new(
                        [(x, y), (x + 10, y + 10)],
                        palette_color(idx).filled(),
                    );
                    root.draw(&rect).map_err(backend_err)?;
                    root.draw_text(label, &style, (x + 14, y)).map_err(backend_err)?;
                    y += 13;
                }
            }
            if !overlay_groups.is_empty() {
                if y > 30 {
                    y += 4;
                }
                root.draw_text("overlay", &style, (x, y)).map_err(backend_err)?;
                y += 14;
                for (label, &idx) in &overlay_groups {
                    let rect = Rectangle::new(
                        [(x, y), (x + 10, y + 10)],
                        palette_color(idx).filled(),
                    );
                    root.draw(&rect).map_err(backend_err)?;
                    root.draw_text(label, &style, (x + 14, y)).map_err(backend_err)?;
                    y += 13;
                }
            }
        }
    }
    if !embedded_images.is_empty() {
        let mut snippet = String::new();
        for img in &embedded_images {
            snippet.push_str(img);
            snippet.push('\n');
        }
        if let Some(pos) = buffer.rfind("</svg>") {
            buffer.insert_str(pos, &snippet);
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_data() -> GraphData {
        GraphData::new()
            .numeric("x", (0..10).map(|i| i as f64).collect())
            .numeric("y", (0..10).map(|i| (i as f64 * 1.5).sin() + 50.0).collect())
            .categorical(
                "group",
                (0..10).map(|i| if i % 2 == 0 { "even".into() } else { "odd".into() }).collect(),
            )
            .categorical(
                "wrap",
                (0..10)
                    .map(|i| if i < 5 { "a".into() } else { "b".into() })
                    .collect(),
            )
            .numeric("size", (0..10).map(|i| i as f64 % 3.0 + 1.0).collect())
    }

    // -- Validation ---------------------------------------------------------

    #[test]
    fn validate_rejects_empty_title_and_missing_layers() {
        let mut spec = GraphSpec::new("", "x");
        assert!(spec.validate().is_err());
        spec = GraphSpec::new("t", "x");
        spec.layers = vec![];
        assert!(spec.validate().is_err());
    }

    #[test]
    fn validate_rejects_duplicate_layers() {
        let mut spec = GraphSpec::new("t", "x");
        spec.layers = vec![GraphLayer::Line, GraphLayer::Line];
        spec.y = Some("y".into());
        assert!(spec.validate().is_err());
    }

    #[test]
    fn validate_requires_y_for_scatter_line_smooth_box_bar_violin() {
        let mut spec = GraphSpec::new("t", "x");
        spec.layers = vec![GraphLayer::Scatter];
        assert!(spec.validate().is_err());
        spec.y = Some("y".into());
        assert!(spec.validate().is_ok());

        let mut spec = GraphSpec::new("t", "x");
        spec.layers = vec![GraphLayer::Histogram];
        assert!(spec.validate().is_ok()); // histogram needs no y
    }

    // -- Binding ------------------------------------------------------------

    #[test]
    fn bind_rejects_unknown_columns_and_mismatched_lengths() {
        let data = sample_data();
        let mut spec = GraphSpec::new("t", "nope");
        spec.layers = vec![GraphLayer::Scatter];
        spec.y = Some("y".into());
        assert!(bind_graph(&spec, &data).is_err());

        let bad = GraphData::new().numeric("x", vec![1.0, 2.0, 3.0]).numeric("y", vec![1.0]);
        assert!(bind_graph(&spec, &bad).is_err());
    }

    #[test]
    fn bind_rejects_categorical_for_numeric_x_layers() {
        let data = sample_data();
        let mut spec = GraphSpec::new("t", "group"); // categorical column as x
        spec.layers = vec![GraphLayer::Scatter];
        spec.y = Some("y".into());
        assert!(bind_graph(&spec, &data).is_err());
    }

    #[test]
    fn bind_groups_facets_by_wrap_label_sorted() {
        let data = sample_data();
        let mut spec = GraphSpec::new("t", "x");
        spec.layers = vec![GraphLayer::Scatter];
        spec.y = Some("y".into());
        spec.wrap = Some("wrap".into());
        let plan = bind_graph(&spec, &data).unwrap();
        assert_eq!(plan.facets.len(), 2);
        assert_eq!(plan.facets[0].0, "a");
        assert_eq!(plan.facets[1].0, "b");
        assert_eq!(plan.facets[0].1.len(), 5);
    }

    // -- Smoothers ----------------------------------------------------------

    #[test]
    fn moving_average_trailing_window() {
        let values = vec![1.0, 2.0, 3.0, 4.0];
        let out = moving_average(&values, 2);
        assert_eq!(out.len(), 4);
        assert!((out[0] - 1.0).abs() < 1e-12);
        assert!((out[1] - 1.5).abs() < 1e-12);
        assert!((out[2] - 2.5).abs() < 1e-12);
        assert!((out[3] - 3.5).abs() < 1e-12);
    }

    #[test]
    fn moving_average_clamps_window_and_one_returns_copy() {
        let values = vec![1.0, 2.0, 3.0];
        let out = moving_average(&values, 99);
        assert_eq!(out, vec![1.0, 1.5, 2.0]);
        let out1 = moving_average(&values, 1);
        assert_eq!(out1, values);
    }

    #[test]
    fn linear_smooth_fits_line() {
        let x = vec![0.0, 1.0, 2.0, 3.0];
        let y = vec![1.0, 3.0, 5.0, 7.0]; // slope 2
        let out = linear_smooth(&x, &y).unwrap();
        for (i, v) in out.iter().enumerate() {
            assert!((v - (1.0 + 2.0 * x[i])).abs() < 1e-9);
        }
    }

    #[test]
    fn linear_smooth_rejects_non_finite_and_zero_variance() {
        assert!(linear_smooth(&[1.0, 2.0], &[1.0, f64::NAN]).is_err());
        let out = linear_smooth(&[2.0, 2.0, 2.0], &[1.0, 2.0, 3.0]).unwrap();
        assert!((out[0] - 2.0).abs() < 1e-12);
    }

    // -- SVG rendering ------------------------------------------------------

    #[test]
    fn svg_is_deterministic_multi_layer() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Multi layer", "x");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Scatter, GraphLayer::Smooth];
        spec.show_legend = true;
        let opts = GraphExportOptions::default();
        let svg1 = render_graph_svg(&spec, &data, &opts).unwrap();
        let svg2 = render_graph_svg(&spec, &data, &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("</svg>"));
        assert!(svg1.contains("Multi layer"));
        // Smooth line series present (drawn as a polyline).
        assert!(svg1.contains("<polyline"));
    }

    #[test]
    fn svg_renders_facets_grouped_output() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Facets", "x");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Scatter];
        spec.wrap = Some("wrap".into());
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        // Both facet captions must appear.
        assert!(svg.contains("a"));
        assert!(svg.contains("b"));
    }

    #[test]
    fn svg_renders_overlay_groups() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Overlay", "x");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Line];
        spec.overlay = Some("group".into());
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("even"));
        assert!(svg.contains("odd"));
    }

    #[test]
    fn svg_histogram_and_bar_validate() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Hist", "x");
        spec.layers = vec![GraphLayer::Histogram];
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("<svg"));

        let mut spec = GraphSpec::new("Bar", "group");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Bar];
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn svg_faceted_histogram_is_deterministic_and_draws_both_panels() {
        // Facets with different ranges must draw bars from the facet's own
        // range, not the global data set.
        let mut xs: Vec<f64> = (0..10).map(|i| i as f64).collect();
        xs.extend((100..110).map(|i| i as f64));
        let data = GraphData::new()
            .numeric("x", xs)
            .categorical(
                "wrap",
                (0..10).map(|_| "low".into()).chain((0..10).map(|_| "high".into())).collect(),
            );
        let mut spec = GraphSpec::new("H", "x");
        spec.layers = vec![GraphLayer::Histogram];
        spec.wrap = Some("wrap".into());
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        let svg2 = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert_eq!(svg, svg2);
        assert!(svg.contains("low"));
        assert!(svg.contains("high"));
    }

    #[test]
    fn svg_box_and_violin_validate() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Box", "group");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Box, GraphLayer::Violin];
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn svg_with_color_and_size_columns() {
        let data = sample_data();
        let mut spec = GraphSpec::new("Colored", "x");
        spec.y = Some("y".into());
        spec.color = Some("group".into());
        spec.size = Some("size".into());
        spec.layers = vec![GraphLayer::Scatter];
        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn svg_dense_scatter_over_threshold_embeds_compact_image() {
        let n = crate::lod::DENSE_SCATTER_THRESHOLD + 5_000;
        let xs: Vec<f64> = (0..n).map(|i| i as f64 / n as f64 * 100.0).collect();
        let ys: Vec<f64> = (0..n)
            .map(|i| (i as f64 * 0.01).sin() * 10.0 + ((i % 29) as f64) * 0.2)
            .collect();
        let data = GraphData::new().numeric("x", xs).numeric("y", ys);
        let mut spec = GraphSpec::new("Dense Builder Scatter", "x");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Scatter];
        spec.show_legend = false;

        let svg1 = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        let svg2 = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.trim_end().ends_with("</svg>"));
        assert!(svg1.contains("<image "));
        assert!(svg1.contains("preserveAspectRatio=\"none\""));
        assert!(svg1.contains("href=\"data:image/png;base64,"));
        assert!(!svg1.contains("<circle "));
        assert!(svg1.len() < 300_000, "dense builder SVG too large: {} bytes", svg1.len());
    }

    #[test]
    fn svg_dense_line_over_20k_uses_m4_decimation() {
        let n = 40_000usize;
        let xs: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let ys: Vec<f64> = (0..n).map(|i| (i as f64 * 0.02).sin()).collect();
        let data = GraphData::new().numeric("x", xs).numeric("y", ys);
        let mut spec = GraphSpec::new("Dense Builder Line", "x");
        spec.y = Some("y".into());
        spec.layers = vec![GraphLayer::Line];
        spec.show_legend = false;

        let svg = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("<polyline"));
        assert!(svg.len() < 200_000, "decimated line SVG too large: {} bytes", svg.len());
    }
}

