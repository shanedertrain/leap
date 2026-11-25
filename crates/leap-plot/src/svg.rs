//! Deterministic SVG export for Leap plots (GPL-3.0-or-later).
//!
//! Backend-neutral rendering built on plotters 0.3 (`svg_backend`) and the
//! shared `leap_core` types. Renders scatter, line and histogram specs to SVG
//! strings, with axis labels, units, a title, a legend and distinct styling
//! for selected vs unselected points. Output is byte-for-byte deterministic
//! for identical inputs: no timestamps, no randomness, no external state.

use std::path::Path;

use leap_core::{HistogramBin, PlotKind, PlotSpec, RowId, SelectionSet, Units};
use plotters::chart::ChartBuilder;
use plotters::element::{Circle, PathElement, Rectangle};
use plotters::prelude::*;
use plotters::series::{LineSeries, PointSeries};
use plotters::style::{FontStyle, RGBColor};

/// Errors produced by SVG export.
#[derive(Debug, thiserror::Error)]
pub enum SvgError {
    #[error("unsupported plot kind: {0:?} (supported: Scatter, Line, Histogram)")]
    UnsupportedPlotKind(PlotKind),
    #[error("no data points to render")]
    EmptyData,
    #[error("invalid spec: {0}")]
    InvalidSpec(String),
    #[error("backend error: {0}")]
    Backend(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

fn backend_err<E: std::fmt::Display>(e: E) -> SvgError {
    SvgError::Backend(e.to_string())
}

/// One data point for scatter/line plots. `row_id` is the stable logical
/// identity used to determine selection membership; `x`/`y` are the original
/// f64 coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotPoint {
    pub row_id: RowId,
    pub x: f64,
    pub y: f64,
}

/// One value for a histogram plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistogramValue {
    pub row_id: RowId,
    pub value: f64,
}

/// Render options for one SVG export.
#[derive(Debug, Clone)]
pub struct SvgOptions<'a> {
    pub width: u32,
    pub height: u32,
    /// Plot title; falls back to `spec.title` when `None`.
    pub title: Option<&'a str>,
    /// X-axis label; falls back to `spec.x_label` when `None`.
    pub x_label: Option<&'a str>,
    /// Y-axis label; falls back to `spec.y_label` when `None`.
    pub y_label: Option<&'a str>,
    /// X-axis units annotation; falls back to nothing.
    pub x_units: Option<&'a Units>,
    /// Y-axis units annotation.
    pub y_units: Option<&'a Units>,
}

impl<'a> Default for SvgOptions<'a> {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            title: None,
            x_label: None,
            y_label: None,
            x_units: None,
            y_units: None,
        }
    }
}

// Styling — fixed so output is byte-identical across runs and machines.
const UNSELECTED_COLOR: RGBColor = RGBColor(0x22, 0x88, 0x44); // green
const SELECTED_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red
const LINE_COLOR: RGBColor = RGBColor(0x33, 0x66, 0xbb); // blue
const BAR_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);

fn default_tick_count() -> usize {
    5
}

fn selected_ids(selection: Option<&SelectionSet>) -> Option<&SelectionSet> {
    selection.filter(|s| !s.is_empty())
}

fn axis_label(explicit: Option<&str>, spec_label: Option<&str>, column: &str, units: Option<&Units>) -> String {
    let label = explicit.or(spec_label).unwrap_or(column);
    match units.and_then(|u| u.as_deref()).filter(|u| !u.is_empty()) {
        Some(u) => format!("{label} [{u}]"),
        None => label.to_string(),
    }
}

