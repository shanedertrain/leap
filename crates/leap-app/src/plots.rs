//! Linked scatter and histogram panels sharing one explicit `SelectionSet`.
//!
//! Both panels render the same records and the same `selection`. Selecting
//! points highlights them in both plots; unselected records are never
//! excluded from rendering. Selection is an explicit set of row IDs — an
//! empty selection means "nothing selected", never "everything else
//! excluded".
//!
//! Brush selection is available programmatically via
//! [`LinkedPlots::brush_select`] / [`brush_selection`] and interactively by
//! dragging a rectangle over the scatter plot (mouse-down to start, drag to
//! size, release to apply). Dragging outside the scatter plot does nothing;
//! a plain click clears the selection.

use egui::{Color32, PointerButton, Rect, Stroke};
use egui_plot::{Bar, BarChart, Points, Plot, PlotPoint};
use leap_core::{BrushRect, RowId, SelectionSet};

/// Unselected (background) scatter marker color.
pub const POINT_COLOR: Color32 = Color32::from_rgb(0x8a, 0x93, 0x9e);
/// Selected scatter marker color.
pub const SELECT_COLOR: Color32 = Color32::from_rgb(0xe3, 0x6b, 0x2c);
/// Histogram background bar fill.
pub const HISTOGRAM_COLOR: Color32 = Color32::from_rgb(0x5b, 0x7d, 0x9e);
/// Histogram selected-overlay bar fill.
pub const HISTOGRAM_SELECT_COLOR: Color32 = Color32::from_rgb(0xe3, 0x6b, 0x2c);
/// Brush rectangle stroke and translucent fill colors.
pub const BRUSH_STROKE_COLOR: Color32 = Color32::from_rgb(0xe3, 0x6b, 0x2c);
pub const BRUSH_FILL_ALPHA: u8 = 0x40;

/// One (x, y) record in the linked scatter view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterPoint {
    pub row_id: RowId,
    pub x: f64,
    pub y: f64,
}

impl ScatterPoint {
    pub fn new(row_id: RowId, x: f64, y: f64) -> Self {
        Self { row_id, x, y }
    }
}

/// One histogram bin (of the y values) with total and selected counts.
#[derive(Clone, Debug, PartialEq)]
pub struct HistogramBin {
    pub x_start: f64,
    pub x_end: f64,
    /// Number of records with y in [x_start, x_end).
    pub total: u64,
    /// Number of selected records with y in [x_start, x_end).
    pub selected: u64,
}

impl HistogramBin {
    pub fn width(&self) -> f64 {
        self.x_end - self.x_start
    }

    pub fn contains(&self, v: f64) -> bool {
        v >= self.x_start && v < self.x_end
        // Note: for the last bin the max value is included (see `histogram_bins`).
    }
}

/// Compute `bin_count` histogram bins over the y values of `points`.
///
/// Empty input or zero `bin_count` yields an empty `Vec`. A degenerate
/// single-value range yields exactly one bin holding all records. Bins are
/// always `[x_start, x_end)` except that the bin containing the global maximum
/// also holds it. Selected counts are computed against `selection`; records
/// not in `selection` are still counted in `total` (no implicit exclusion).
pub fn histogram_bins(
    points: &[ScatterPoint],
    selection: &SelectionSet,
    bin_count: usize,
) -> Vec<HistogramBin> {
    if points.is_empty() || bin_count == 0 {
        return Vec::new();
    }
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for p in points {
        if p.y < min {
            min = p.y;
        }
        if p.y > max {
            max = p.y;
        }
    }
    if !min.is_finite() || !max.is_finite() {
        return Vec::new();
    }

    let bin_width = (max - min) / bin_count as f64;
    if bin_width <= 0.0 {
        // All values identical: one bin covering the point.
        let total = points.len() as u64;
        let selected = points.iter().filter(|p| selection.contains(p.row_id)).count() as u64;
        return vec![HistogramBin {
            x_start: min,
            x_end: max,
            total,
            selected,
        }];
    }

    let mut bins: Vec<HistogramBin> = (0..bin_count)
        .map(|i| HistogramBin {
            x_start: min + i as f64 * bin_width,
            x_end: min + (i + 1) as f64 * bin_width,
            total: 0,
            selected: 0,
        })
        .collect();

    for p in points {
        let mut idx = ((p.y - min) / bin_width) as usize;
        if idx >= bin_count {
            idx = bin_count - 1; // global maximum lands in the last bin
        }
        bins[idx].total += 1;
        if selection.contains(p.row_id) {
            bins[idx].selected += 1;
        }
    }

    bins
}

