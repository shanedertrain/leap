//! Multivariate / categorical plot builders and deterministic Plotters SVG
//! exporters (GPL-3.0-or-later).
//!
//! Three builders live here, each paired with an SVG renderer:
//!
//! * correlation heatmap (diverging color scale in [-1, 1], numeric
//!   annotations),
//! * scatterplot matrix (k x k grid, histograms on the diagonal, scatter
//!   off-diagonal),
//! * mosaic plot (proportional stacked tiles for 2-D contingency tables).
//!
//! Output is byte-for-byte deterministic for identical inputs: no timestamps,
//! no randomness, no external state.

use leap_core::{HistogramBin, LeapError};
use plotters::element::{Circle, Rectangle};
use plotters::prelude::*;
use plotters::style::{FontStyle, IntoTextStyle, RGBColor};

use crate::svg::{compute_histogram, SvgError};

// ---------------------------------------------------------------------------
// Shared styling — fixed so output is byte-identical across runs and machines.
// ---------------------------------------------------------------------------

const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);
const TEXT_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);
const SCATTER_COLOR: RGBColor = RGBColor(0x33, 0x66, 0xbb); // blue
const HIST_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue

const HEAT_MIN: RGBColor = RGBColor(0x21, 0x66, 0xac); // -1 blue
const HEAT_MID: RGBColor = RGBColor(0xff, 0xff, 0xff); // 0 white
const HEAT_MAX: RGBColor = RGBColor(0xb2, 0x18, 0x2b); // +1 red

const MOSAIC_PALETTE: [RGBColor; 6] = [
    RGBColor(0x4a, 0x7b, 0xbb),
    RGBColor(0x4c, 0xaf, 0x6e),
    RGBColor(0xe0, 0x9b, 0x3a),
    RGBColor(0x9b, 0x5a, 0xb8),
    RGBColor(0xc9, 0x4a, 0x4a),
    RGBColor(0x4f, 0x9a, 0xa8),
];

fn lerp_channel(a: u8, b: u8, t: f64) -> u8 {
    (a as f64 + (b as f64 - a as f64) * t).round() as u8
}

/// Diverging color scale over [-1, 1]: blue at -1, white at 0, red at +1.
fn diverging_color(value: f64) -> RGBColor {
    let v = value.clamp(-1.0, 1.0);
    if v < 0.0 {
        let t = -v;
        RGBColor(
            lerp_channel(HEAT_MID.0, HEAT_MIN.0, t),
            lerp_channel(HEAT_MID.1, HEAT_MIN.1, t),
            lerp_channel(HEAT_MID.2, HEAT_MIN.2, t),
        )
    } else {
        let t = v;
        RGBColor(
            lerp_channel(HEAT_MID.0, HEAT_MAX.0, t),
            lerp_channel(HEAT_MID.1, HEAT_MAX.1, t),
            lerp_channel(HEAT_MID.2, HEAT_MAX.2, t),
        )
    }
}

fn backend_err<E: std::fmt::Display>(e: E) -> SvgError {
    SvgError::Backend(e.to_string())
}

/// Rough per-character estimate so centered text is deterministic without
/// measuring font metrics.
fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    text.chars().count() as f32 * font_size * 0.62
}


/// Round f32 plot coords to the i32 coordinate space of the root drawing area.
fn i32pt(x: f32, y: f32) -> (i32, i32) {
    (x.round() as i32, y.round() as i32)
}

