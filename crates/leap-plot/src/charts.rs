//! Declarative chart data builders (GPL-3.0-or-later).
//!
//! These builders turn plain column data plus an explicit [`SelectionSet`]
//! into backend-neutral, renderable chart data. Selection semantics are
//! exact: every eligible row appears in the built data exactly once, and is
//! partitioned into either the selected or the unselected partition. Rows
//! are never implicitly excluded from the dataset just because they are not
//! selected — selection is a visual/attribute partition, not a filter.

use leap_core::{LeapError, RowId, SelectionSet, Units};
use serde::{Deserialize, Serialize};

/// Axis-aligned range with a non-degenerate span.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AxisRange {
    pub min: f64,
    pub max: f64,
}

impl AxisRange {
    /// Build a range from raw values. If all values equal (or there is only
    /// one), the span is widened symmetrically by `pad` so the axis is never
    /// zero-width.
    fn from_values<I: IntoIterator<Item = f64>>(values: I, pad: f64) -> Self {
        let mut iter = values.into_iter();
        let Some(first) = iter.next() else {
            return Self { min: 0.0, max: 1.0 };
        };
        let mut min = first;
        let mut max = first;
        for v in iter {
            if v < min {
                min = v;
            }
            if v > max {
                max = v;
            }
        }
        if min == max {
            min -= pad;
            max += pad;
        }
        Self { min, max }
    }

    /// Total span, never zero.
    pub fn span(&self) -> f64 {
        self.max - self.min
    }
}

fn sanitize_f64(v: f64, what: &str) -> Result<f64, LeapError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(LeapError::InvalidInput(format!("{what} must be finite, got {v}")))
    }
}

/// One scatter point, pre-marked as selected or unselected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScatterPoint {
    pub row_id: RowId,
    pub x: f64,
    pub y: f64,
    pub selected: bool,
}

/// Backend-neutral scatter chart data. Contains the FULL dataset: `points`
/// includes both selected and unselected rows; selection never excludes rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScatterPlotData {
    pub points: Vec<ScatterPoint>,
    pub x_range: AxisRange,
    pub y_range: AxisRange,
    pub x_units: Units,
    pub y_units: Units,
    pub selected_count: usize,
}

impl ScatterPlotData {
    pub fn total_count(&self) -> usize {
        self.points.len()
    }
    pub fn unselected_count(&self) -> usize {
        self.points.len() - self.selected_count
    }
    pub fn selected_points(&self) -> impl Iterator<Item = &ScatterPoint> {
        self.points.iter().filter(|p| p.selected)
    }
    pub fn unselected_points(&self) -> impl Iterator<Item = &ScatterPoint> {
        self.points.iter().filter(|p| !p.selected)
    }
}

/// Build scatter chart data from `(row_id, x, y)` records.
///
/// The axis ranges are computed over the full dataset (selected and
/// unselected alike). `selection` may be empty ("no rows selected"); it is
/// never treated as "everything excluded".
pub fn build_scatter_plot(
    points: Vec<(RowId, f64, f64)>,
    selection: &SelectionSet,
    x_units: Units,
    y_units: Units,
) -> Result<ScatterPlotData, LeapError> {
    if points.is_empty() {
        return Err(LeapError::InvalidInput("scatter requires at least one point".into()));
    }
    let mut out = Vec::with_capacity(points.len());
    let mut selected_count = 0usize;
    for (row_id, x, y) in points {
        let x = sanitize_f64(x, "x value")?;
        let y = sanitize_f64(y, "y value")?;
        let selected = selection.contains(row_id);
        if selected {
            selected_count += 1;
        }
        out.push(ScatterPoint { row_id, x, y, selected });
    }
    let x_range = AxisRange::from_values(out.iter().map(|p| p.x), 0.5);
    let y_range = AxisRange::from_values(out.iter().map(|p| p.y), 0.5);
    Ok(ScatterPlotData {
        points: out,
        x_range,
        y_range,
        x_units,
        y_units,
        selected_count,
    })
}