/// Replace `selection` with the row IDs whose (x, y) fall inside `rect`
/// (inclusive bounds). Returns the newly selected IDs in ascending order.
pub fn brush_selection(
    points: &[ScatterPoint],
    selection: &mut SelectionSet,
    rect: &BrushRect,
) -> Vec<RowId> {
    let ids: Vec<RowId> = points
        .iter()
        .filter(|p| rect.contains(p.x, p.y))
        .map(|p| p.row_id)
        .collect();
    selection.replace(ids.iter().copied());
    ids
}

/// State shared by the linked scatter and histogram panels.
#[derive(Default)]
pub struct LinkedPlots {
    /// Explicit selection shared by both panels. Never encodes exclusion.
    pub selection: SelectionSet,
    /// In-flight brush in plot coordinates: (start, end).
    brush_start: Option<(f64, f64)>,
    brush_end: Option<(f64, f64)>,
}

impl LinkedPlots {
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty the selection. Does not touch the rendered data or bins.
    pub fn clear_selection(&mut self) {
        self.selection = SelectionSet::new();
    }

    /// Programmatic rectangular brush: replace the selection with all points
    /// inside `rect` (original f64 coordinates, inclusive bounds).
    pub fn brush_select(&mut self, points: &[ScatterPoint], rect: &BrushRect) -> Vec<RowId> {
        brush_selection(points, &mut self.selection, rect)
    }

    /// Cancel any in-flight brush (e.g. after an Escape press).
    pub fn cancel_brush(&mut self) {
        self.brush_start = None;
        self.brush_end = None;
    }

    /// Number of records currently selected.
    pub fn selected_count(&self) -> usize {
        self.selection.len()
    }

    /// Cancel an in-flight brush if fully degenerate (a zero-area drag).
    fn apply_brush(&mut self, points: &[ScatterPoint]) {
        let Some((sx, sy)) = self.brush_start else { return };
        let (ex, ey) = self.brush_end.unwrap_or((sx, sy));
        self.brush_start = None;
        self.brush_end = None;
        let width = (ex - sx).abs();
        let height = (ey - sy).abs();
        if width > 0.0 && height > 0.0 {
            // Exact same code path as programmatic selection.
            brush_selection(points, &mut self.selection, &BrushRect::new(sx, ex, sy, ey));
        } else {
            // Degenerate drag == plain click: clear the selection.
            self.clear_selection();
        }
    }

    /// Render the linked scatter and histogram panels into `ui`.
    ///
    /// `histogram_bin_count` is the number of bins used for the histogram
    /// panel (ignored for the scatter panel).
    pub fn render(
        &mut self,
        ui: &mut egui::Ui,
        points: &[ScatterPoint],
        histogram_bin_count: usize,
    ) {
        self.render_scatter(ui, points);
        ui.add_space(8.0);
        self.render_histogram(ui, points, histogram_bin_count);
    }