fn finite_copy(column: &[f64], name: &str) -> Result<Vec<f64>, LeapError> {
    let mut out = Vec::with_capacity(column.len());
    for (i, v) in column.iter().enumerate() {
        if !v.is_finite() {
            return Err(LeapError::InvalidInput(format!(
                "{name}: non-finite value at row {i}"
            )));
        }
        out.push(*v);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 1. Correlation heatmap
// ---------------------------------------------------------------------------

/// Backend-neutral correlation matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct CorrelationMatrix {
    pub labels: Vec<String>,
    /// `values[i][j]` is corr(labels[i], labels[j]).
    pub values: Vec<Vec<f64>>,
}

impl CorrelationMatrix {
    pub fn dimension(&self) -> usize {
        self.labels.len()
    }
}

fn pearson(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let mean_a = a.iter().sum::<f64>() / n;
    let mean_b = b.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den_a = 0.0;
    let mut den_b = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        let dx = x - mean_a;
        let dy = y - mean_b;
        num += dx * dy;
        den_a += dx * dx;
        den_b += dy * dy;
    }
    if den_a == 0.0 || den_b == 0.0 {
        // Zero-variance columns have no defined correlation; defined as 0.
        return 0.0;
    }
    let r = num / (den_a.sqrt() * den_b.sqrt());
    r.clamp(-1.0, 1.0)
}

/// Build a Pearson correlation matrix from named numeric columns.
///
/// Columns must be equal length and non-empty (>= 2 rows). Non-finite values
/// are rejected. Diagonal entries are exactly 1.0; a zero-variance column
/// yields 0.0 (undefined correlation, documented).
pub fn build_correlation_matrix(
    columns: &[(String, Vec<f64>)],
) -> Result<CorrelationMatrix, LeapError> {
    if columns.is_empty() {
        return Err(LeapError::InvalidInput("correlation matrix requires at least one column".into()));
    }
    let clean: Vec<Vec<f64>> = columns
        .iter()
        .map(|(name, col)| finite_copy(col, name))
        .collect::<Result<_, _>>()?;
    let n = clean[0].len();
    if n < 2 {
        return Err(LeapError::InsufficientData("correlation matrix requires at least 2 rows".into()));
    }
    if clean.iter().any(|c| c.len() != n) {
        return Err(LeapError::InvalidInput("correlation matrix columns must have equal length".into()));
    }
    let k = clean.len();
    let mut values = vec![vec![0.0; k]; k];
    for i in 0..k {
        for j in 0..k {
            values[i][j] = if i == j { 1.0 } else { pearson(&clean[i], &clean[j]) };
        }
    }
    Ok(CorrelationMatrix {
        labels: columns.iter().map(|(name, _)| name.clone()).collect(),
        values,
    })
}

/// Options for the heatmap SVG renderer.
#[derive(Debug, Clone)]
pub struct HeatmapOptions<'a> {
    pub width: u32,
    pub height: u32,
    pub title: Option<&'a str>,
}

impl<'a> Default for HeatmapOptions<'a> {
    fn default() -> Self {
        Self { width: 640, height: 560, title: None }
    }
}