/// Compute histogram bins deterministically. Non-finite values are dropped;
/// the top bin is inclusive so the maximum value lands inside.
pub fn compute_histogram(values: &[f64], bin_count: u32) -> Result<Vec<HistogramBin>, SvgError> {
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return Err(SvgError::EmptyData);
    }
    let bins = bin_count.max(1) as usize;
    let min = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = max - min;
    let bin_width = if span == 0.0 { 1.0 } else { span / bins as f64 };
    let origin = if span == 0.0 { min - 0.5 } else { min };
    let mut out: Vec<HistogramBin> = (0..bins)
        .map(|i| HistogramBin {
            x_start: origin + i as f64 * bin_width,
            x_end: origin + (i + 1) as f64 * bin_width,
            count: 0,
        })
        .collect();
    for v in finite {
        let idx = if span == 0.0 {
            0
        } else {
            (((v - origin) / bin_width) as usize).min(bins - 1)
        };
        out[idx].count += 1;
    }
    Ok(out)
}

/// Render a scatter or line plot to an SVG string.
pub fn render_svg(
    spec: &PlotSpec,
    points: &[PlotPoint],
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    if !matches!(spec.kind, PlotKind::Scatter | PlotKind::Line) {
        return Err(SvgError::UnsupportedPlotKind(spec.kind));
    }
    let pts: Vec<(f64, f64, RowId)> = points
        .iter()
        .filter(|p| p.x.is_finite() && p.y.is_finite())
        .map(|p| (p.x, p.y, p.row_id))
        .collect();
    if pts.is_empty() {
        return Err(SvgError::EmptyData);
    }

    let sel = selected_ids(spec.selection.as_ref());
    let is_selected = |id: RowId| sel.map(|s| s.contains(id)).unwrap_or(false);

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &(x, y, _) in &pts {
        x_min = x_min.min(x);
        x_max = x_max.max(x);
        y_min = y_min.min(y);
        y_max = y_max.max(y);
    }
    if x_min == x_max {
        x_min -= 0.5;
        x_max += 0.5;
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }

    let title = options.title.or(spec.title.as_deref()).unwrap_or("").to_string();
    let x_label = axis_label(options.x_label, spec.x_label.as_deref(), &spec.x_col, options.x_units);
    let y_label = axis_label(options.y_label, spec.y_label.as_deref(), spec.y_col.as_deref().unwrap_or("y"), options.y_units);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&root),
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
            .x_labels(default_tick_count())
            .y_labels(default_tick_count())
            .draw()
            .map_err(backend_err)?;

        match spec.kind {
            PlotKind::Line => {
                let style = ShapeStyle::from(LINE_COLOR).stroke_width(2);
                chart
                    .draw_series(LineSeries::new(
                        pts.iter().map(|&(x, y, _)| (x, y)),
                        style,
                    ))
                    .map_err(backend_err)?;
            }
            PlotKind::Scatter => {}
            _ => unreachable!(),
        }

        if spec.kind == PlotKind::Scatter {
            // Unselected points first.
            let unselected: Vec<(f64, f64)> = pts
                .iter()
                .filter(|&&(_, _, id)| !is_selected(id))
                .map(|&(x, y, _)| (x, y))
                .collect();
            if !unselected.is_empty() {
                chart
                    .draw_series(PointSeries::of_element(
                        unselected.iter().copied(),
                        1.5,
                        UNSELECTED_COLOR.filled(),
                        &|coord, size, style| Circle::new(coord, size, style),
                    ))
                    .map_err(backend_err)?;
            }
        }

        // Selected points drawn last, distinct styling.
        let selected: Vec<(f64, f64)> = pts
            .iter()
            .filter(|&&(_, _, id)| is_selected(id))
            .map(|&(x, y, _)| (x, y))
            .collect();
        if !selected.is_empty() {
            chart
                .draw_series(PointSeries::of_element(
                    selected.iter().copied(),
                    3.5,
                    SELECTED_COLOR.filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
        }

        if spec.legend {
            let any_unselected = spec.kind == PlotKind::Scatter
                && pts.iter().any(|&(_, _, id)| !is_selected(id));
            draw_legend(
                &root,
                options,
                LegendContents {
                    line: spec.kind == PlotKind::Line,
                    unselected: any_unselected,
                    selected: !selected.is_empty(),
                },
            )?;
        }
    }
    Ok(buffer)
}