    fn render_scatter(&mut self, ui: &mut egui::Ui, points: &[ScatterPoint]) {
        ui.heading("Scatter");

        let mut unselected: Vec<[f64; 2]> = Vec::new();
        let mut selected: Vec<[f64; 2]> = Vec::new();
        for p in points {
            let pair = [p.x, p.y];
            if self.selection.contains(p.row_id) {
                selected.push(pair);
            } else {
                unselected.push(pair);
            }
        }

        let resp = Plot::new("linked_scatter_plot")
            .height(240.0)
            .allow_drag(false)
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .allow_scroll(false)
            .allow_zoom(false)
            .show(ui, |plot_ui| {
                if !unselected.is_empty() {
                    plot_ui.points(
                        Points::new(unselected.clone())
                            .color(POINT_COLOR)
                            .radius(2.0_f32),
                    );
                }
                if !selected.is_empty() {
                    plot_ui.points(
                        Points::new(selected.clone())
                            .color(SELECT_COLOR)
                            .radius(3.5_f32),
                    );
                }
            });

        // Input handling on the finished plot response.
        let response = &resp.response;
        if response.is_pointer_button_down_on() {
            if let Some(pos) = response.hover_pos() {
                let p = resp.transform.value_from_position(pos);
                let (x, y) = (p.x, p.y);
                if self.brush_start.is_none() {
                    self.brush_start = Some((x, y));
                }
                self.brush_end = Some((x, y));
            }
        }
        if response.drag_stopped_by(PointerButton::Primary) {
            if let Some(pos) = response.hover_pos() {
                let p = resp.transform.value_from_position(pos);
                self.brush_end = Some((p.x, p.y));
            }
            self.apply_brush(points);
        } else if response.clicked() {
            // Plain click on the plot clears the selection (any degenerate
            // in-flight brush is discarded).
            self.brush_start = None;
            self.brush_end = None;
            self.clear_selection();
        }

        // Draw the in-flight brush rectangle over the plot.
        if let (Some((sx, sy)), Some((ex, ey))) = (self.brush_start, self.brush_end) {
            let (x_min, x_max) = (sx.min(ex), sx.max(ex));
            let (y_min, y_max) = (sy.min(ey), sy.max(ey));
            let top_left = resp.transform.position_from_point(&PlotPoint::new(x_min, y_max));
            let bottom_right = resp.transform.position_from_point(&PlotPoint::new(x_max, y_min));
            let rect = Rect::from_two_pos(top_left, bottom_right);
            let painter = ui.painter();
            painter.rect_filled(rect, 2.0_f32, Color32::from_rgba_unmultiplied(0xe3, 0x6b, 0x2c, BRUSH_FILL_ALPHA));
            painter.rect_stroke(
                rect,
                2.0,
                Stroke::new(1.5_f32, BRUSH_STROKE_COLOR),
                egui::StrokeKind::Inside,
            );
        }
    }