/// Render a correlation heatmap as a deterministic SVG string.
pub fn render_heatmap_svg(
    matrix: &CorrelationMatrix,
    options: &HeatmapOptions<'_>,
) -> Result<String, SvgError> {
    let k = matrix.dimension();
    if k == 0 {
        return Err(SvgError::InvalidSpec("correlation matrix is empty".into()));
    }

    let margin_left = 140.0_f32;
    let margin_top = 56.0_f32;
    let plot_w = (options.width as f32 - margin_left - 16.0).max(16.0);
    let plot_h = (options.height as f32 - margin_top - 16.0).max(16.0);
    let cell_w = plot_w / k as f32;
    let cell_h = plot_h / k as f32;

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        if let Some(title) = options.title {
            let style = ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);
            let x = ((options.width as f32 - estimate_text_width(title, 16.0)) / 2.0).max(8.0);
            root.draw_text(title, &style, i32pt(x, 16.0)).map_err(backend_err)?;
        }

        let label_style = ("sans-serif", 11, &TEXT_COLOR).into_text_style(&root);
        let cell_text_style = ("sans-serif", 10, &TEXT_COLOR).into_text_style(&root);
        let cell_text_style_inv = ("sans-serif", 10, &BG_COLOR).into_text_style(&root);

        for i in 0..k {
            // Row label (left).
            root.draw_text(
                &matrix.labels[i],
                &label_style,
                i32pt(margin_left - 8.0 - estimate_text_width(&matrix.labels[i], 11.0), margin_top + (i as f32 + 0.5) * cell_h - 6.0),
            )
            .map_err(backend_err)?;
            // Column label (top).
            root.draw_text(
                &matrix.labels[i],
                &label_style,
                i32pt(margin_left + (i as f32 + 0.5) * cell_w - estimate_text_width(&matrix.labels[i], 11.0) / 2.0, 36.0),
            )
            .map_err(backend_err)?;

            for j in 0..k {
                let v = matrix.values[i][j];
                let color = diverging_color(v);
                let x = margin_left + j as f32 * cell_w;
                let y = margin_top + i as f32 * cell_h;
                let rect = Rectangle::new(
                    [i32pt(x, y), i32pt(x + cell_w, y + cell_h)],
                    ShapeStyle::from(color).stroke_width(1).filled(),
                );
                root.draw(&rect).map_err(backend_err)?;

                let annotation = format!("{:.2}", v.clamp(-1.0, 1.0));
                let inv = v.abs() > 0.55;
                let style = if inv { &cell_text_style_inv } else { &cell_text_style };
                let text_x = x + cell_w / 2.0 - estimate_text_width(&annotation, 10.0) / 2.0;
                let text_y = y + cell_h / 2.0 - 6.0;
                root.draw_text(&annotation, style, i32pt(text_x, text_y)).map_err(backend_err)?;
            }
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 2. Scatterplot matrix
// ---------------------------------------------------------------------------

/// Options for the scatterplot-matrix SVG renderer.
#[derive(Debug, Clone)]
pub struct SplomOptions<'a> {
    pub width: u32,
    pub height: u32,
    pub title: Option<&'a str>,
    /// Histogram bin count on the diagonal.
    pub bins: u32,
}

impl<'a> Default for SplomOptions<'a> {
    fn default() -> Self {
        Self { width: 640, height: 640, title: None, bins: 12 }
    }
}

