//! LEAP DOE plot renderers (GPL-3.0-or-later).
//!
//! Deterministic SVG renderers for design-of-experiments diagnostics:
//!
//! * [`render_effects_pareto_svg`] — sorted horizontal bar chart of
//!   standardized effects with a Lenth/alpha critical reference line.
//! * [`render_interaction_svg`] — 2-factor interaction & main-effects line
//!   plot (one line per level of the second factor, x = first factor levels).
//! * [`render_rsm_contour_svg`] — 2D filled/iso contour grid over coded (or
//!   natural, via the grid's own ranges) x1/x2 with a stationary-point marker.
//! * [`render_desirability_profiler_svg`] — multi-column profiler grid of
//!   predicted response curves plus a bottom composite desirability D row with
//!   optimal vertical crosshairs.
//!
//! All output is byte-for-byte deterministic for identical inputs: no
//! timestamps, no randomness, no external state.

use plotters::chart::ChartBuilder;
use plotters::coord::Shift;
use plotters::element::{Circle, DashedPathElement, PathElement, Rectangle};
use plotters::prelude::*;
use plotters::style::{FontStyle, RGBColor};
use plotters::series::{LineSeries, PointSeries};

use leap_core::{DesirabilityGoal, DesirabilitySpec};

/// Errors produced by DOE SVG rendering.
#[derive(Debug, thiserror::Error)]
pub enum DoePlotError {
    #[error("no data points to render")]
    EmptyData,
    #[error("invalid spec: {0}")]
    InvalidSpec(String),
    #[error("backend error: {0}")]
    Backend(String),
}

fn backend_err<E: std::fmt::Display>(e: E) -> DoePlotError {
    DoePlotError::Backend(e.to_string())
}

/// Options shared by the DOE renderers.
#[derive(Debug, Clone, PartialEq)]
pub struct DoePlotOptions {
    pub width: u32,
    pub height: u32,
    pub title: String,
}

impl Default for DoePlotOptions {
    fn default() -> Self {
        Self { width: 640, height: 480, title: String::new() }
    }
}

// Styling — fixed so output is byte-identical across runs and machines.
const BAR_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue
const SIGNIFICANT_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red
const CRITICAL_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);
const AXIS_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);
const LEGEND_COLOR: RGBColor = RGBColor(0x33, 0x33, 0x33);

const SERIES_COLORS: [RGBColor; 6] = [
    RGBColor(0x33, 0x66, 0xbb), // blue
    RGBColor(0xcc, 0x55, 0x22), // orange/red
    RGBColor(0x22, 0x88, 0x44), // green
    RGBColor(0x88, 0x33, 0xcc), // purple
    RGBColor(0xcc, 0x22, 0x88), // magenta
    RGBColor(0xcc, 0x88, 0x00), // amber
];