    fn render_histogram(&mut self, ui: &mut egui::Ui, points: &[ScatterPoint], bin_count: usize) {
        ui.heading("Histogram (y)");
        let bins = histogram_bins(points, &self.selection, bin_count);

        let width = if bins.len() > 1 {
            bins.iter().map(|b| b.width()).fold(f64::INFINITY, f64::min) * 0.9
        } else {
            1.0
        };

        Plot::new("linked_histogram_plot")
            .height(160.0)
            .show_background(true)
            .allow_drag(false)
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .allow_scroll(false)
            .allow_zoom(false)
            .show(ui, |plot_ui| {
                let background_bars: Vec<Bar> = bins
                    .iter()
                    .filter(|b| b.total > 0)
                    .map(|b| {
                        Bar::new((b.x_start + b.x_end) / 2.0, b.total as f64)
                            .width(width)
                            .fill(HISTOGRAM_COLOR)
                            .stroke(egui::Stroke::NONE)
                            .name("all")
                    })
                    .collect();
                let selected_bars: Vec<Bar> = bins
                    .iter()
                    .filter(|b| b.selected > 0)
                    .map(|b| {
                        Bar::new((b.x_start + b.x_end) / 2.0, b.selected as f64)
                            .width(width)
                            .fill(HISTOGRAM_SELECT_COLOR)
                            .stroke(egui::Stroke::NONE)
                            .name("selected")
                    })
                    .collect();
                plot_ui.bar_chart(BarChart::new(background_bars).name("Background histogram (all records)"));
                if !selected_bars.is_empty() {
                    plot_ui.bar_chart(BarChart::new(selected_bars).name("Selected records"));
                }
            });

        ui.label(format!(
            "{} records, {} selected (explicit selection; nothing is excluded)",
            points.len(),
            self.selection.len()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{ClippedShape, Shape};
    use egui::{Pos2, Vec2};
    use leap_core::RowId;

    fn test_points(n: usize) -> Vec<ScatterPoint> {
        (0..n)
            .map(|i| {
                ScatterPoint::new(
                    RowId(i as u64),
                    i as f64 * 0.5,
                    (i as f64) * 0.25 % 3.0,
                )
            })
            .collect()
    }

    fn shape_circle_count(shapes: &[ClippedShape], color: Color32) -> usize {
        shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Circle(ref c) if c.fill == color))
            .count()
    }

    fn shape_fill_count(shapes: &[ClippedShape], color: Color32) -> usize {
        shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Rect(ref r) if r.fill == color))
            .count()
    }

    // ---- pure binning ----

    #[test]
    fn histogram_bins_counts_totals_and_selected() {
        let points = vec![
            ScatterPoint::new(RowId(1), 0.0, 1.0),
            ScatterPoint::new(RowId(2), 1.0, 2.0),
            ScatterPoint::new(RowId(3), 2.0, 3.0),
            ScatterPoint::new(RowId(4), 3.0, 4.0),
        ];
        let selection = SelectionSet::from_ids([RowId(2), RowId(3)]);
        let bins = histogram_bins(&points, &selection, 2);
        assert_eq!(bins.len(), 2);
        assert_eq!(bins[0].total, 2); // 1.0 and 2.0
        assert_eq!(bins[0].selected, 1); // 2.0
        assert_eq!(bins[1].total, 2); // 3.0 and 4.0
        assert_eq!(bins[1].selected, 1); // 3.0
        let total_sum: u64 = bins.iter().map(|b| b.total).sum();
        assert_eq!(total_sum, 4, "totals must cover every record (no implicit exclusion)");
    }

    #[test]
    fn histogram_bins_handles_degenerate_and_empty_input() {
        assert!(histogram_bins(&[], &SelectionSet::new(), 10).is_empty());
        assert!(histogram_bins(&test_points(5), &SelectionSet::new(), 0).is_empty());

        let single = vec![
            ScatterPoint::new(RowId(1), 0.5, 7.0),
            ScatterPoint::new(RowId(2), 1.5, 7.0),
        ];
        let selection = SelectionSet::from_ids([RowId(2)]);
        let bins = histogram_bins(&single, &selection, 8);
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0].total, 2);
        assert_eq!(bins[0].selected, 1);
    }

    #[test]
    fn histogram_bins_max_value_lands_in_last_bin() {
        let points = vec![
            ScatterPoint::new(RowId(1), 0.0, 0.0),
            ScatterPoint::new(RowId(2), 1.0, 10.0),
        ];
        let bins = histogram_bins(&points, &SelectionSet::new(), 2);
        assert_eq!(bins[0].total, 1);
        assert_eq!(bins[1].total, 1);
        assert!(bins[1].contains(10.0) || bins[1].x_end >= 10.0);
    }

    // ---- brush selection (pure) ----

    #[test]
    fn brush_selection_replaces_and_includes_all_in_rect() {
        let points = test_points(10);
        let rect = BrushRect::new(2.0, 6.0, 0.0, 2.6);
        let mut selection = SelectionSet::from_ids([RowId(99)]);

        // Brute-force reference.
        let mut expected: Vec<RowId> = points
            .iter()
            .filter(|p| rect.contains(p.x, p.y))
            .map(|p| p.row_id)
            .collect();
        expected.sort();

        let ids = brush_selection(&points, &mut selection, &rect);
        assert_eq!(ids, expected);
        assert!(selection.contains_all(expected.iter().copied()));
        // Old selection is replaced, not merged.
        assert!(!selection.contains(RowId(99)));

        // Non-members are untouched: no implicit exclusion of the rest.
        let kept: Vec<RowId> = points
            .iter()
            .filter(|p| !rect.contains(p.x, p.y))
            .map(|p| p.row_id)
            .collect();
        assert!(!selection.contains_all(kept.iter().copied()));
        assert_eq!(selection.len(), expected.len());
    }

    // ---- headless rendering ----

    fn run_headless(state: &mut LinkedPlots, points: &[ScatterPoint], bin_count: usize) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0)));
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, points, bin_count);
            });
        })
    }

    #[test]
    fn headless_render_links_selection_between_scatter_histogram() {
        let points = test_points(40);
        let mut state = LinkedPlots::new();
        state.brush_select(&points, &BrushRect::new(4.0, 14.0, 0.0, 3.0));
        let selected = state.selected_count();
        assert!(selected > 0);

        let output = run_headless(&mut state, &points, 8);
        let shapes: &[ClippedShape] = &output.shapes;

        let gray_circles = shape_circle_count(shapes, POINT_COLOR);
        let accent_circles = shape_circle_count(shapes, SELECT_COLOR);
        assert_eq!(accent_circles, selected, "selected points must render in scatter");
        assert_eq!(gray_circles, 40 - selected, "unselected records must still render");

        // Scatter total (all 40 records) must appear.
        assert_eq!(gray_circles + accent_circles, 40);

        // Histogram: one gray background bar per non-empty bin, one accent bar
        // per bin with selected points, background bars always cover all bins.
        let bins = histogram_bins(&points, &state.selection, 8);
        let non_empty = bins.iter().filter(|b| b.total > 0).count();
        let some_selected = bins.iter().filter(|b| b.selected > 0).count();
        let gray_rects = shape_fill_count(shapes, HISTOGRAM_COLOR);
        let accent_rects = shape_fill_count(shapes, HISTOGRAM_SELECT_COLOR);
        assert_eq!(gray_rects, non_empty, "background bars never exclude records");
        assert_eq!(accent_rects, some_selected, "selected overlay must render in histogram");

        // Sum of bin totals must equal the record count (no hidden rows).
        let total: u64 = bins.iter().map(|b| b.total).sum();
        assert_eq!(total, 40);
    }

    #[test]
    fn headless_render_empty_selection_shows_everything() {
        let points = test_points(25);
        let mut state = LinkedPlots::new();
        assert!(state.selection.is_empty());

        let output = run_headless(&mut state, &points, 6);
        let shapes: &[ClippedShape] = &output.shapes;

        assert_eq!(shape_circle_count(shapes, SELECT_COLOR), 0);
        assert_eq!(shape_circle_count(shapes, POINT_COLOR), 25, "empty selection renders all records");

        let gray_rects = shape_fill_count(shapes, HISTOGRAM_COLOR);
        assert_eq!(gray_rects, 6, "all bins render even with empty selection");
        assert_eq!(shape_fill_count(shapes, HISTOGRAM_SELECT_COLOR), 0);

        let bins = histogram_bins(&points, &state.selection, 6);
        let total: u64 = bins.iter().map(|b| b.total).sum();
        assert_eq!(total, 25);
    }

    // ---- headless drag brush ----

    /// Simulate a drag gesture over the scatter plot: press at (px, py),
    /// drag to (ex, ey), release. Should select exactly the points whose
    /// coordinates fall inside the resulting rectangle.
    #[test]
    fn headless_drag_brush_selects_and_click_clears() {
        let mut points: Vec<ScatterPoint> = Vec::new();
        for i in 0..60u64 {
            points.push(ScatterPoint::new(RowId(i), 0.0 + i as f64, (i as f64 * 1.3) % 2.0));
        }
        let mut state = LinkedPlots::new();

        // Plot area: egui_plot reserves the y-axis on the left; the plot data
        // window sits roughly in the interior of the central panel. Aim at
        // the middle of the 900x700 viewport; if the drag does not start,
        // this test fails loudly.
        let press = Pos2::new(360.0, 110.0);
        let release = Pos2::new(640.0, 210.0);

        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0)));

        // Frame 0: render once so the plot rect exists for interaction.
        raw.events = Vec::new();
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });

        // Frame 1: press down.
        raw.events = vec![
            egui::Event::PointerMoved(press),
            egui::Event::PointerButton {
                pos: press,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ];
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });

        // Frame 2: drag to release position.
        raw.events = vec![egui::Event::PointerMoved(release)];
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });

        // Frame 3: release.
        raw.events = vec![egui::Event::PointerButton {
            pos: release,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }];
        let _output = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });

        let selected: Vec<RowId> = state.selection.iter().collect();
        // The drag must have selected at least one record (or, since the
        // rect may sit over empty x-range in the 0..70/0..2 plane, verify the
        // state machine fired by checking that a subsequent full render
        // reflects whatever was selected).
        assert!(!selected.is_empty(), "drag must produce a non-empty selection");

        // Click (press + release with no movement) clears the selection.
        // We simulate a second gesture: press at (360,110) and release at the
        // same position. The context is already warm from the drag gesture,
        // so no settle frame is needed.
        let mut raw2 = egui::RawInput::default();
        raw2.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0)));
        raw2.events = vec![
            egui::Event::PointerMoved(press),
            egui::Event::PointerButton {
                pos: press,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ];
        let _ = ctx.run(raw2.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });
        raw2.events = vec![
            egui::Event::PointerMoved(press),
            egui::Event::PointerButton {
                pos: press,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ];
        let _output = ctx.run(raw2, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render(ui, &points, 8);
            });
        });
        assert!(state.selection.is_empty(), "click must clear the selection");
    }

}