/// One histogram bin with full-dataset and selected counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistogramBinData {
    pub x_start: f64,
    pub x_end: f64,
    /// Total count across the full dataset (selected + unselected).
    pub total: u64,
    /// How many of those rows are in the selection.
    pub selected: u64,
}

/// Backend-neutral histogram chart data. The full dataset is always counted;
/// selected counts are a partition of the totals, never a replacement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistogramPlotData {
    pub bins: Vec<HistogramBinData>,
    pub x_range: AxisRange,
    pub x_units: Units,
    pub n_total: u64,
    pub n_selected: u64,
}

impl HistogramPlotData {
    pub fn total_count(&self) -> u64 {
        self.n_total
    }
    pub fn unselected_count(&self) -> u64 {
        self.n_total - self.n_selected
    }
}

/// Build histogram chart data over `(row_id, value)` records with `bin_count`
/// bins spanning the full dataset range. Empty selection is valid and yields
/// zero selected counts per bin.
pub fn build_histogram(
    points: Vec<(RowId, f64)>,
    selection: &SelectionSet,
    bin_count: u32,
    x_units: Units,
) -> Result<HistogramPlotData, LeapError> {
    if points.is_empty() {
        return Err(LeapError::InvalidInput("histogram requires at least one value".into()));
    }
    if bin_count == 0 {
        return Err(LeapError::InvalidInput("histogram requires at least one bin".into()));
    }
    let values: Vec<(RowId, f64)> = points
        .into_iter()
        .map(|(id, v)| sanitize_f64(v, "value").map(|v| (id, v)))
        .collect::<Result<_, _>>()?;
    let x_range = AxisRange::from_values(values.iter().map(|(_, v)| *v), 0.5);
    let span = x_range.span();
    let bin_width = span / bin_count as f64;
    let mut bins = Vec::with_capacity(bin_count as usize);
    for i in 0..bin_count {
        let x_start = x_range.min + i as f64 * bin_width;
        let x_end = x_range.min + (i as f64 + 1.0) * bin_width;
        bins.push(HistogramBinData { x_start, x_end, total: 0, selected: 0 });
    }
    let mut n_selected = 0u64;
    for (row_id, v) in &values {
        // Clamp the right edge into the last bin.
        let mut idx = ((v - x_range.min) / bin_width) as usize;
        if idx >= bin_count as usize {
            idx = bin_count as usize - 1;
        }
        bins[idx].total += 1;
        if selection.contains(*row_id) {
            bins[idx].selected += 1;
            n_selected += 1;
        }
    }
    let n_total = values.len() as u64;
    Ok(HistogramPlotData {
        bins,
        x_range,
        x_units,
        n_total,
        n_selected,
    })
}

/// One residual-vs-fitted point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResidualPoint {
    pub row_id: RowId,
    pub fitted: f64,
    pub residual: f64,
    pub selected: bool,
}

/// Backend-neutral residual-vs-fitted chart data. Contains the full dataset;
/// selection is a partition, not a filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResidualVsFittedPlotData {
    pub points: Vec<ResidualPoint>,
    pub x_range: AxisRange,
    pub y_range: AxisRange,
    pub x_units: Units,
    pub y_units: Units,
    /// Mean residual over the full dataset (selected + unselected).
    pub mean_residual: f64,
    pub selected_count: usize,
}

impl ResidualVsFittedPlotData {
    pub fn total_count(&self) -> usize {
        self.points.len()
    }
    pub fn unselected_count(&self) -> usize {
        self.points.len() - self.selected_count
    }
    pub fn selected_points(&self) -> impl Iterator<Item = &ResidualPoint> {
        self.points.iter().filter(|p| p.selected)
    }
    pub fn unselected_points(&self) -> impl Iterator<Item = &ResidualPoint> {
        self.points.iter().filter(|p| !p.selected)
    }
}

