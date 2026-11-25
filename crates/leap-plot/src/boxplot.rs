//! Grouped box-and-whisker and Gaussian KDE violin plots (GPL-3.0-or-later).
//!
//! Builders compute Tukey 1.5*IQR boxplot statistics (median, Q1/Q3, fences,
//! whiskers, outliers preserving `RowId`) and Gaussian KDE violin densities
//! (Silverman bandwidth). A deterministic Plotters SVG export renders both:
//! violin curves filled, boxplot overlaid, matching `svg.rs` styling.

use leap_core::{PlotKind, PlotSpec, RowId};
use plotters::chart::ChartBuilder;
use plotters::element::{Circle, PathElement, Rectangle};
use plotters::prelude::*;
use plotters::style::{FontStyle, RGBColor};

use crate::svg::{SvgError, SvgOptions};

// Styling — fixed so output is byte-identical across runs and machines.
const VIOLIN_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue
const BOX_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff); // white box
const WHISKER_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22); // near-black
const MEDIAN_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red
const OUTLIER_COLOR: RGBColor = RGBColor(0x88, 0x22, 0x11); // dark red
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);

const KDE_GRID_POINTS: usize = 64;

/// One grouped dataset: a label plus (row id, value) pairs.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxGroup<'a> {
    pub label: &'a str,
    pub values: Vec<(RowId, f64)>,
}

/// Tukey boxplot statistics for one group.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxStats {
    pub n: usize,
    pub q1: f64,
    pub median: f64,
    pub q3: f64,
    pub iqr: f64,
    pub lower_fence: f64,
    pub upper_fence: f64,
    /// Most extreme in-fence value (low side).
    pub whisker_low: f64,
    /// Most extreme in-fence value (high side).
    pub whisker_high: f64,
    /// Out-of-fence values with their stable row identities.
    pub outliers: Vec<(RowId, f64)>,
}

/// Errors produced by boxplot/KDE computation.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum BoxplotError {
    #[error("group has no finite values")]
    EmptyData,
    #[error("bandwidth is degenerate (zero or non-finite)")]
    Bandwidth,
}

/// Quantile with linear interpolation (type 7) on a sorted slice.
fn quantile(sorted: &[f64], p: f64) -> f64 {
    debug_assert!(!sorted.is_empty());
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = (sorted.len() - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        return sorted[lo];
    }
    let frac = pos - lo as f64;
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

/// Compute Tukey boxplot statistics for one group. Non-finite values are dropped.
pub fn compute_box_stats(values: &[(RowId, f64)]) -> Result<BoxStats, BoxplotError> {
    let mut pairs: Vec<(RowId, f64)> = values
        .iter()
        .copied()
        .filter(|&(_, v)| v.is_finite())
        .collect();
    if pairs.is_empty() {
        return Err(BoxplotError::EmptyData);
    }
    pairs.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let sorted: Vec<f64> = pairs.iter().map(|&(_, v)| v).collect();
    let q1 = quantile(&sorted, 0.25);
    let median = quantile(&sorted, 0.5);
    let q3 = quantile(&sorted, 0.75);
    let iqr = q3 - q1;
    let lower_fence = q1 - 1.5 * iqr;
    let upper_fence = q3 + 1.5 * iqr;
    let mut whisker_low = f64::INFINITY;
    let mut whisker_high = f64::NEG_INFINITY;
    let mut outliers = Vec::new();
    for &(id, v) in &pairs {
        if v < lower_fence || v > upper_fence {
            outliers.push((id, v));
        } else {
            whisker_low = whisker_low.min(v);
            whisker_high = whisker_high.max(v);
        }
    }
    if !whisker_low.is_finite() {
        // Degenerate case (IQR == 0 with all values equal): whiskers = extrema.
        whisker_low = sorted[0];
        whisker_high = sorted[sorted.len() - 1];
        outliers.clear();
    }
    Ok(BoxStats {
        n: pairs.len(),
        q1,
        median,
        q3,
        iqr,
        lower_fence,
        upper_fence,
        whisker_low,
        whisker_high,
        outliers,
    })
}

/// Silverman's bandwidth rule for a value set:
/// `0.9 * min(sd, IQR/1.34) * n^(-1/5)`.
pub fn silverman_bandwidth(values: &[f64]) -> Result<f64, BoxplotError> {
    let vals: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.len() < 2 {
        return Err(BoxplotError::EmptyData);
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    let variance = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    let sd = variance.sqrt();
    let mut sorted = vals.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let q1 = quantile(&sorted, 0.25);
    let q3 = quantile(&sorted, 0.75);
    let iqr = (q3 - q1) / 1.34;
    let s = sd.min(if iqr > 0.0 { iqr } else { sd });
    let h = 0.9 * s * n.powf(-0.2);
    if !h.is_finite() || h <= 0.0 {
        return Err(BoxplotError::Bandwidth);
    }
    Ok(h)
}

/// Evaluate a Gaussian KDE of `values` on a (sorted) `grid`.
pub fn compute_kde(values: &[f64], grid: &[f64]) -> Result<Vec<f64>, BoxplotError> {
    let vals: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return Err(BoxplotError::EmptyData);
    }
    let h = if vals.len() < 2 {
        // Single point: fall back to a unit-ish bandwidth so the curve renders.
        1.0
    } else {
        silverman_bandwidth(&vals).unwrap_or(1.0)
    };
    let n = vals.len() as f64;
    let norm = 1.0 / (n * h * (2.0 * std::f64::consts::PI).sqrt());
    let out = grid
        .iter()
        .map(|&x| {
            let mut s = 0.0;
            for &v in &vals {
                let z = (x - v) / h;
                s += (-0.5 * z * z).exp();
            }
            norm * s
        })
        .collect();
    Ok(out)
}

/// Default grid for a group: spans `[min, max]` padded, with `KDE_GRID_POINTS` points.
pub fn default_kde_grid(values: &[f64]) -> Vec<f64> {
    let vals: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return vec![0.0];
    }
    let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).max(1e-9);
    let pad = span * 0.05;
    let lo = min - pad;
    let hi = max + pad;
    (0..KDE_GRID_POINTS)
        .map(|i| lo + (hi - lo) * i as f64 / (KDE_GRID_POINTS - 1) as f64)
        .collect()
}