/// Render a scatterplot matrix as a deterministic SVG string. `columns`
/// provides named numeric columns; all columns must be equal length. Cell
/// (i, j) plots column j (x) against column i (y); the diagonal shows a
/// histogram of column i.
pub fn render_splom_svg(
    columns: &[(String, Vec<f64>)],
    options: &SplomOptions<'_>,
) -> Result<String, SvgError> {
    if columns.is_empty() {
        return Err(SvgError::InvalidSpec("splom requires at least one column".into()));
    }
    let clean: Vec<Vec<f64>> = columns
        .iter()
        .map(|(name, col)| finite_copy(col, name))
        .collect::<Result<_, _>>()
        .map_err(|e| SvgError::InvalidSpec(e.to_string()))?;
    let k = clean.len();
    let n = clean[0].len();
    if n < 2 {
        return Err(SvgError::InvalidSpec("splom requires at least 2 rows".into()));
    }
    if clean.iter().any(|c| c.len() != n) {
        return Err(SvgError::InvalidSpec("splom columns must have equal length".into()));
    }

    let ranges: Vec<(f64, f64)> = clean
        .iter()
        .map(|c| {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &v in c {
                min = min.min(v);
                max = max.max(v);
            }
            if min == max {
                min -= 0.5;
                max += 0.5;
            }
            (min, max)
        })
        .collect();

    // Pre-compute histograms on the diagonal.
    let hist_bins: Vec<Vec<HistogramBin>> = clean
        .iter()
        .map(|c| compute_histogram(c, options.bins.max(1)).unwrap_or_default())
        .collect();
    let hist_max_count: Vec<u64> = hist_bins
        .iter()
        .map(|bins| bins.iter().map(|b| b.count).max().unwrap_or(0))
        .collect();

    let margin_left = 110.0_f32;
    let margin_top = 40.0_f32;
    let plot_w = (options.width as f32 - margin_left - 8.0).max(16.0);
    let plot_h = (options.height as f32 - margin_top - 8.0).max(16.0);
    let cell_w = plot_w / k as f32;
    let cell_h = plot_h / k as f32;

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        if let Some(title) = options.title {
            let style = ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);
            let x = ((options.width as f32 - estimate_text_width(title, 16.0)) / 2.0).max(8.0);
            root.draw_text(title, &style, i32pt(x, 12.0)).map_err(backend_err)?;
        }

        let label_style = ("sans-serif", 10, &TEXT_COLOR).into_text_style(&root);
        let col_style = ("sans-serif", 10, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);

        for i in 0..k {
            // Row label (left).
            root.draw_text(
                &columns[i].0,
                &label_style,
                i32pt(8.0, margin_top + (i as f32 + 0.5) * cell_h - 6.0),
            )
            .map_err(backend_err)?;

            for j in 0..k {
                let x0 = margin_left + j as f32 * cell_w;
                let y0 = margin_top + i as f32 * cell_h;
                let pad = 4.0_f32;
                let inner_x0 = x0 + pad;
                let inner_y0 = y0 + pad;
                let inner_w = (cell_w - 2.0 * pad).max(1.0);
                let inner_h = (cell_h - 2.0 * pad).max(1.0);

                // Cell frame.
                let frame = Rectangle::new(
                    [i32pt(x0, y0), i32pt(x0 + cell_w, y0 + cell_h)],
                    ShapeStyle::from(RGBColor(0xff, 0xff, 0xff)).stroke_width(1).filled(),
                );
                root.draw(&frame).map_err(backend_err)?;

                if i == j {
                    // Diagonal: histogram of column i (x = value, height = count).
                    let bins = &hist_bins[i];
                    let max_count = hist_max_count[i].max(1) as f32;
                    let (r_min, r_max) = ranges[i];
                    let range = (r_max - r_min).max(1e-12) as f32;
                    for bin in bins {
                        let bx0 = inner_x0 + (bin.x_start - r_min) as f32 / range * inner_w;
                        let bx1 = inner_x0 + (bin.x_end - r_min) as f32 / range * inner_w;
                        let height = bin.count as f32 / max_count * inner_h;
                        let rect = Rectangle::new(
                            [i32pt(bx0, inner_y0 + inner_h - height), i32pt(bx1, inner_y0 + inner_h)],
                            ShapeStyle::from(HIST_COLOR).stroke_width(0).filled(),
                        );
                        root.draw(&rect).map_err(backend_err)?;
                    }
                } else {
                    // Off-diagonal: scatter of column j (x) vs column i (y).
                    let (x_min, x_max) = ranges[j];
                    let (y_min, y_max) = ranges[i];
                    let x_range = (x_max - x_min).max(1e-12) as f32;
                    let y_range = (y_max - y_min).max(1e-12) as f32;
                    let style = ShapeStyle::from(SCATTER_COLOR).filled();
                    for (&x, &y) in clean[j].iter().zip(clean[i].iter()) {
                        let (x, y) = (x as f32, y as f32);
                        let px = inner_x0 + (x - x_min as f32) / x_range * inner_w;
                        let py = inner_y0 + inner_h - (y - y_min as f32) / y_range * inner_h;
                        root.draw(&Circle::new(i32pt(px, py), 2.0, style)).map_err(backend_err)?;
                    }
                }

                // Column header above the top row.
                if i == 0 {
                    root.draw_text(
                        &columns[j].0,
                        &col_style,
                        i32pt(x0 + cell_w / 2.0 - estimate_text_width(&columns[j].0, 10.0) / 2.0, margin_top - 24.0),
                    )
                    .map_err(backend_err)?;
                }
            }
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 3. Mosaic plot
// ---------------------------------------------------------------------------

/// Backend-neutral 2-D contingency table.
#[derive(Debug, Clone, PartialEq)]
pub struct MosaicTable {
    pub row_labels: Vec<String>,
    pub col_labels: Vec<String>,
    /// `counts[i][j]` = count of (row_labels[i], col_labels[j]).
    pub counts: Vec<Vec<u64>>,
}

impl MosaicTable {
    pub fn row_total(&self, i: usize) -> u64 {
        self.counts[i].iter().sum()
    }
    pub fn col_total(&self, j: usize) -> u64 {
        self.counts.iter().map(|row| row[j]).sum()
    }
    pub fn grand_total(&self) -> u64 {
        self.counts.iter().flatten().sum()
    }
    pub fn validate(&self) -> Result<(), LeapError> {
        if self.row_labels.is_empty() || self.col_labels.is_empty() {
            return Err(LeapError::InvalidInput("mosaic table requires row and column labels".into()));
        }
        if self.counts.len() != self.row_labels.len() {
            return Err(LeapError::InvalidInput("mosaic table row count mismatch".into()));
        }
        for row in &self.counts {
            if row.len() != self.col_labels.len() {
                return Err(LeapError::InvalidInput("mosaic table column count mismatch".into()));
            }
        }
        if self.grand_total() == 0 {
            return Err(LeapError::InsufficientData("mosaic table is empty".into()));
        }
        Ok(())
    }
}

/// Options for the mosaic SVG renderer.
#[derive(Debug, Clone)]
pub struct MosaicOptions<'a> {
    pub width: u32,
    pub height: u32,
    pub title: Option<&'a str>,
}