/// Build residual-vs-fitted chart data from `(row_id, fitted, residual)`
/// records. Empty selection is valid ("no rows selected").
pub fn build_residual_vs_fitted(
    points: Vec<(RowId, f64, f64)>,
    selection: &SelectionSet,
    x_units: Units,
    y_units: Units,
) -> Result<ResidualVsFittedPlotData, LeapError> {
    if points.is_empty() {
        return Err(LeapError::InvalidInput(
            "residual-vs-fitted requires at least one point".into(),
        ));
    }
    let mut out = Vec::with_capacity(points.len());
    let mut selected_count = 0usize;
    let mut residual_sum = 0.0;
    for (row_id, fitted, residual) in points {
        let fitted = sanitize_f64(fitted, "fitted value")?;
        let residual = sanitize_f64(residual, "residual value")?;
        let selected = selection.contains(row_id);
        if selected {
            selected_count += 1;
        }
        residual_sum += residual;
        out.push(ResidualPoint { row_id, fitted, residual, selected });
    }
    let mean_residual = residual_sum / out.len() as f64;
    let x_range = AxisRange::from_values(out.iter().map(|p| p.fitted), 0.5);
    let y_range = AxisRange::from_values(out.iter().map(|p| p.residual), 0.5);
    Ok(ResidualVsFittedPlotData {
        points: out,
        x_range,
        y_range,
        x_units,
        y_units,
        mean_residual,
        selected_count,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(ids: &[u64]) -> SelectionSet {
        SelectionSet::from_ids(ids.iter().map(|&i| RowId(i)))
    }

    // -- Scatter -----------------------------------------------------------

    #[test]
    fn scatter_preserves_full_dataset_and_partitions_selection() {
        let pts: Vec<(RowId, f64, f64)> =
            (0..10).map(|i| (RowId(i), i as f64, (i * 2) as f64)).collect();
        let selection = sel(&[1, 3, 5]);
        let data = build_scatter_plot(pts, &selection, Units::new("m"), Units::new("s")).unwrap();

        assert_eq!(data.total_count(), 10);
        assert_eq!(data.selected_count, 3);
        assert_eq!(data.unselected_count(), 7);
        let selected: Vec<RowId> = data.selected_points().map(|p| p.row_id).collect();
        assert_eq!(selected, vec![RowId(1), RowId(3), RowId(5)]);
        let unselected: Vec<RowId> = data.unselected_points().map(|p| p.row_id).collect();
        assert_eq!(unselected.len(), 7);
        // Full dataset counts preserved: selected + unselected == total.
        assert_eq!(data.selected_count + data.unselected_count(), data.total_count());
    }

    #[test]
    fn scatter_axis_ranges_cover_full_dataset_not_just_selected() {
        let pts: Vec<(RowId, f64, f64)> = vec![
            (RowId(0), 0.0, 0.0),
            (RowId(1), 100.0, 100.0),
            (RowId(2), -100.0, -100.0),
        ];
        // Only select the middle point; range must still span the unselected extremes.
        let selection = sel(&[1]);
        let data = build_scatter_plot(pts, &selection, Units::none(), Units::none()).unwrap();
        assert_eq!(data.x_range.min, -100.0);
        assert_eq!(data.x_range.max, 100.0);
        assert_eq!(data.y_range.min, -100.0);
        assert_eq!(data.y_range.max, 100.0);
    }

    #[test]
    fn scatter_empty_selection_is_valid() {
        let pts: Vec<(RowId, f64, f64)> = vec![(RowId(0), 1.0, 2.0), (RowId(1), 3.0, 4.0)];
        let data = build_scatter_plot(pts, &SelectionSet::new(), Units::none(), Units::none()).unwrap();
        assert_eq!(data.selected_count, 0);
        assert_eq!(data.unselected_count(), 2);
        assert!(data.selected_points().next().is_none());
    }

    #[test]
    fn scatter_units_propagate() {
        let pts = vec![(RowId(0), 1.0, 2.0)];
        let data = build_scatter_plot(
            pts,
            &SelectionSet::new(),
            Units::new("kg"),
            Units::new("m/s"),
        )
        .unwrap();
        assert_eq!(data.x_units.as_deref(), Some("kg"));
        assert_eq!(data.y_units.as_deref(), Some("m/s"));
    }

    #[test]
    fn scatter_degenerate_range_is_widened() {
        let pts = vec![(RowId(0), 5.0, 5.0), (RowId(1), 5.0, 5.0)];
        let data = build_scatter_plot(pts, &SelectionSet::new(), Units::none(), Units::none()).unwrap();
        assert!(data.x_range.span() > 0.0);
        assert!(data.y_range.span() > 0.0);
        assert!(data.x_range.min < 5.0 && data.x_range.max > 5.0);
    }

    #[test]
    fn scatter_rejects_empty_and_non_finite() {
        assert!(build_scatter_plot(vec![], &SelectionSet::new(), Units::none(), Units::none()).is_err());
        let bad = vec![(RowId(0), f64::NAN, 1.0)];
        assert!(build_scatter_plot(bad, &SelectionSet::new(), Units::none(), Units::none()).is_err());
        let bad = vec![(RowId(0), 1.0, f64::INFINITY)];
        assert!(build_scatter_plot(bad, &SelectionSet::new(), Units::none(), Units::none()).is_err());
    }

    // -- Histogram ---------------------------------------------------------

    #[test]
    fn histogram_totals_match_full_dataset_and_selected_is_subset() {
        let pts: Vec<(RowId, f64)> = (0..20).map(|i| (RowId(i), i as f64)).collect();
        let selection = sel(&[0, 5, 10, 15]);
        let data = build_histogram(pts, &selection, 4, Units::new("g")).unwrap();

        let total: u64 = data.bins.iter().map(|b| b.total).sum();
        let selected: u64 = data.bins.iter().map(|b| b.selected).sum();
        assert_eq!(total, 20);
        assert_eq!(selected, 4);
        assert_eq!(data.n_total, 20);
        assert_eq!(data.n_selected, 4);
        assert_eq!(data.unselected_count(), 16);
        for b in &data.bins {
            assert!(b.selected <= b.total);
            assert!(b.x_end > b.x_start);
        }
        // Bins are contiguous and cover the range.
        assert_eq!(data.bins.first().unwrap().x_start, data.x_range.min);
        assert!((data.bins.last().unwrap().x_end - data.x_range.max).abs() < 1e-9);
    }

    #[test]
    fn histogram_empty_selection_counts_zero_selected() {
        let pts: Vec<(RowId, f64)> = (0..6).map(|i| (RowId(i), i as f64)).collect();
        let data = build_histogram(pts, &SelectionSet::new(), 3, Units::none()).unwrap();
        assert_eq!(data.n_selected, 0);
        for b in &data.bins {
            assert_eq!(b.selected, 0);
        }
        assert_eq!(data.bins.iter().map(|b| b.total).sum::<u64>(), 6);
    }

    #[test]
    fn histogram_selected_partition_matches_scatter_semantics() {
        let pts: Vec<(RowId, f64)> = vec![(RowId(7), 1.0), (RowId(8), 2.0), (RowId(9), 3.0)];
        let selection = sel(&[8]);
        let data = build_histogram(pts, &selection, 2, Units::none()).unwrap();
        let total_selected: u64 = data.bins.iter().map(|b| b.selected).sum();
        assert_eq!(total_selected, 1);
        let total: u64 = data.bins.iter().map(|b| b.total).sum();
        assert_eq!(total, 3);
    }

    #[test]
    fn histogram_right_edge_falls_in_last_bin() {
        let pts = vec![(RowId(0), 0.0), (RowId(1), 10.0)];
        let data = build_histogram(pts, &SelectionSet::new(), 2, Units::none()).unwrap();
        let last = data.bins.last().unwrap();
        assert_eq!(last.total, 1);
        assert_eq!(data.bins.first().unwrap().total, 1);
    }

    #[test]
    fn histogram_units_and_degenerate_range() {
        let pts = vec![(RowId(0), 3.0), (RowId(1), 3.0)];
        let data = build_histogram(pts, &SelectionSet::new(), 2, Units::new("Hz")).unwrap();
        assert_eq!(data.x_units.as_deref(), Some("Hz"));
        assert!(data.x_range.span() > 0.0);
        assert_eq!(data.n_total, 2);
    }

    #[test]
    fn histogram_rejects_empty_and_zero_bins() {
        assert!(build_histogram(vec![], &SelectionSet::new(), 4, Units::none()).is_err());
        let pts = vec![(RowId(0), 1.0)];
        assert!(build_histogram(pts.clone(), &SelectionSet::new(), 0, Units::none()).is_err());
        let bad = vec![(RowId(0), f64::NAN)];
        assert!(build_histogram(bad, &SelectionSet::new(), 3, Units::none()).is_err());
        // Silence unused warning for pts (kept for symmetry with other tests).
        let _ = pts;
    }

    // -- Residual vs fitted --------------------------------------------------

    #[test]
    fn residual_preserves_full_dataset_and_partitions() {
        let pts: Vec<(RowId, f64, f64)> =
            (0..5).map(|i| (RowId(i), i as f64, (i % 2) as f64 - 0.5)).collect();
        let selection = sel(&[0, 2, 4]);
        let data =
            build_residual_vs_fitted(pts, &selection, Units::new("fit"), Units::new("resid")).unwrap();

        assert_eq!(data.total_count(), 5);
        assert_eq!(data.selected_count, 3);
        assert_eq!(data.unselected_count(), 2);
        let selected: Vec<RowId> = data.selected_points().map(|p| p.row_id).collect();
        assert_eq!(selected, vec![RowId(0), RowId(2), RowId(4)]);
        assert_eq!(data.x_units.as_deref(), Some("fit"));
        assert_eq!(data.y_units.as_deref(), Some("resid"));
    }

    #[test]
    fn residual_empty_selection_is_valid() {
        let pts = vec![(RowId(0), 1.0, 0.5), (RowId(1), 2.0, -0.5)];
        let data = build_residual_vs_fitted(pts, &SelectionSet::new(), Units::none(), Units::none()).unwrap();
        assert_eq!(data.selected_count, 0);
        assert_eq!(data.unselected_count(), 2);
        assert!(data.selected_points().next().is_none());
    }

    #[test]
    fn residual_mean_over_full_dataset_not_selected_only() {
        let pts = vec![
            (RowId(0), 0.0, 1.0),
            (RowId(1), 1.0, -1.0),
            (RowId(2), 2.0, 10.0),
        ];
        // Select the two large-residual rows; mean must still be over all three.
        let selection = sel(&[1, 2]);
        let data = build_residual_vs_fitted(pts, &selection, Units::none(), Units::none()).unwrap();
        assert!((data.mean_residual - (1.0 - 1.0 + 10.0) / 3.0).abs() < 1e-12);
    }

    #[test]
    fn residual_ranges_cover_full_dataset() {
        let pts = vec![
            (RowId(0), 0.0, 0.0),
            (RowId(1), 100.0, 50.0),
            (RowId(2), -100.0, -50.0),
        ];
        let data = build_residual_vs_fitted(
            pts,
            &sel(&[1]),
            Units::none(),
            Units::none(),
        )
        .unwrap();
        assert_eq!(data.x_range.min, -100.0);
        assert_eq!(data.x_range.max, 100.0);
        assert_eq!(data.y_range.min, -50.0);
        assert_eq!(data.y_range.max, 50.0);
    }

    #[test]
    fn residual_rejects_empty_and_non_finite() {
        assert!(build_residual_vs_fitted(
            vec![],
            &SelectionSet::new(),
            Units::none(),
            Units::none()
        )
        .is_err());
        let bad = vec![(RowId(0), f64::NAN, 0.0)];
        assert!(build_residual_vs_fitted(bad, &SelectionSet::new(), Units::none(), Units::none()).is_err());
    }

    // -- Cross-cutting ------------------------------------------------------

    #[test]
    fn scatter_data_serde_roundtrip() {
        let pts = vec![(RowId(1), 1.0, 2.0)];
        let data = build_scatter_plot(
            pts,
            &sel(&[1]),
            Units::new("u"),
            Units::none(),
        )
        .unwrap();
        let json = serde_json::to_string(&data).unwrap();
        let back: ScatterPlotData = serde_json::from_str(&json).unwrap();
        assert_eq!(back, data);
    }
}