/// Render a histogram plot to an SVG string. Stacked bars distinguish
/// selected (bottom, red) vs unselected (top, steel blue) counts.
pub fn render_histogram_svg(
    spec: &PlotSpec,
    values: &[HistogramValue],
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    if spec.kind != PlotKind::Histogram {
        return Err(SvgError::UnsupportedPlotKind(spec.kind));
    }
    let sel = selected_ids(spec.selection.as_ref());
    let is_selected = |id: RowId| sel.map(|s| s.contains(id)).unwrap_or(false);

    let bin_count = spec.bins.unwrap_or(20).max(1);
    let raw: Vec<f64> = values.iter().map(|v| v.value).collect();
    let bins = compute_histogram(&raw, bin_count)?;
    let selected_counts: Vec<u64> = {
        let mut counts = vec![0u64; bins.len()];
        let min = bins.first().map(|b| b.x_start).unwrap_or(0.0);
        let width = bins.first().map(|b| b.x_end - b.x_start).unwrap_or(1.0);
        for v in values {
            if !v.value.is_finite() || !is_selected(v.row_id) {
                continue;
            }
            let idx = ((v.value - min) / width) as usize;
            let idx = idx.min(bins.len() - 1);
            counts[idx] += 1;
        }
        counts
    };
    let max_count = bins.iter().map(|b| b.count).max().unwrap_or(0).max(1);

    let title = options.title.or(spec.title.as_deref()).unwrap_or("").to_string();
    let x_label = axis_label(options.x_label, spec.x_label.as_deref(), &spec.x_col, options.x_units);
    let y_label = axis_label(options.y_label, spec.y_label.as_deref(), "count", None);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let x_min = bins.first().map(|b| b.x_start).unwrap_or(0.0);
        let x_max = bins.last().map(|b| b.x_end).unwrap_or(1.0);
        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, 0.0..(max_count as f64))
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(default_tick_count())
            .y_labels(default_tick_count())
            .draw()
            .map_err(backend_err)?;

        for (i, bin) in bins.iter().enumerate() {
            if bin.count == 0 {
                continue;
            }
            let sel_count = selected_counts[i].min(bin.count);
            let unsel_count = bin.count - sel_count;
            let x0 = bin.x_start;
            let x1 = bin.x_end;
            // Unselected (top) bar.
            if unsel_count > 0 {
                let style = ShapeStyle::from(BAR_COLOR).stroke_width(1);
                let rect = Rectangle::new(
                    [(x0, sel_count as f64), (x1, bin.count as f64)],
                    style,
                );
                chart.plotting_area().draw(&rect).map_err(backend_err)?;
            }
            // Selected (bottom) bar.
            if sel_count > 0 {
                let style = ShapeStyle::from(SELECTED_COLOR).stroke_width(1);
                let rect = Rectangle::new(
                    [(x0, 0.0), (x1, sel_count as f64)],
                    style,
                );
                chart.plotting_area().draw(&rect).map_err(backend_err)?;
            }
        }

        if spec.legend {
            let any_selected = selected_counts.iter().any(|&c| c > 0);
            let any_unselected = bins.iter().enumerate().any(|(i, b)| {
                b.count > selected_counts[i].min(b.count)
            });
            draw_legend(
                &root,
                options,
                LegendContents {
                    line: false,
                    unselected: any_unselected,
                    selected: any_selected,
                },
            )?;
        }
    }
    Ok(buffer)
}

struct LegendContents {
    line: bool,
    unselected: bool,
    selected: bool,
}