impl<'a> Default for MosaicOptions<'a> {
    fn default() -> Self {
        Self { width: 640, height: 480, title: None }
    }
}

/// Render a mosaic plot as a deterministic SVG string. Column widths are
/// proportional to column totals; tiles within a column are stacked with
/// heights proportional to cell counts within that column. Cells whose
/// share of the grand total is at least 1% and whose box is large enough
/// carry a `share% (n=value)` annotation.
pub fn render_mosaic_svg(
    table: &MosaicTable,
    options: &MosaicOptions<'_>,
) -> Result<String, SvgError> {
    table.validate().map_err(|e| SvgError::InvalidSpec(e.to_string()))?;

    let n_rows = table.row_labels.len();
    let n_cols = table.col_labels.len();
    let grand = table.grand_total() as f64;
    let margin_left = 40.0_f32;
    let margin_top = 56.0_f32;
    let margin_bottom = 48.0_f32;
    let margin_right = 16.0_f32;
    let plot_w = (options.width as f32 - margin_left - margin_right).max(16.0);
    let plot_h = (options.height as f32 - margin_top - margin_bottom).max(16.0);

    // Column widths proportional to column totals.
    let col_widths: Vec<f32> = (0..n_cols)
        .map(|j| table.col_total(j) as f64 / grand * plot_w as f64)
        .map(|w| w as f32)
        .collect();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        if let Some(title) = options.title {
            let style = ("sans-serif", 16, FontStyle::Bold, &TEXT_COLOR).into_text_style(&root);
            let x = ((options.width as f32 - estimate_text_width(title, 16.0)) / 2.0).max(8.0);
            root.draw_text(title, &style, i32pt(x, 14.0)).map_err(backend_err)?;
        }

        let label_style = ("sans-serif", 11, &TEXT_COLOR).into_text_style(&root);
        let tile_style = ("sans-serif", 10, &TEXT_COLOR).into_text_style(&root);
        let tile_style_inv = ("sans-serif", 10, &BG_COLOR).into_text_style(&root);

        let mut x = margin_left;
        for (j, &width) in col_widths.iter().enumerate() {
            let col_total = table.col_total(j);
            // Column label centered under the column.
            root.draw_text(
                &table.col_labels[j],
                &label_style,
                i32pt(x + width / 2.0 - estimate_text_width(&table.col_labels[j], 11.0) / 2.0, margin_top + plot_h + 12.0),
            )
            .map_err(backend_err)?;

            let mut y = margin_top;
            for i in 0..n_rows {
                let count = table.counts[i][j];
                if count == 0 {
                    continue;
                }
                let share = count as f64 / col_total as f64;
                let height = (share * plot_h as f64) as f32;
                let color = MOSAIC_PALETTE[i % MOSAIC_PALETTE.len()];
                let rect = Rectangle::new(
                    [i32pt(x, y), i32pt(x + width, y + height)],
                    ShapeStyle::from(color).stroke_width(1).filled(),
                );
                root.draw(&rect).map_err(backend_err)?;

                let total_share = count as f64 / grand;
                if total_share >= 0.01 && height > 22.0 && width > 64.0 {
                    let annotation = format!("{:.0}% (n={})", total_share * 100.0, count);
                    let style = if i % 2 == 0 { &tile_style_inv } else { &tile_style };
                    let text_x = x + width / 2.0 - estimate_text_width(&annotation, 10.0) / 2.0;
                    let text_y = y + height / 2.0 - 6.0;
                    root.draw_text(&annotation, style, i32pt(text_x, text_y)).map_err(backend_err)?;
                }
                y += height;
            }
            x += width;
        }

        // Legend of row levels.
        let legend_style = ("sans-serif", 10, &TEXT_COLOR).into_text_style(&root);
        let mut legend_x = margin_left;
        let legend_y = margin_top - 24.0;
        for i in 0..n_rows {
            let color = MOSAIC_PALETTE[i % MOSAIC_PALETTE.len()];
            let swatch = Rectangle::new(
                [i32pt(legend_x, legend_y), i32pt(legend_x + 12.0, legend_y + 12.0)],
                ShapeStyle::from(color).stroke_width(0).filled(),
            );
            root.draw(&swatch).map_err(backend_err)?;
            root.draw_text(
                &table.row_labels[i],
                &legend_style,
                i32pt(legend_x + 16.0, legend_y),
            )
            .map_err(backend_err)?;
            legend_x += 20.0 + estimate_text_width(&table.row_labels[i], 10.0) + 12.0;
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

    fn sample_columns() -> Vec<(String, Vec<f64>)> {
        let n = 60;
        let a: Vec<f64> = (0..n).map(|i| i as f64 * 0.5).collect();
        let b: Vec<f64> = (0..n).map(|i| i as f64 * 0.9 + 3.0).collect();
        let c: Vec<f64> = (0..n).map(|i| (i as f64 * 0.7).sin() * 5.0).collect();
        vec![
            ("a".to_string(), a),
            ("b".to_string(), b),
            ("c".to_string(), c),
        ]
    }

    #[test]
    fn heatmap_builds_symmetric_correlation_matrix() {
        let cols = sample_columns();
        let m = build_correlation_matrix(&cols).unwrap();
        assert_eq!(m.dimension(), 3);
        for i in 0..3 {
            assert!((m.values[i][i] - 1.0).abs() < 1e-12);
            for j in 0..3 {
                assert!((m.values[i][j] - m.values[j][i]).abs() < 1e-12);
                assert!((-1.0..=1.0).contains(&m.values[i][j]));
            }
        }
        // a and b are strongly positively correlated.
        assert!(m.values[0][1] > 0.9);
    }

    #[test]
    fn heatmap_rejects_bad_input() {
        assert!(build_correlation_matrix(&[]).is_err());
        assert!(build_correlation_matrix(&[("x".into(), vec![1.0])]).is_err());
        assert!(build_correlation_matrix(&[("x".into(), vec![f64::NAN, 2.0])]).is_err());
        assert!(build_correlation_matrix(&[
            ("x".into(), vec![1.0, 2.0, 3.0]),
            ("y".into(), vec![1.0, 2.0]),
        ])
        .is_err());
    }

    #[test]
    fn heatmap_svg_is_deterministic_and_annotated() {
        let cols = sample_columns();
        let m = build_correlation_matrix(&cols).unwrap();
        let opts = HeatmapOptions { width: 480, height: 420, title: Some("Corr") };
        let svg1 = render_heatmap_svg(&m, &opts).unwrap();
        let svg2 = render_heatmap_svg(&m, &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Corr"));
        assert!(svg1.contains("1.00"), "diagonal annotation missing: {svg1}");
        assert!(svg1.contains("fill="), "cells not filled: {svg1}");
    }

    #[test]
    fn heatmap_uses_diverging_scale() {
        // Positive values redder than white; negative values bluer than white.
        let red = diverging_color(1.0);
        let blue = diverging_color(-1.0);
        let white = diverging_color(0.0);
        assert!(red.0 > red.1 && red.0 > red.2); // redder than neutral
        assert!(blue.2 > blue.0 && blue.2 > blue.1); // bluer than neutral
        assert!(red.0 < white.0 && blue.2 < white.2); // both darker than white
        assert!(white.0 > 200 && white.1 > 200 && white.2 > 200);
    }

    #[test]
    fn splom_svg_is_deterministic_and_grid_filled() {
        let cols = sample_columns();
        let opts = SplomOptions { width: 480, height: 480, title: Some("SPLOM"), bins: 8 };
        let svg1 = render_splom_svg(&cols, &opts).unwrap();
        let svg2 = render_splom_svg(&cols, &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("SPLOM"));
        // Diagonal histograms present (steel blue fill).
        assert!(svg1.contains("#4A7BBB") || svg1.contains("#4a7bbb"), "diagonal histogram missing: {svg1}");
        // Scatter dots present (blue fill).
        assert!(svg1.contains("#3366BB") || svg1.contains("#3366bb"), "scatter missing: {svg1}");
    }

    #[test]
    fn splom_rejects_bad_input() {
        assert!(render_splom_svg(&[], &SplomOptions::default()).is_err());
        assert!(render_splom_svg(&[("x".into(), vec![1.0])], &SplomOptions::default()).is_err());
        assert!(render_splom_svg(
            &[("x".into(), vec![1.0, 2.0, f64::NAN]), ("y".into(), vec![1.0, 2.0, 3.0])],
            &SplomOptions::default()
        )
        .is_err());
        assert!(render_splom_svg(
            &[("x".into(), vec![1.0, 2.0, 3.0]), ("y".into(), vec![1.0, 2.0])],
            &SplomOptions::default()
        )
        .is_err());
    }

    #[test]
    fn splom_diagonal_histogram_counts_match_input() {
        let cols = sample_columns();
        let c = &cols[0].1;
        let bins = compute_histogram(c, 10).unwrap();
        let total: u64 = bins.iter().map(|b| b.count).sum();
        assert_eq!(total, c.len() as u64);
    }

    #[test]
    fn mosaic_table_validates() {
        let table = MosaicTable {
            row_labels: vec!["r1".into(), "r2".into()],
            col_labels: vec!["c1".into(), "c2".into()],
            counts: vec![vec![1, 2], vec![3, 4]],
        };
        assert_eq!(table.row_total(0), 3);
        assert_eq!(table.col_total(1), 6);
        assert_eq!(table.grand_total(), 10);
        assert!(table.validate().is_ok());

        let bad = MosaicTable {
            row_labels: vec!["r1".into()],
            col_labels: vec!["c1".into(), "c2".into()],
            counts: vec![vec![1]],
        };
        assert!(bad.validate().is_err());

        let empty = MosaicTable {
            row_labels: vec!["r1".into()],
            col_labels: vec!["c1".into()],
            counts: vec![vec![0]],
        };
        assert!(empty.validate().is_err());
    }

    #[test]
    fn mosaic_svg_is_deterministic_and_proportional() {
        let table = MosaicTable {
            row_labels: vec!["low".into(), "high".into()],
            col_labels: vec!["small".into(), "large".into()],
            counts: vec![vec![10, 30], vec![5, 20]],
        };
        let opts = MosaicOptions { width: 480, height: 420, title: Some("Mosaic") };
        let svg1 = render_mosaic_svg(&table, &opts).unwrap();
        let svg2 = render_mosaic_svg(&table, &opts).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("Mosaic"));
        assert!(svg1.contains("low") && svg1.contains("high"));
        assert!(svg1.contains("small") && svg1.contains("large"));
        assert!(svg1.contains("%"), "missing tile share annotations: {svg1}");
        assert!(svg1.contains("n="), "cell counts missing: {svg1}");
    }

    #[test]
    fn mosaic_svg_rejects_invalid_table() {
        let bad = MosaicTable {
            row_labels: vec!["r1".into()],
            col_labels: vec!["c1".into()],
            counts: vec![vec![0]],
        };
        assert!(render_mosaic_svg(&bad, &MosaicOptions::default()).is_err());
    }
}