fn series_color(i: usize) -> RGBColor {
    SERIES_COLORS[i % SERIES_COLORS.len()]
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Standard normal CDF via the Abramowitz & Stegun erf approximation.
fn erf_approx(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0
        - (0.254829592 * t
            - 0.284496736 * t * t
            + 1.421413741 * t * t * t
            - 1.453152027 * t * t * t * t
            + 1.061405429 * t * t * t * t * t)
            * (-x * x).exp();
    if x < 0.0 {
        -y
    } else {
        y
    }
}

/// Standard normal CDF at `x`.
fn normal_cdf(x: f64) -> f64 {
    if !x.is_finite() {
        if x > 0.0 { return 1.0; } else if x < 0.0 { return 0.0; } else { return f64::NAN; }
    }
    0.5 * (1.0 + erf_approx(x / std::f64::consts::SQRT_2))
}

fn normal_pdf(x: f64) -> f64 {
    ( -0.5 * x * x).exp() / (std::f64::consts::SQRT_2 * std::f64::consts::PI.sqrt())
}

/// Inverse standard normal CDF at `p`. Deterministic: bisection on [-10, 10]
/// followed by a Newton polish. No external crate dependency.
fn inverse_normal_cdf(p: f64) -> f64 {
    if p <= 0.0 || p >= 1.0 {
        return f64::NAN;
    }
    let (mut lo, mut hi) = (-10.0, 10.0);
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if normal_cdf(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut x = 0.5 * (lo + hi);
    for _ in 0..10 {
        let f = normal_cdf(x) - p;
        let u = normal_pdf(x);
        if u == 0.0 {
            break;
        }
        x -= f / u;
    }
    x
}

/// Lenth's estimate of the noise standard deviation from the absolute
/// standardized effects: sigma = median(|effects|) / 0.6745.
pub fn lenth_sigma(effects: &[f64]) -> f64 {
    let mut abs: Vec<f64> = effects.iter().copied().filter(|v| v.is_finite()).map(|v| v.abs()).collect();
    if abs.is_empty() {
        return 0.0;
    }
    abs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = abs.len();
    let median = if n % 2 == 1 {
        abs[n / 2]
    } else {
        (abs[n / 2 - 1] + abs[n / 2]) / 2.0
    };
    median / 0.6744897501960817
}

/// Two-sided critical value used for the effects Pareto reference line:
/// sigma_Lenth * z_{1 - alpha/2}.
pub fn lenth_critical(effects: &[f64], alpha: f64) -> f64 {
    let sigma = lenth_sigma(effects);
    let z = inverse_normal_cdf(1.0 - alpha / 2.0);
    sigma * z
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn title_style<'a>(root: &'a DrawingArea<SVGBackend, Shift>) -> plotters::style::TextStyle<'a> {
    ("sans-serif", 16, FontStyle::Bold, &AXIS_COLOR).into_text_style(root)
}

fn fill_color_for(t: f64) -> RGBColor {
    // 3-stop gradient: deep blue -> pale yellow -> red.
    let t = clamp01(t);
    let (r0, g0, b0, r1, g1, b1, u) = if t < 0.5 {
        (0x31, 0x36, 0x95, 0xfc, 0xff, 0xa4, t / 0.5)
    } else {
        (0xfc, 0xff, 0xa4, 0xd7, 0x30, 0x27, (t - 0.5) / 0.5)
    };
    let r = (r0 as f64 + (r1 as f64 - r0 as f64) * u).round() as u8;
    let g = (g0 as f64 + (g1 as f64 - g0 as f64) * u).round() as u8;
    let b = (b0 as f64 + (b1 as f64 - b0 as f64) * u).round() as u8;
    RGBColor(r, g, b)
}

// ---------------------------------------------------------------------------
// 1. Effects Pareto
// ---------------------------------------------------------------------------

/// One standardized effect (term label + standardized coefficient).
#[derive(Debug, Clone, PartialEq)]
pub struct EffectTerm {
    pub name: String,
    pub standardized: f64,
}

/// Sorted horizontal bar chart of standardized effects with a Lenth/alpha
/// critical reference line. Effects are sorted ascending (smallest at the
/// bottom, largest at the top) with ties broken by name for determinism.
pub fn render_effects_pareto_svg(
    effects: &[EffectTerm],
    alpha: f64,
    options: &DoePlotOptions,
) -> Result<String, DoePlotError> {
    if !(alpha > 0.0 && alpha < 1.0) {
        return Err(DoePlotError::InvalidSpec(format!("alpha must be in (0, 1), got {alpha}")));
    }
    let mut rows: Vec<EffectTerm> = effects
        .iter()
        .filter(|e| e.standardized.is_finite())
        .cloned()
        .collect();
    if rows.is_empty() {
        return Err(DoePlotError::EmptyData);
    }
    rows.sort_by(|a, b| {
        a.standardized
            .partial_cmp(&b.standardized)
            .unwrap()
            .then_with(|| a.name.cmp(&b.name))
    });

    let values: Vec<f64> = rows.iter().map(|r| r.standardized).collect();
    let critical = lenth_critical(&values, alpha);
    let max_eff = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let min_eff = values.iter().cloned().fold(f64::INFINITY, f64::min);

    let n = rows.len() as f64;
    let y_min = -0.5;
    let y_max = n - 0.5;
    let x_max = max_eff.max(critical).max(1e-9) * 1.15;
    let x_min = min_eff.min(0.0);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let style_title = title_style(&root);
        let title = if options.title.is_empty() { "Standardized effects (Pareto)" } else { options.title.as_str() };
        root.draw_text(title, &style_title, (8, 6)).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .x_label_area_size(34)
            .y_label_area_size(140)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc("standardized effect")
            .y_labels(rows.len())
            .y_label_formatter(&|v: &f64| {
                let i = (*v as i32).clamp(0, rows.len() as i32 - 1) as usize;
                rows[i].name.clone()
            })
            .x_labels(5)
            .draw()
            .map_err(backend_err)?;

        for (i, row) in rows.iter().enumerate() {
            let y = i as f64;
            let effect = row.standardized;
            let (x0, x1) = if effect >= 0.0 { (0.0, effect) } else { (effect, 0.0) };
            let is_significant = effect.abs() >= critical;
            let style = if is_significant {
                ShapeStyle::from(SIGNIFICANT_COLOR).filled().stroke_width(1)
            } else {
                ShapeStyle::from(BAR_COLOR).filled().stroke_width(1)
            };
            let rect = Rectangle::new([(x0, y - 0.35), (x1, y + 0.35)], style);
            chart.plotting_area().draw(&rect).map_err(backend_err)?;
        }

        // Critical reference line (vertical, dashed).
        let critical_path = DashedPathElement::new(
            vec![(critical, y_min), (critical, y_max)],
            6,
            4,
            ShapeStyle::from(CRITICAL_COLOR).stroke_width(2),
        );
        chart.plotting_area().draw(&critical_path).map_err(backend_err)?;
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 2. Interaction plot
// ---------------------------------------------------------------------------

/// One line series of an interaction plot: `label` is the level of the second
/// factor, `y[i]` is the response at the `i`-th level of the first factor.
#[derive(Debug, Clone, PartialEq)]
pub struct InteractionSeries {
    pub label: String,
    pub y: Vec<f64>,
}

/// 2-factor interaction & main-effects line plot. X is the first factor's
/// levels (categorical); one line per level of the second factor.
pub fn render_interaction_svg(
    x_categories: &[String],
    series: &[InteractionSeries],
    x_title: &str,
    y_title: &str,
    options: &DoePlotOptions,
) -> Result<String, DoePlotError> {
    if x_categories.is_empty() {
        return Err(DoePlotError::EmptyData);
    }
    if series.is_empty() {
        return Err(DoePlotError::EmptyData);
    }
    for s in series {
        if s.y.len() != x_categories.len() {
            return Err(DoePlotError::InvalidSpec(format!(
                "series '{}' has {} points but {} x categories",
                s.label,
                s.y.len(),
                x_categories.len()
            )));
        }
        if s.y.iter().any(|v| !v.is_finite()) {
            return Err(DoePlotError::InvalidSpec(format!(
                "series '{}' contains non-finite values",
                s.label
            )));
        }
    }

    let n = x_categories.len();
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for s in series {
        for &v in &s.y {
            y_min = y_min.min(v);
            y_max = y_max.max(v);
        }
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }
    let pad = (y_max - y_min) * 0.1;
    y_min -= pad;
    y_max += pad;

    let x_range = if n == 1 {
        -0.5..0.5
    } else {
        -0.35..(n as f64 - 1.0 + 0.35)
    };

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let style_title = title_style(&root);
        let title = if options.title.is_empty() { "Interaction plot" } else { options.title.as_str() };
        root.draw_text(title, &style_title, (8, 6)).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .x_label_area_size(30)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_range, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(x_title)
            .y_desc(y_title)
            .x_labels(n)
            .x_label_formatter(&|v: &f64| {
                let i = (*v).round() as usize;
                if i < x_categories.len() {
                    x_categories[i].clone()
                } else {
                    String::new()
                }
            })
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        for (si, s) in series.iter().enumerate() {
            let color = series_color(si);
            let points: Vec<(f64, f64)> = s.y.iter().enumerate().map(|(i, &v)| (i as f64, v)).collect();
            let line_style = ShapeStyle::from(color).stroke_width(2);
            chart
                .draw_series(LineSeries::new(points.iter().copied(), line_style))
                .map_err(backend_err)?;
            chart
                .draw_series(PointSeries::of_element(
                    points.iter().copied(),
                    2.5,
                    color.filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
        }

        // Legend with series labels.
        let legend_style = ("sans-serif", 9, &LEGEND_COLOR).into_text_style(&root);
        let mut y = 26_i32;
        let x = (options.width as i32 - 176).max(8);
        root.draw_text("Second factor level", &legend_style, (x, y)).map_err(backend_err)?;
        y += 16;
        for (si, s) in series.iter().enumerate() {
            let color = series_color(si);
            let rect = Rectangle::new(
                [(x, y), (x + 14, y + 10)],
                ShapeStyle::from(color).stroke_width(1),
            );
            root.draw(&rect).map_err(backend_err)?;
            root.draw_text(&s.label, &legend_style, (x + 20, y)).map_err(backend_err)?;
            y += 15;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 3. RSM contour grid
// ---------------------------------------------------------------------------

/// A regular 2D grid of predicted responses over (x1, x2), row-major with
/// row 0 at the bottom (lowest y). `values.len()` must equal `nx * ny`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContourGrid {
    pub x_range: (f64, f64),
    pub y_range: (f64, f64),
    pub nx: usize,
    pub ny: usize,
    pub values: Vec<f64>,
}

impl ContourGrid {
    pub fn validate(&self) -> Result<(), DoePlotError> {
        let (x_min, x_max) = self.x_range;
        let (y_min, y_max) = self.y_range;
        if !(x_min.is_finite() && x_max.is_finite() && x_min < x_max) {
            return Err(DoePlotError::InvalidSpec("x_range must be finite with min < max".into()));
        }
        if !(y_min.is_finite() && y_max.is_finite() && y_min < y_max) {
            return Err(DoePlotError::InvalidSpec("y_range must be finite with min < max".into()));
        }
        if self.nx < 1 || self.ny < 1 {
            return Err(DoePlotError::InvalidSpec("grid dimensions must be >= 1".into()));
        }
        if self.values.len() != self.nx * self.ny {
            return Err(DoePlotError::InvalidSpec(format!(
                "values.len() ({}) must equal nx*ny ({})",
                self.values.len(),
                self.nx * self.ny
            )));
        }
        Ok(())
    }

    /// True when the stationary point falls inside the grid's x/y ranges.
    pub fn stationary_in_range(&self, stationary: (f64, f64)) -> bool {
        let (sx, sy) = stationary;
        sx >= self.x_range.0 && sx <= self.x_range.1 && sy >= self.y_range.0 && sy <= self.y_range.1
    }
}

/// Filled 2D contour grid over coded/natural (x1, x2) with an optional
/// stationary-point marker. No contour lines: each grid cell is filled with a
/// color interpolated from the grid's min/max values.
pub fn render_rsm_contour_svg(
    grid: &ContourGrid,
    stationary: Option<(f64, f64)>,
    x_title: &str,
    y_title: &str,
    options: &DoePlotOptions,
) -> Result<String, DoePlotError> {
    grid.validate()?;
    let finite: Vec<f64> = grid.values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return Err(DoePlotError::EmptyData);
    }
    let v_min = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let v_max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let v_span = (v_max - v_min).max(1e-12);

    let (x_min, x_max) = grid.x_range;
    let (y_min, y_max) = grid.y_range;
    let dx = (x_max - x_min) / grid.nx as f64;
    let dy = (y_max - y_min) / grid.ny as f64;

    if let Some((sx, sy)) = stationary {
        if !grid.stationary_in_range((sx, sy)) {
            return Err(DoePlotError::InvalidSpec(format!(
                "stationary point ({sx}, {sy}) is outside the grid ranges"
            )));
        }
    }

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let style_title = title_style(&root);
        let title = if options.title.is_empty() { "RSM contour" } else { options.title.as_str() };
        root.draw_text(title, &style_title, (8, 6)).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .x_label_area_size(30)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(x_title)
            .y_desc(y_title)
            .x_labels(5)
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        for j in 0..grid.ny {
            for i in 0..grid.nx {
                let idx = j * grid.nx + i;
                let Some(&v) = grid.values.get(idx) else { continue };
                if !v.is_finite() {
                    continue;
                }
                let t = (v - v_min) / v_span;
                let color = fill_color_for(t);
                let x0 = x_min + i as f64 * dx;
                let x1 = x0 + dx;
                let y0 = y_min + j as f64 * dy;
                let y1 = y0 + dy;
                let rect = Rectangle::new([(x0, y0), (x1, y1)], ShapeStyle::from(color).filled());
                chart.plotting_area().draw(&rect).map_err(backend_err)?;
            }
        }

        if let Some((sx, sy)) = stationary {
            let marker_style = ShapeStyle::from(SIGNIFICANT_COLOR).filled().stroke_width(2);
            let circle = Circle::new((sx, sy), 6, marker_style);
            chart.plotting_area().draw(&circle).map_err(backend_err)?;
            let cross_style = ShapeStyle::from(RGBColor(0x1a, 0x1a, 0x1a)).stroke_width(1);
            let cross = PathElement::new(
                vec![(sx - dx * 0.18, sy), (sx + dx * 0.18, sy)],
                cross_style,
            );
            let cross_v = PathElement::new(
                vec![(sx, sy - dy * 0.18), (sx, sy + dy * 0.18)],
                cross_style,
            );
            chart.plotting_area().draw(&cross).map_err(backend_err)?;
            chart.plotting_area().draw(&cross_v).map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 4. Desirability profiler
// ---------------------------------------------------------------------------

/// One response panel in the profiler: predicted response curve over the
/// shared factor `t` (`points: Vec<(t, predicted_response)>`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProfilerResponse {
    pub name: String,
    pub spec: DesirabilitySpec,
    pub points: Vec<(f64, f64)>,
}

/// Desirability of a single response at `y`.
///
/// * Maximize: 0 at `spec.low`, 1 at `spec.high` (clamped, linear between).
/// * Minimize: 0 at `spec.low`, 1 at `spec.high`, with low > high expected
///   (i.e. high is the better/lower value).
/// * Target { target }: 1 at `target`; linear descent to 0 at `spec.s` (below)
///   or `spec.t` (above).
pub fn desirability_value(spec: &DesirabilitySpec, y: f64) -> f64 {
    if !y.is_finite() {
        return 0.0;
    }
    match spec.goal {
        DesirabilityGoal::Maximize => {
            let span = spec.high - spec.low;
            if span <= 0.0 {
                0.0
            } else {
                clamp01((y - spec.low) / span)
            }
        }
        DesirabilityGoal::Minimize => {
            let span = spec.low - spec.high;
            if span <= 0.0 {
                0.0
            } else {
                clamp01((spec.low - y) / span)
            }
        }
        DesirabilityGoal::Target { target } => {
            if y == target {
                1.0
            } else if y < target {
                let span = target - spec.s;
                if span <= 0.0 {
                    0.0
                } else {
                    clamp01((y - spec.s) / span)
                }
            } else {
                let span = spec.t - target;
                if span <= 0.0 {
                    0.0
                } else {
                    clamp01((spec.t - y) / span)
                }
            }
        }
    }
}

/// Weighted geometric-mean composite D over all responses at factor `t`.
pub fn composite_desirability(responses: &[ProfilerResponse], t: f64) -> f64 {
    let mut num = 0.0;
    let mut wsum = 0.0;
    for r in responses {
        // Interpolate d_i(t) linearly between neighboring curve points.
        let d = desirability_at(&r.spec, &r.points, t);
        if d <= 0.0 {
            return 0.0;
        }
        num += r.spec.weight * d.ln();
        wsum += r.spec.weight;
    }
    if wsum <= 0.0 {
        return 0.0;
    }
    (num / wsum).exp()
}

/// Linearly interpolate the desirability curve of one response at `t`.
fn desirability_at(spec: &DesirabilitySpec, points: &[(f64, f64)], t: f64) -> f64 {
    let mut pts: Vec<(f64, f64)> = points.iter().copied().filter(|(x, y)| x.is_finite() && y.is_finite()).collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    if pts.is_empty() {
        return 0.0;
    }
    if t <= pts[0].0 {
        return desirability_value(spec, pts[0].1);
    }
    if t >= pts[pts.len() - 1].0 {
        return desirability_value(spec, pts[pts.len() - 1].1);
    }
    for w in pts.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if t >= x0 && t <= x1 {
            let span = x1 - x0;
            let u = if span <= 0.0 { 0.0 } else { (t - x0) / span };
            let y = y0 + (y1 - y0) * u;
            return desirability_value(spec, y);
        }
    }
    0.0
}

/// Find the t* in [t_min, t_max] that maximizes composite D (sampled on a
/// deterministic 201-point grid).
pub fn optimal_t(responses: &[ProfilerResponse], t_min: f64, t_max: f64) -> Option<f64> {
    if responses.is_empty() || !(t_min.is_finite() && t_max.is_finite() && t_min < t_max) {
        return None;
    }
    let n = 200;
    let mut best_t: Option<f64> = None;
    let mut best_d = f64::NEG_INFINITY;
    for i in 0..=n {
        let t = t_min + (t_max - t_min) * (i as f64 / n as f64);
        let d = composite_desirability(responses, t);
        if d > best_d {
            best_d = d;
            best_t = Some(t);
        }
    }
    best_t
}

/// Multi-column profiler grid: each column shows one response's predicted
/// response curve over the shared factor `t`, plus a bottom composite D row
/// with an optimal vertical crosshair (t*) per panel.
pub fn render_desirability_profiler_svg(
    responses: &[ProfilerResponse],
    t_range: (f64, f64),
    x_title: &str,
    options: &DoePlotOptions,
) -> Result<String, DoePlotError> {
    let (t_min, t_max) = t_range;
    if !(t_min.is_finite() && t_max.is_finite() && t_min < t_max) {
        return Err(DoePlotError::InvalidSpec("t_range must be finite with min < max".into()));
    }
    if responses.is_empty() {
        return Err(DoePlotError::EmptyData);
    }
    for r in responses {
        if r.name.is_empty() {
            return Err(DoePlotError::InvalidSpec("response name must not be empty".into()));
        }
        let finite_pts: Vec<(f64, f64)> = r.points.iter().copied().filter(|(t, y)| t.is_finite() && y.is_finite()).collect();
        if finite_pts.is_empty() {
            return Err(DoePlotError::EmptyData);
        }
        let wgt = r.spec.weight;
        if !(wgt.is_finite() && wgt > 0.0) {
            return Err(DoePlotError::InvalidSpec(format!(
                "response '{}' has non-positive or non-finite weight",
                r.name
            )));
        }
    }
    let t_opt = optimal_t(responses, t_min, t_max).unwrap_or((t_min + t_max) / 2.0);

    let w = options.width;
    let h = options.height.max(360);
    let n = responses.len();

    let title_h: i32 = 36;
    let composite_h: i32 = (h as f64 * 0.34).round() as i32;
    let response_h: i32 = h as i32 - title_h - composite_h - 16;

    let gap: i32 = 10;
    let margin_left: i32 = 46;
    let margin_right: i32 = 10;
    let panel_w: i32 = ((w as i32 - margin_left - margin_right - gap * (n as i32 - 1)) / n as i32).max(40);

    let x_span = t_max - t_min;

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (w, h)).into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        // Main title.
        let style_title = title_style(&root);
        let title = if options.title.is_empty() { "Desirability profiler" } else { options.title.as_str() };
        root.draw_text(title, &style_title, (10, 10)).map_err(backend_err)?;

        let panel_title_style = ("sans-serif", 11, FontStyle::Bold, &AXIS_COLOR).into_text_style(&root);
        let tick_style = ("sans-serif", 8, &AXIS_COLOR).into_text_style(&root);
        let crosshair_style = ShapeStyle::from(SIGNIFICANT_COLOR).stroke_width(2);
        let axis_style = ShapeStyle::from(AXIS_COLOR).stroke_width(1);

        // Draw one profiler panel in pixel space.
        // `curves` is (t, y) data coordinates; padding is applied via y_range.
        let draw_panel = |root: &DrawingArea<SVGBackend, Shift>,
                          x0: i32,
                          y0: i32,
                          pw: i32,
                          ph: i32,
                          panel_title: &str,
                          y_lo: f64,
                          y_hi: f64,
                          y_ticks: &[f64],
                          curves: Vec<(f64, f64)>,
                          crosshair: bool,
                          curve_color: RGBColor|
         -> Result<(), DoePlotError>
        {
            // Panel frame (stroke only).
            let frame = Rectangle::new(
                [(x0 as i32, y0 as i32), (x0 + pw, y0 + ph)],
                axis_style,
            );
            root.draw(&frame).map_err(backend_err)?;

            // Panel title (top-left).
            root.draw_text(panel_title, &panel_title_style, (x0 + 6, y0 + 4)).map_err(backend_err)?;

            let y_span = (y_hi - y_lo).max(1e-12);
            let plot_x0 = x0 + 4;
            let plot_y0 = y0 + 24;
            let plot_w = (pw - 8).max(10);
            let plot_h = (ph - 32).max(10);
            let map_x = |t: f64| plot_x0 as f64 + (t - t_min) / x_span * plot_w as f64;
            let map_y = |y: f64| plot_y0 as f64 + (1.0 - (y - y_lo) / y_span) * plot_h as f64;

            // Y ticks (three gridlines + labels).
            for &ty in y_ticks {
                let py = map_y(ty);
                let label = format!("{ty:.2}");
                root.draw_text(&label, &tick_style, (x0 - 40, py as i32 - 4)).map_err(backend_err)?;
                let tick = PathElement::new(
                    vec![((x0 - 4) as i32, py as i32), (x0 as i32, py as i32)],
                    axis_style,
                );
                root.draw(&tick).map_err(backend_err)?;
            }

            // Curve.
            let pts: Vec<(i32, i32)> = curves
                .iter()
                .filter(|(t, y)| t.is_finite() && y.is_finite())
                .map(|&(t, y)| (map_x(t) as i32, map_y(y) as i32))
                .collect();
            if pts.len() >= 2 {
                let path = PathElement::new(pts, ShapeStyle::from(curve_color).stroke_width(2));
                root.draw(&path).map_err(backend_err)?;
            }

            // Crosshair at optimal t (vertical, dashed).
            if crosshair {
                let cx = map_x(t_opt) as i32;
                let cross = DashedPathElement::new(
                    vec![(cx, plot_y0), (cx, plot_y0 + plot_h)],
                    5,
                    4,
                    crosshair_style,
                );
                root.draw(&cross).map_err(backend_err)?;
            }

            // X axis line.
            let axis_line = PathElement::new(
                vec![
                    (plot_x0, plot_y0 + plot_h),
                    (plot_x0 + plot_w, plot_y0 + plot_h),
                ],
                axis_style,
            );
            root.draw(&axis_line).map_err(backend_err)?;

            Ok(())
        };

        // Response columns (top row).
        for (i, r) in responses.iter().enumerate() {
            let x0 = margin_left + i as i32 * (panel_w + gap);
            let y0 = title_h;

            let mut y_lo = f64::INFINITY;
            let mut y_hi = f64::NEG_INFINITY;
            for &(_, y) in &r.points {
                if y.is_finite() {
                    y_lo = y_lo.min(y);
                    y_hi = y_hi.max(y);
                }
            }
            if !y_lo.is_finite() {
                y_lo = 0.0;
                y_hi = 1.0;
            }
            if y_lo == y_hi {
                y_lo -= 0.5;
                y_hi += 0.5;
            }
            let pad = (y_hi - y_lo) * 0.12;
            y_lo -= pad;
            y_hi += pad;

            let ticks: Vec<f64> = vec![y_lo, (y_lo + y_hi) / 2.0, y_hi];
            let curve_color = series_color(i);
            draw_panel(
                &root,
                x0,
                y0,
                panel_w,
                response_h,
                &r.name,
                y_lo,
                y_hi,
                &ticks,
                r.points.clone(),
                true,
                curve_color,
            )?;

            // Optimal-point marker on the response curve.
            let opt_y = interp_y(&r.points, t_opt);
            let plot_x0 = x0 + 4;
            let plot_w = (panel_w - 8).max(10) as f64;
            let plot_y0 = y0 as f64 + 24.0;
            let plot_h = (response_h as f64 - 32.0).max(10.0);
            let y_span = (y_hi - y_lo).max(1e-12);
            let map_x = |t: f64| plot_x0 as f64 + (t - t_min) / x_span * plot_w;
            let map_y = |y: f64| plot_y0 + (1.0 - (y - y_lo) / y_span) * plot_h;
            let marker = Circle::new(
                (map_x(t_opt) as i32, map_y(opt_y) as i32),
                4,
                ShapeStyle::from(curve_color).filled().stroke_width(1),
            );
            root.draw(&marker).map_err(backend_err)?;
        }

        // Divider between response row and composite row.
        let div_y = title_h + response_h + 8;
        let divider = PathElement::new(
            vec![(margin_left, div_y), (w as i32 - margin_right, div_y)],
            axis_style,
        );
        root.draw(&divider).map_err(backend_err)?;

        // Composite desirability D row (full width).
        let comp_y0 = div_y + 4;
        let comp_x0 = margin_left;
        let comp_w = (w as i32 - margin_left - margin_right).max(40);
        let comp_n = 60;
        let mut comp_points: Vec<(f64, f64)> = Vec::new();
        for i in 0..=comp_n {
            let t = t_min + (t_max - t_min) * (i as f64 / comp_n as f64);
            comp_points.push((t, composite_desirability(responses, t)));
        }
        let ticks: Vec<f64> = vec![0.0, 0.25, 0.5, 0.75, 1.0];
        draw_panel(
            &root,
            comp_x0,
            comp_y0,
            comp_w,
            composite_h,
            "Composite desirability D",
            0.0,
            1.0,
            &ticks,
            comp_points.clone(),
            true,
            SIGNIFICANT_COLOR,
        )?;

        // X tick labels for the composite row.
        let comp_plot_x0 = comp_x0 + 4;
        let comp_plot_w = (comp_w - 8).max(10);
        let n_ticks = 4;
        for k in 0..=n_ticks {
            let frac = k as f64 / n_ticks as f64;
            let t = t_min + x_span * frac;
            let px = comp_plot_x0 as f64 + frac * comp_plot_w as f64;
            let label = format!("{t:.2}");
            root.draw_text(&label, &tick_style, (px as i32 - 8, comp_y0 + composite_h + 4)).map_err(backend_err)?;
        }

        // X axis label for the composite row.
        let x_label = if x_title.is_empty() { "t" } else { x_title };
        root.draw_text(x_label, &tick_style, (comp_x0 + comp_w / 2 - 20, comp_y0 + composite_h + 18)).map_err(backend_err)?;
    }
    Ok(buffer)
}

/// Linear interpolation of a response curve at `t` (clamped to endpoints).
fn interp_y(points: &[(f64, f64)], t: f64) -> f64 {
    let mut pts: Vec<(f64, f64)> = points.iter().copied().filter(|(a, b)| a.is_finite() && b.is_finite()).collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    if pts.is_empty() {
        return 0.0;
    }
    if t <= pts[0].0 {
        return pts[0].1;
    }
    if t >= pts[pts.len() - 1].0 {
        return pts[pts.len() - 1].1;
    }
    for w in pts.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if t >= x0 && t <= x1 {
            let span = x1 - x0;
            let u = if span <= 0.0 { 0.0 } else { (t - x0) / span };
            return y0 + (y1 - y0) * u;
        }
    }
    pts[pts.len() - 1].1
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_effects() -> Vec<EffectTerm> {
        vec![
            EffectTerm { name: "A".into(), standardized: 0.42 },
            EffectTerm { name: "B".into(), standardized: 0.85 },
            EffectTerm { name: "AB".into(), standardized: 0.12 },
            EffectTerm { name: "C".into(), standardized: -0.55 },
            EffectTerm { name: "A*B*C".into(), standardized: 0.03 },
            EffectTerm { name: "D".into(), standardized: 0.28 },
        ]
    }

    #[test]
    fn pareto_renders_and_is_deterministic() {
        let opts = DoePlotOptions { title: "Test Pareto".into(), ..DoePlotOptions::default() };
        let svg1 = render_effects_pareto_svg(&sample_effects(), 0.05, &opts).unwrap();
        let svg2 = render_effects_pareto_svg(&sample_effects(), 0.05, &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Test Pareto"));
        // Every effect name appears.
        for e in sample_effects() {
            assert!(svg1.contains(&e.name), "missing name {}", e.name);
        }
        // The critical dashed line is drawn.
        assert!(svg1.contains("<polyline")); // dashed reference line
        // Sorted: "B" (largest) appears above "AB"; bar ordering is encoded by
        // the y-label formatter; we check the critical value is within range.
        let critical = lenth_critical(&sample_effects().iter().map(|e| e.standardized).collect::<Vec<_>>(), 0.05);
        assert!(critical > 0.0);
        assert!(critical < 2.0);
    }

    #[test]
    fn pareto_rejects_bad_alpha_and_empty() {
        let opts = DoePlotOptions::default();
        assert!(matches!(
            render_effects_pareto_svg(&sample_effects(), 0.0, &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
        assert!(matches!(
            render_effects_pareto_svg(&[], 0.05, &opts),
            Err(DoePlotError::EmptyData)
        ));
        // Non-finite values are dropped; all non-finite => empty.
        let bad = vec![EffectTerm { name: "X".into(), standardized: f64::NAN }];
        assert!(matches!(
            render_effects_pareto_svg(&bad, 0.05, &opts),
            Err(DoePlotError::EmptyData)
        ));
    }

    #[test]
    fn lenth_sigma_is_median_based() {
        let effects = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        let sigma = lenth_sigma(&effects);
        // median(|effects|) = 2.0
        assert!((sigma - 2.0 / 0.6744897501960817).abs() < 1e-9);
    }

    #[test]
    fn inverse_normal_cdf_known_values() {
        assert!((inverse_normal_cdf(0.975) - 1.959964).abs() < 0.001);
        assert!((inverse_normal_cdf(0.5) - 0.0).abs() < 1e-6);
        assert!((inverse_normal_cdf(0.025) - (-1.959964)).abs() < 0.001);
    }

    #[test]
    fn interaction_renders_and_is_deterministic() {
        let cats = vec!["low".to_string(), "center".to_string(), "high".to_string()];
        let series = vec![
            InteractionSeries { label: "B1".into(), y: vec![1.0, 2.5, 3.0] },
            InteractionSeries { label: "B2".into(), y: vec![2.0, 2.2, 1.5] },
        ];
        let opts = DoePlotOptions { title: "Interaction".into(), ..DoePlotOptions::default() };
        let svg1 = render_interaction_svg(&cats, &series, "Factor A", "Response", &opts).unwrap();
        let svg2 = render_interaction_svg(&cats, &series, "Factor A", "Response", &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Interaction"));
        assert!(svg1.contains("Factor A"));
        assert!(svg1.contains("Response"));
        assert!(svg1.contains("B1"));
        assert!(svg1.contains("B2"));
        assert!(svg1.contains("low"));
        assert!(svg1.contains("high"));
    }

    #[test]
    fn interaction_rejects_mismatched_lengths() {
        let cats = vec!["a".to_string(), "b".to_string()];
        let bad = vec![InteractionSeries { label: "X".into(), y: vec![1.0] }];
        let opts = DoePlotOptions::default();
        assert!(matches!(
            render_interaction_svg(&cats, &bad, "x", "y", &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
        assert!(matches!(
            render_interaction_svg(&[], &bad, "x", "y", &opts),
            Err(DoePlotError::EmptyData)
        ));
    }

    #[test]
    fn contour_renders_and_is_deterministic() {
        let nx = 6;
        let ny = 5;
        let mut values = Vec::new();
        for j in 0..ny {
            for i in 0..nx {
                let x1 = -1.0 + 2.0 * (i as f64 / (nx - 1) as f64);
                let x2 = -1.0 + 2.0 * (j as f64 / (ny - 1) as f64);
                values.push(10.0 - x1 * x1 - 2.0 * x2 * x2);
            }
        }
        let grid = ContourGrid { x_range: (-1.0, 1.0), y_range: (-1.0, 1.0), nx, ny, values };
        let opts = DoePlotOptions { title: "RSM".into(), ..DoePlotOptions::default() };
        let svg1 = render_rsm_contour_svg(&grid, Some((0.2, 0.1)), "x1", "x2", &opts).unwrap();
        let svg2 = render_rsm_contour_svg(&grid, Some((0.2, 0.1)), "x1", "x2", &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("RSM"));
        assert!(svg1.contains("x1"));
        assert!(svg1.contains("x2"));
    }

    #[test]
    fn contour_rejects_empty_and_mismatched_grid() {
        let bad_grid = ContourGrid { x_range: (-1.0, 1.0), y_range: (-1.0, 1.0), nx: 3, ny: 3, values: vec![1.0, 2.0] };
        let opts = DoePlotOptions::default();
        assert!(matches!(
            render_rsm_contour_svg(&bad_grid, None, "x1", "x2", &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
        let empty = ContourGrid { x_range: (-1.0, 1.0), y_range: (-1.0, 1.0), nx: 2, ny: 2, values: vec![f64::NAN; 4] };
        assert!(matches!(
            render_rsm_contour_svg(&empty, None, "x1", "x2", &opts),
            Err(DoePlotError::EmptyData)
        ));
        // Stationary outside range.
        let grid = ContourGrid {
            x_range: (-1.0, 1.0), y_range: (-1.0, 1.0), nx: 2, ny: 2,
            values: vec![1.0, 2.0, 3.0, 4.0],
        };
        assert!(matches!(
            render_rsm_contour_svg(&grid, Some((2.0, 0.0)), "x1", "x2", &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
    }

    #[test]
    fn desirability_values_behave() {
        let spec_max = DesirabilitySpec {
            response_name: "R1".into(),
            goal: DesirabilityGoal::Maximize,
            low: 0.0, high: 10.0, weight: 1.0, s: 0.0, t: 10.0,
        };
        assert!((desirability_value(&spec_max, 5.0) - 0.5).abs() < 1e-9);
        assert_eq!(desirability_value(&spec_max, 20.0), 1.0);
        let spec_min = DesirabilitySpec { goal: DesirabilityGoal::Minimize, low: 10.0, high: 0.0, ..spec_max.clone() };
        assert!((desirability_value(&spec_min, 5.0) - 0.5).abs() < 1e-9);
        let spec_t = DesirabilitySpec {
            goal: DesirabilityGoal::Target { target: 5.0 },
            low: 0.0, high: 10.0, weight: 1.0, s: 2.0, t: 8.0, ..spec_max.clone()
        };
        assert_eq!(desirability_value(&spec_t, 5.0), 1.0);
        assert_eq!(desirability_value(&spec_t, 1.0), 0.0);
        assert!(desirability_value(&spec_t, 9.0) < 1.0);
    }

    #[test]
    fn profiler_renders_and_is_deterministic() {
        let r1 = ProfilerResponse {
            name: "Response1".into(),
            spec: DesirabilitySpec {
                response_name: "Response1".into(),
                goal: DesirabilityGoal::Maximize,
                low: 0.0, high: 10.0, weight: 1.0, s: 0.0, t: 10.0,
            },
            points: vec![(-1.0, 2.0), (0.0, 8.0), (1.0, 6.0)],
        };
        let r2 = ProfilerResponse {
            name: "Response2".into(),
            spec: DesirabilitySpec {
                response_name: "Response2".into(),
                goal: DesirabilityGoal::Minimize,
                low: 10.0, high: 0.0, weight: 2.0, s: 0.0, t: 10.0,
            },
            points: vec![(-1.0, 8.0), (0.0, 3.0), (1.0, 5.0)],
        };
        let responses = vec![r1, r2];
        let opts = DoePlotOptions { title: "Profiler".into(), ..DoePlotOptions::default() };
        let svg1 = render_desirability_profiler_svg(&responses, (-1.0, 1.0), "factor t", &opts).unwrap();
        let svg2 = render_desirability_profiler_svg(&responses, (-1.0, 1.0), "factor t", &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Profiler"));
        assert!(svg1.contains("Response1"));
        assert!(svg1.contains("Response2"));
        assert!(svg1.contains("Composite desirability D"));
        assert!(svg1.contains("factor t"));
        // Crosshairs drawn (dashed paths render as polyline segments).
        assert!(svg1.contains("<polyline")); // dashed reference line
    }

    #[test]
    fn profiler_rejects_empty_and_bad_weights() {
        let opts = DoePlotOptions::default();
        assert!(matches!(
            render_desirability_profiler_svg(&[], (-1.0, 1.0), "t", &opts),
            Err(DoePlotError::EmptyData)
        ));
        let bad_weight = ProfilerResponse {
            name: "X".into(),
            spec: DesirabilitySpec {
                response_name: "X".into(),
                goal: DesirabilityGoal::Maximize,
                low: 0.0, high: 1.0, weight: 0.0, s: 0.0, t: 1.0,
            },
            points: vec![(-1.0, 0.5), (1.0, 0.7)],
        };
        assert!(matches!(
            render_desirability_profiler_svg(&[bad_weight], (-1.0, 1.0), "t", &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
        assert!(matches!(
            render_desirability_profiler_svg(&[], (1.0, 1.0), "t", &opts),
            Err(DoePlotError::InvalidSpec(_))
        ));
    }

    #[test]
    fn optimal_t_maximizes_composite() {
        let responses = vec![ProfilerResponse {
            name: "R".into(),
            spec: DesirabilitySpec {
                response_name: "R".into(),
                goal: DesirabilityGoal::Target { target: 0.0 },
                low: 0.0, high: 1.0, weight: 1.0, s: -1.0, t: 1.0,
            },
            points: vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)],
        }];
        let t = optimal_t(&responses, -1.0, 1.0).unwrap();
        assert!(t.abs() < 0.1, "optimal t should be near 0, got {t}");
    }
}