fn draw_legend<DB: DrawingBackend>(
    root: &DrawingArea<DB, plotters::coord::Shift>,
    options: &SvgOptions<'_>,
    contents: LegendContents,
) -> Result<(), SvgError> {
    use plotters::style::IntoTextStyle;
    let style = ("sans-serif", 10, &BLACK).into_text_style(root);
    let mut y = 34_i32;
    let x = (options.width as i32 - 132).max(8);

    if contents.line {
        let style_line = ShapeStyle::from(LINE_COLOR).stroke_width(2);
        root.draw(&PathElement::new(
            vec![(x, y + 5), (x + 18, y + 5)],
            style_line,
        ))
        .map_err(backend_err)?;
        root.draw_text("Line", &style, (x + 24, y))
            .map_err(backend_err)?;
        y += 18;
    }
    if contents.unselected {
        let rect = Rectangle::new(
            [(x, y), (x + 14, y + 12)],
            UNSELECTED_COLOR.filled(),
        );
        root.draw(&rect).map_err(backend_err)?;
        root.draw_text("Unselected", &style, (x + 20, y))
            .map_err(backend_err)?;
        y += 18;
    }
    if contents.selected {
        let rect = Rectangle::new(
            [(x, y), (x + 14, y + 12)],
            SELECTED_COLOR.filled(),
        );
        root.draw(&rect).map_err(backend_err)?;
        root.draw_text("Selected", &style, (x + 20, y))
            .map_err(backend_err)?;
    }
    Ok(())
}

/// Write an SVG string to a file.
pub fn write_svg_file(path: &Path, svg: &str) -> Result<(), SvgError> {
    std::fs::write(path, svg)?;
    Ok(())
}