fn axis_label(explicit: Option<&str>, spec_label: Option<&str>, column: &str, units: Option<&leap_core::Units>) -> String {
    let label = explicit.or(spec_label).unwrap_or(column);
    match units.and_then(|u| u.as_deref()).filter(|u| !u.is_empty()) {
        Some(u) => format!("{label} [{u}]"),
        None => label.to_string(),
    }
}

/// Render grouped boxplot + violin SVG. Deterministic for identical inputs.
pub fn render_boxplot_svg(
    spec: &PlotSpec,
    groups: &[BoxGroup<'_>],
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    if spec.kind != PlotKind::Box {
        return Err(SvgError::UnsupportedPlotKind(spec.kind));
    }
    if groups.is_empty() {
        return Err(SvgError::EmptyData);
    }

    // Per-group stats + densities.
    struct GroupRender {
        stats: BoxStats,
        grid: Vec<f64>,
        density: Vec<f64>,
    }
    let mut rendered: Vec<GroupRender> = Vec::new();
    for g in groups {
        let vals: Vec<f64> = g.values.iter().map(|&(_, v)| v).filter(|v| v.is_finite()).collect();
        if vals.is_empty() {
            continue;
        }
        let stats = compute_box_stats(&g.values).map_err(|_| SvgError::EmptyData)?;
        let grid = default_kde_grid(&vals);
        let density = compute_kde(&vals, &grid).map_err(|_| SvgError::EmptyData)?;
        rendered.push(GroupRender {
            stats,
            grid,
            density,
        });
    }
    if rendered.is_empty() {
        return Err(SvgError::EmptyData);
    }

    // Y range across all values (including outliers) with padding.
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for g in &rendered {
        y_min = y_min.min(g.stats.whisker_low).min(g.grid.first().copied().unwrap_or(g.stats.whisker_low));
        y_max = y_max.max(g.stats.whisker_high).max(g.grid.last().copied().unwrap_or(g.stats.whisker_high));
        for &(_, v) in &g.stats.outliers {
            y_min = y_min.min(v);
            y_max = y_max.max(v);
        }
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }
    let y_pad = (y_max - y_min) * 0.05;
    y_min -= y_pad;
    y_max += y_pad;

    let n_groups = rendered.len();
    let x_min = 0.5;
    let x_max = n_groups as f64 + 0.5;

    let max_density = rendered
        .iter()
        .flat_map(|g| g.density.iter().copied())
        .fold(0.0_f64, f64::max)
        .max(1e-12);
    let violin_half_width = 0.4;

    let title = options.title.or(spec.title.as_deref()).unwrap_or("").to_string();
    let x_label = axis_label(options.x_label, spec.x_label.as_deref(), &spec.x_col, options.x_units);
    let y_label = axis_label(
        options.y_label,
        spec.y_label.as_deref(),
        spec.y_col.as_deref().unwrap_or("value"),
        options.y_units,
    );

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
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(n_groups.min(12).max(1))
            .y_labels(5)
            .draw()
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        // Violin curves (filled).
        for (i, g) in rendered.iter().enumerate() {
            let cx = i as f64 + 1.0;
            let mut left_pts: Vec<(f64, f64)> = Vec::new();
            for (j, &y) in g.grid.iter().enumerate() {
                let w = violin_half_width * (g.density[j] / max_density);
                left_pts.push((cx - w, y));
            }
            let mut right_pts: Vec<(f64, f64)> = Vec::new();
            for j in (0..g.grid.len()).rev() {
                let y = g.grid[j];
                let w = violin_half_width * (g.density[j] / max_density);
                right_pts.push((cx + w, y));
            }
            left_pts.extend(right_pts);
            let style = VIOLIN_COLOR.mix(0.35).filled().stroke_width(1);
            let path = PathElement::new(left_pts, style);
            chart
                .plotting_area()
                .draw(&path)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
        }

        // Boxplot overlays.
        for (i, g) in rendered.iter().enumerate() {
            let cx = i as f64 + 1.0;
            let s = &g.stats;
            let box_half = 0.15;
            let whisker_w = WHISKER_COLOR.stroke_width(2);
            // Whisker stem.
            let stem_top = PathElement::new(
                vec![(cx, s.q3), (cx, s.whisker_high)],
                whisker_w,
            );
            let stem_bottom = PathElement::new(
                vec![(cx, s.q1), (cx, s.whisker_low)],
                whisker_w,
            );
            chart
                .plotting_area()
                .draw(&stem_top)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            chart
                .plotting_area()
                .draw(&stem_bottom)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            // Whisker caps.
            let cap_top = PathElement::new(
                vec![(cx - box_half, s.whisker_high), (cx + box_half, s.whisker_high)],
                whisker_w,
            );
            let cap_bottom = PathElement::new(
                vec![(cx - box_half, s.whisker_low), (cx + box_half, s.whisker_low)],
                whisker_w,
            );
            chart
                .plotting_area()
                .draw(&cap_top)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            chart
                .plotting_area()
                .draw(&cap_bottom)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            // Box.
            let box_style = BOX_COLOR.filled().stroke_width(2);
            let rect = Rectangle::new(
                [(cx - box_half, s.q1), (cx + box_half, s.q3)],
                box_style,
            );
            chart
                .plotting_area()
                .draw(&rect)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            // Median line.
            let median_line = PathElement::new(
                vec![(cx - box_half, s.median), (cx + box_half, s.median)],
                MEDIAN_COLOR.stroke_width(3),
            );
            chart
                .plotting_area()
                .draw(&median_line)
                .map_err(|e| SvgError::Backend(e.to_string()))?;
            // Outliers.
            for &(_id, v) in &s.outliers {
                let pt = Circle::new((cx, v), 3.0, OUTLIER_COLOR.filled());
                chart
                    .plotting_area()
                    .draw(&pt)
                    .map_err(|e| SvgError::Backend(e.to_string()))?;
            }
        }
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{SelectionSet, Units};

    fn spec_box() -> PlotSpec {
        PlotSpec {
            spec_version: 1,
            kind: PlotKind::Box,
            x_col: "group".into(),
            y_col: Some("value".into()),
            title: Some("Tukey boxplot".into()),
            x_label: Some("group".into()),
            y_label: Some("value".into()),
            selection: None,
            bins: None,
            legend: false,
        }
    }

    fn group<'a>(label: &'a str, vals: &[f64]) -> BoxGroup<'a> {
        BoxGroup {
            label,
            values: vals
                .iter()
                .enumerate()
                .map(|(i, &v)| (RowId(i as u64), v))
                .collect(),
        }
    }

    #[test]
    fn box_stats_tukey_fences() {
        let vals: Vec<f64> = (1..=20).map(|i| i as f64).collect();
        let g = group("a", &vals);
        let s = compute_box_stats(&g.values).unwrap();
        assert_eq!(s.n, 20);
        assert!(s.q1.is_finite() && s.q3.is_finite());
        assert!(s.q1 < s.median && s.median < s.q3);
        assert!(s.iqr > 0.0);
        assert!((s.lower_fence - (s.q1 - 1.5 * s.iqr)).abs() < 1e-12);
        assert!((s.upper_fence - (s.q3 + 1.5 * s.iqr)).abs() < 1e-12);
        assert!(s.whisker_low >= s.lower_fence);
        assert!(s.whisker_high <= s.upper_fence);
        assert!(s.whisker_low <= s.q1 && s.q3 <= s.whisker_high);
        // All values within fences for uniform data.
        assert!(s.outliers.is_empty());
    }

    #[test]
    fn outliers_preserve_row_ids() {
        let mut vals: Vec<f64> = (1..=20).map(|i| i as f64).collect();
        vals.push(1000.0);
        let g = BoxGroup {
            label: "b",
            values: vals
                .iter()
                .enumerate()
                .map(|(i, &v)| (RowId(100 + i as u64), v))
                .collect(),
        };
        let s = compute_box_stats(&g.values).unwrap();
        assert_eq!(s.outliers.len(), 1);
        assert_eq!(s.outliers[0].0, RowId(120));
        assert!((s.outliers[0].1 - 1000.0).abs() < 1e-12);
    }

    #[test]
    fn degenerate_single_value_group() {
        let g = group("c", &[5.0]);
        let s = compute_box_stats(&g.values).unwrap();
        assert_eq!(s.n, 1);
        assert!((s.q1 - 5.0).abs() < 1e-12);
        assert!((s.median - 5.0).abs() < 1e-12);
        assert!((s.whisker_low - 5.0).abs() < 1e-12);
        assert!((s.whisker_high - 5.0).abs() < 1e-12);
    }

    #[test]
    fn silverman_bandwidth_is_positive_and_deterministic() {
        let vals: Vec<f64> = (0..50).map(|i| (i as f64 * 0.7).sin() * 10.0 + 20.0).collect();
        let h1 = silverman_bandwidth(&vals).unwrap();
        let h2 = silverman_bandwidth(&vals).unwrap();
        assert!(h1.is_finite() && h1 > 0.0);
        assert_eq!(h1, h2);
    }

    #[test]
    fn kde_peaks_near_data_center() {
        let vals: Vec<f64> = (0..30).map(|i| i as f64).collect();
        let grid = default_kde_grid(&vals);
        let dens = compute_kde(&vals, &grid).unwrap();
        assert_eq!(dens.len(), grid.len());
        let max_idx = dens
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(i, _)| i)
            .unwrap();
        let peak = grid[max_idx];
        assert!(peak > 5.0 && peak < 25.0, "peak at {peak}");
        assert!(dens.iter().all(|d| d.is_finite() && *d >= 0.0));
    }

    #[test]
    fn box_svg_is_deterministic_and_valid() {
        let groups = vec![
            group("A", &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]),
            group("B", &[2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 30.0]),
        ];
        let spec = spec_box();
        let svg1 = render_boxplot_svg(&spec, &groups, &SvgOptions::default()).unwrap();
        let svg2 = render_boxplot_svg(&spec, &groups, &SvgOptions::default()).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("</svg>"));
        assert!(svg1.contains("xmlns="));
        assert!(svg1.contains("Tukey boxplot"));
        // Steel-blue violin fill and red median lines present.
        assert!(svg1.contains("#4A7BBB") || svg1.contains("#4a7bbb"));
        assert!(svg1.contains("#CC3322") || svg1.contains("#cc3322"));
    }

    #[test]
    fn box_svg_rejects_wrong_kind_and_empty() {
        let spec = spec_box();
        assert!(matches!(
            render_boxplot_svg(&spec, &[], &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
        let mut bad = spec_box();
        bad.kind = PlotKind::Scatter;
        let groups = vec![group("A", &[1.0, 2.0, 3.0])];
        assert!(matches!(
            render_boxplot_svg(&bad, &groups, &SvgOptions::default()),
            Err(SvgError::UnsupportedPlotKind(_))
        ));
    }

    #[test]
    fn selection_does_not_break_render() {
        let mut spec = spec_box();
        spec.selection = Some(SelectionSet::from_ids([RowId(0), RowId(1)]));
        let groups = vec![group("A", &[1.0, 2.0, 3.0, 4.0, 5.0])];
        let svg = render_boxplot_svg(&spec, &groups, &SvgOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn units_pass_through_axis_label() {
        let units = Units::new("mm");
        let opts = SvgOptions {
            y_units: Some(&units),
            ..SvgOptions::default()
        };
        let groups = vec![group("A", &[1.0, 2.0, 3.0, 4.0, 5.0])];
        let svg = render_boxplot_svg(&spec_box(), &groups, &opts).unwrap();
        assert!(svg.contains("[mm]"));
    }
}