/// Convenience: render and write in one call.
pub fn render_to_file(
    path: &Path,
    spec: &PlotSpec,
    points: &[PlotPoint],
    options: &SvgOptions<'_>,
) -> Result<(), SvgError> {
    let svg = render_svg(spec, points, options)?;
    write_svg_file(path, &svg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{ModelingType, Units as U};

    fn spec_scatter() -> PlotSpec {
        PlotSpec {
            spec_version: 1,
            kind: PlotKind::Scatter,
            x_col: "x".into(),
            y_col: Some("y".into()),
            title: Some("Test scatter".into()),
            x_label: Some("x axis".into()),
            y_label: Some("y axis".into()),
            selection: None,
            bins: None,
            legend: true,
        }
    }

    fn sample_points() -> Vec<PlotPoint> {
        (0..40)
            .map(|i| PlotPoint {
                row_id: RowId(i),
                x: i as f64 * 0.5,
                y: (i as f64 * 1.7).sin() * 10.0 + 50.0,
            })
            .collect()
    }

    fn scatter_svg(selected: Option<SelectionSet>) -> String {
        let mut spec = spec_scatter();
        spec.selection = selected;
        let units_x = U::new("mm");
        let opts = SvgOptions {
            x_units: Some(&units_x),
            ..SvgOptions::default()
        };
        render_svg(&spec, &sample_points(), &opts).unwrap()
    }

    #[test]
    fn svg_is_valid_and_deterministic() {
        let svg1 = scatter_svg(None);
        let svg2 = scatter_svg(None);
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("</svg>"));
        assert!(svg1.contains("xmlns="));
    }

    #[test]
    fn axis_labels_and_units_present() {
        let svg = scatter_svg(None);
        assert!(svg.contains("x axis"), "x label missing: {svg}");
        assert!(svg.contains("mm"), "unit missing: {svg}");
        assert!(svg.contains("y axis"), "y label missing: {svg}");
        assert!(svg.contains("Test scatter"));
        assert!(svg.contains("Unselected"), "legend missing: {svg}");
    }

    #[test]
    fn scatter_dispatch_draws_points_no_line() {
        let svg = scatter_svg(None);
        // Points drawn as filled circles.
        assert!(svg.contains("fill=\"#228844\"") || svg.contains("fill='#228844'") || svg.contains("#228844"));
        // No line-series path (distinguished by its blue stroke color).
        assert!(!svg.contains("#3366BB"), "scatter must not emit the line series: {svg}");
    }

    #[test]
    fn line_dispatch_draws_line_no_scatter_cloud() {
        let mut spec = spec_scatter();
        spec.kind = PlotKind::Line;
        let svg = render_svg(&spec, &sample_points(), &SvgOptions::default()).unwrap();
        assert!(svg.contains("#3366BB"), "line series missing color: {svg}");
        assert!(!svg.contains("#228844")); // unselected scatter color absent
        assert!(svg.contains("Line"));
    }

    #[test]
    fn selected_points_are_highlighted() {
        let sel = SelectionSet::from_ids([RowId(0), RowId(1), RowId(2)]);
        let svg = scatter_svg(Some(sel));
        assert!(svg.contains("#CC3322"), "selected color missing: {svg}");
        assert!(svg.contains("Selected"));
        assert!(svg.contains("Unselected"));
    }

    #[test]
    fn histogram_is_deterministic_and_stacked() {
        let mut spec = spec_scatter();
        spec.kind = PlotKind::Histogram;
        spec.bins = Some(4);
        spec.title = Some("Hist".into());
        spec.selection = Some(SelectionSet::from_ids([RowId(3)]));
        let values: Vec<HistogramValue> = (0..40)
            .map(|i| HistogramValue {
                row_id: RowId(i),
                value: i as f64,
            })
            .collect();
        let svg1 = render_histogram_svg(&spec, &values, &SvgOptions::default()).unwrap();
        let svg2 = render_histogram_svg(&spec, &values, &SvgOptions::default()).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Hist"));
        assert!(svg1.contains("Unselected"));
        assert!(svg1.contains("#CC3322")); // selected stack
        assert!(svg1.contains("#4A7BBB")); // unselected stack
    }

    #[test]
    fn histogram_bins_are_computed() {
        let values: Vec<f64> = vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let bins = compute_histogram(&values, 4).unwrap();
        assert_eq!(bins.len(), 4);
        assert_eq!(bins.iter().map(|b| b.count).sum::<u64>(), 8);
        // Max value lands in the top bin.
        assert!(bins.last().unwrap().count >= 1);
    }

    #[test]
    fn empty_data_is_rejected() {
        let spec = spec_scatter();
        assert!(matches!(
            render_svg(&spec, &[], &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
        assert!(matches!(
            compute_histogram(&[], 5),
            Err(SvgError::EmptyData)
        ));
    }

    #[test]
    fn unsupported_kind_is_rejected() {
        let mut spec = spec_scatter();
        spec.kind = PlotKind::Box;
        assert!(matches!(
            render_svg(&spec, &sample_points(), &SvgOptions::default()),
            Err(SvgError::UnsupportedPlotKind(_))
        ));
    }

    #[test]
    fn svg_is_written_to_file() {
        let path = std::env::temp_dir().join(format!("leap-plot-svg-test-{}.svg", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let spec = spec_scatter();
        let svg = render_svg(&spec, &sample_points(), &SvgOptions::default()).unwrap();
        write_svg_file(&path, &svg).unwrap();
        let back = std::fs::read_to_string(&path).unwrap();
        assert_eq!(back, svg);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn units_pass_through_column_meta() {
        // Units from leap_core are honored on both axes.
        let mut spec = spec_scatter();
        spec.y_col = Some("y".into());
        let x_units = Units::new("mm");
        let y_units = Units::new("kg");
        let opts = SvgOptions {
            x_units: Some(&x_units),
            y_units: Some(&y_units),
            ..SvgOptions::default()
        };
        let svg = render_svg(&spec, &sample_points(), &opts).unwrap();
        assert!(svg.contains("[mm]"));
        assert!(svg.contains("[kg]"));
        // And ColumnMeta round-trips with the same unit value.
        let metas = leap_core::ColumnMeta {
            name: "x".into(),
            modeling_type: ModelingType::Continuous,
            units: x_units,
            nullable: false,
        };
        assert_eq!(metas.units.as_deref(), Some("mm"));
    }
}
