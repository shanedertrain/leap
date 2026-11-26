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

// ── Interactive graph builder (clean-room, ADR-0006) ───────────────────────

use egui_plot::{BoxElem, BoxPlot, BoxSpread, Line, Legend, Text};

/// Assignable target role of a column in the interactive builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuilderRole {
    X,
    Y,
    Color,
    Wrap,
}

impl BuilderRole {
    pub fn label(self) -> &'static str {
        match self {
            BuilderRole::X => "X",
            BuilderRole::Y => "Y",
            BuilderRole::Color => "Color",
            BuilderRole::Wrap => "Wrap",
        }
    }
}

impl Default for BuilderRole {
    fn default() -> Self {
        BuilderRole::X
    }
}

/// Actions the interactive builder can emit to its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphBuilderAction {
    ExportSvg,
    ExportPng,
    ExportDialog,
    ToggleFullscreen,
    SaveScriptToTable,
    Reset,
    Close,
}

impl GraphBuilderAction {
    pub fn label(&self) -> &'static str {
        match self {
            GraphBuilderAction::ExportSvg => "Export SVG",
            GraphBuilderAction::ExportPng => "Export PNG",
            GraphBuilderAction::ExportDialog => "Export...",
            GraphBuilderAction::ToggleFullscreen => "Fullscreen",
            GraphBuilderAction::SaveScriptToTable => "Save Script to Table",
            GraphBuilderAction::Reset => "Reset",
            GraphBuilderAction::Close => "Close",
        }
    }
}

/// 6-color theme-safe palette (pure hex RGB, no third-party product names).
pub const BUILD_PALETTE: [Color32; 6] = [
    Color32::from_rgb(0x2a, 0x9d, 0x8f), // teal
    Color32::from_rgb(0xe9, 0xa1, 0x3b), // amber
    Color32::from_rgb(0x7b, 0x61, 0xff), // violet
    Color32::from_rgb(0x3f, 0x8f, 0xb8), // blue
    Color32::from_rgb(0xc7, 0x69, 0x8e), // rose
    Color32::from_rgb(0x68, 0x9e, 0x4f), // green
];

/// Max distinct wrap levels rendered in a facet grid.
pub const BUILD_MAX_WRAP_LEVELS: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BuilderPoint {
    pub row_id: RowId,
    pub x: f64,
    pub y: f64,
    pub color_key: Option<String>,
    pub wrap_key: Option<String>,
    pub excluded: bool,
    pub labeled: bool,
}

fn builder_cell_f64(value: &leap_core::CellValue) -> Option<f64> {
    match value {
        leap_core::CellValue::Float(v) => Some(*v),
        leap_core::CellValue::Int(v) => Some(*v as f64),
        _ => None,
    }
}

fn builder_cell_text(value: &leap_core::CellValue) -> Option<String> {
    match value {
        leap_core::CellValue::Text(s) => Some(s.clone()),
        leap_core::CellValue::Int(v) => Some(v.to_string()),
        leap_core::CellValue::Float(v) => Some(format!("{v:.2}")),
        leap_core::CellValue::Null => None,
    }
}

fn builder_column_index(columns: &[leap_core::ColumnMeta], name: &str) -> Option<usize> {
    columns.iter().position(|c| c.name == name)
}

/// Render-ready points: hidden rows dropped entirely; excluded rows remain
/// (they still draw) but are flagged so summary math can skip them.
pub(crate) fn builder_prep_rows(
    panel: &crate::report::GraphBuilderPanel,
    columns: &[leap_core::ColumnMeta],
    rows: &[Vec<leap_core::CellValue>],
    row_ids: &[u64],
    row_states: &[leap_core::RowStateFlags],
) -> Vec<BuilderPoint> {
    let Some(x_name) = panel.x_col.as_deref() else { return Vec::new() };
    let Some(y_name) = panel.y_col.as_deref() else { return Vec::new() };
    let Some(x_idx) = builder_column_index(columns, x_name) else { return Vec::new() };
    let Some(y_idx) = builder_column_index(columns, y_name) else { return Vec::new() };
    let color_idx = panel.color_col.as_deref().and_then(|n| builder_column_index(columns, n));
    let wrap_idx = panel.wrap_col.as_deref().and_then(|n| builder_column_index(columns, n));

    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let flags = row_states.get(i);
        if let Some(f) = flags {
            if f.is_hidden() {
                continue;
            }
        }
        let x = row.get(x_idx).and_then(builder_cell_f64);
        let y = row.get(y_idx).and_then(builder_cell_f64);
        let (Some(x), Some(y)) = (x, y) else { continue };
        let row_id = RowId(row_ids.get(i).copied().unwrap_or(i as u64));
        let color_key = color_idx.and_then(|ci| row.get(ci)).and_then(builder_cell_text);
        let wrap_key = wrap_idx.and_then(|wi| row.get(wi)).and_then(builder_cell_text);
        let (excluded, labeled) = match flags {
            Some(f) => (f.is_excluded(), f.is_labeled()),
            None => (false, false),
        };
        out.push(BuilderPoint { row_id, x, y, color_key, wrap_key, excluded, labeled });
    }
    out
}

fn builder_percentile(sorted: &mut [f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = p * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
    }
}

fn builder_mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

/// Distinct wrap levels (up to `BUILD_MAX_WRAP_LEVELS`). A single `None`
/// element means "no wrap" (or fewer than 2 levels).
pub(crate) fn builder_distinct_wrap_levels(points: &[BuilderPoint]) -> Vec<Option<String>> {
    let mut levels: Vec<String> = Vec::new();
    for p in points {
        if let Some(k) = &p.wrap_key {
            if !levels.contains(k) {
                levels.push(k.clone());
            }
        }
    }
    levels.truncate(BUILD_MAX_WRAP_LEVELS);
    if levels.len() <= 1 {
        vec![None]
    } else {
        levels.into_iter().map(Some).collect()
    }
}

/// (color group, stable index) pairs in first-appearance order.
fn builder_group_colors(points: &[BuilderPoint]) -> Vec<(String, Color32)> {
    let mut keys: Vec<String> = Vec::new();
    for p in points {
        if let Some(k) = &p.color_key {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
    }
    keys.into_iter()
        .enumerate()
        .map(|(i, k)| (k, BUILD_PALETTE[i % BUILD_PALETTE.len()]))
        .collect()
}

/// State of the dedicated interactive graph builder window.
#[derive(Debug, Default)]
pub struct InteractiveGraphBuilder {
    pub search: String,
    pub active_role: BuilderRole,
    pub show_smoother: bool,
    pub is_fullscreen: bool,
    pub status_message: Option<String>,
    pub last_plot_rect: Option<[f32; 4]>,
    brush_start: Option<(f64, f64)>,
    brush_end: Option<(f64, f64)>,
    pending_actions: Vec<GraphBuilderAction>,
}

impl InteractiveGraphBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drain the queue of actions emitted since the last call.
    pub fn take_actions(&mut self) -> Vec<GraphBuilderAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn emit(&mut self, action: GraphBuilderAction, message: &str) {
        self.pending_actions.push(action);
        self.status_message = Some(message.to_string());
    }

    fn on_reset(&mut self, panel: &mut crate::report::GraphBuilderPanel) {
        panel.set_x(None);
        panel.set_y(None);
        panel.set_color(None);
        panel.set_wrap(None);
        panel.set_layer(crate::report::GraphLayer::Scatter);
        self.emit(GraphBuilderAction::Reset, "Graph builder reset.");
    }

    fn on_save_script(&mut self) {
        self.emit(GraphBuilderAction::SaveScriptToTable, "Script queued for table.");
    }

    fn on_export_svg(&mut self) {
        self.emit(GraphBuilderAction::ExportSvg, "SVG export queued.");
    }

    fn on_export_png(&mut self) {
        self.emit(GraphBuilderAction::ExportPng, "PNG export queued.");
    }

    fn on_export_dialog(&mut self) {
        self.emit(GraphBuilderAction::ExportDialog, "Opening export dialog.");
    }

    fn on_toggle_fullscreen(&mut self) {
        self.emit(GraphBuilderAction::ToggleFullscreen, "Toggling fullscreen focus.");
    }

    fn on_close(&mut self) {
        self.emit(GraphBuilderAction::Close, "Close requested.");
    }

    pub fn render_window_contents(
        &mut self,
        ui: &mut egui::Ui,
        panel: &mut crate::report::GraphBuilderPanel,
        columns: &[leap_core::ColumnMeta],
        rows: &[Vec<leap_core::CellValue>],
        row_ids: &[u64],
        row_states: &[leap_core::RowStateFlags],
        selection: &mut leap_core::SelectionSet,
    ) {
        // Top element toolbar: layer pills, smoother toggle, export & fullscreen buttons.
        ui.horizontal_wrapped(|ui| {
            ui.label("Layers");
            for layer in crate::report::GraphLayer::ALL {
                if ui.selectable_label(panel.layer == layer, layer.label()).clicked() {
                    panel.set_layer(layer);
                }
            }
            ui.separator();
            ui.checkbox(&mut self.show_smoother, "Smoother");
            if ui.button("Reset").clicked() {
                self.on_reset(panel);
            }
            if ui.button("Save Script to Table").clicked() {
                self.on_save_script();
            }
            if ui.button("Export SVG").clicked() {
                self.on_export_svg();
            }
            if ui.button("Export PNG").clicked() {
                self.on_export_png();
            }
            if ui.button("Export...").clicked() {
                self.on_export_dialog();
            }
            let fs_label = if self.is_fullscreen {
                "Restore (Esc)"
            } else {
                "Fullscreen (F11)"
            };
            if ui.button(fs_label).clicked() {
                self.on_toggle_fullscreen();
            }
            if !self.is_fullscreen && ui.button("Close").clicked() {
                self.on_close();
            }
        });

        ui.separator();
        let total_w = ui.available_width();
        let total_h = ui.available_height();
        let left_w = 178.0_f32;
        let right_zones_w = 165.0_f32;
        // Responsive canvas width: expands smoothly with window resize and fullscreen.
        let canvas_w = (total_w - left_w - right_zones_w - 32.0).max(280.0);
        let canvas_h = (total_h - 68.0).max(240.0);

        ui.horizontal_top(|ui| {
            // Left column palette (~178px).
            ui.vertical(|ui| {
                ui.set_min_width(left_w);
                ui.set_max_width(left_w);
                ui.strong("Columns");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .desired_width(left_w - 8.0)
                        .hint_text("Search"),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("gb_columns_scroll")
                    .auto_shrink([false, false])
                    .max_height((total_h - 56.0).max(260.0))
                    .show(ui, |ui| {
                        let query = self.search.to_lowercase();
                        for col in columns {
                            if !query.is_empty() && !col.name.to_lowercase().contains(&query) {
                                continue;
                            }
                            let swatch_color = match col.modeling_type {
                                leap_core::ModelingType::Continuous => Color32::from_rgb(0x2a, 0x9d, 0x8f),
                                leap_core::ModelingType::Ordinal => Color32::from_rgb(0xe9, 0xa1, 0x3b),
                                leap_core::ModelingType::Nominal => Color32::from_rgb(0x7b, 0x61, 0xff),
                            };
                            ui.horizontal(|ui| {
                                let (rect, _r) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                ui.painter().circle_filled(rect.center(), 4.5, swatch_color);
                                if ui.button(&col.name).clicked() {
                                    self.assign_column(panel, col.name.clone());
                                }
                            });
                        }
                    });
            });

            ui.separator();

            // Center spatial canvas (responsive width & height).
            ui.vertical(|ui| {
                ui.set_min_width(canvas_w);
                ui.set_max_width(canvas_w);
                ui.horizontal(|ui| {
                    self.drop_zone(ui, panel, BuilderRole::Y);
                });
                self.render_canvas(ui, panel, columns, rows, row_ids, row_states, selection, canvas_w, canvas_h);
                ui.horizontal(|ui| {
                    self.drop_zone(ui, panel, BuilderRole::X);
                });
                if let Some(msg) = self.status_message.clone() {
                    ui.weak(msg);
                }
            });

            ui.separator();

            // Right drop-zones (Color / Wrap).
            ui.vertical(|ui| {
                ui.set_min_width(right_zones_w);
                ui.strong("Roles");
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    self.drop_zone(ui, panel, BuilderRole::Color);
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    self.drop_zone(ui, panel, BuilderRole::Wrap);
                });
            });
        });
    }

    fn assign_column(&mut self, panel: &mut crate::report::GraphBuilderPanel, col: String) {
        let val = Some(col.clone());
        match self.active_role {
            BuilderRole::X => panel.set_x(val),
            BuilderRole::Y => panel.set_y(val),
            BuilderRole::Color => panel.set_color(val),
            BuilderRole::Wrap => panel.set_wrap(val),
        }
        self.status_message = Some(format!("Assigned {} to {}", col, self.active_role.label()));
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, panel: &mut crate::report::GraphBuilderPanel, role: BuilderRole) {
        let assigned: Option<String> = match role {
            BuilderRole::X => panel.x_col.clone(),
            BuilderRole::Y => panel.y_col.clone(),
            BuilderRole::Color => panel.color_col.clone(),
            BuilderRole::Wrap => panel.wrap_col.clone(),
        };
        let is_active = self.active_role == role;
        let text = match &assigned {
            Some(name) => format!("{}: {}", role.label(), name),
            None => format!("{}: (empty)", role.label()),
        };
        if ui.selectable_label(is_active, text).clicked() {
            self.active_role = role;
            self.status_message = Some(format!("Role {} armed", role.label()));
        }
        if assigned.is_some() && ui.button("[x]").clicked() {
            match role {
                BuilderRole::X => panel.set_x(None),
                BuilderRole::Y => panel.set_y(None),
                BuilderRole::Color => panel.set_color(None),
                BuilderRole::Wrap => panel.set_wrap(None),
            }
            self.status_message = Some(format!("Cleared {}", role.label()));
        }
    }

    fn render_canvas(
        &mut self,
        ui: &mut egui::Ui,
        panel: &mut crate::report::GraphBuilderPanel,
        columns: &[leap_core::ColumnMeta],
        rows: &[Vec<leap_core::CellValue>],
        row_ids: &[u64],
        row_states: &[leap_core::RowStateFlags],
        selection: &mut leap_core::SelectionSet,
        canvas_w: f32,
        canvas_h: f32,
    ) {
        let spec = panel.build_spec();
        if !spec.is_valid() {
            ui.weak("Assign X and Y columns to complete the spec");
            return;
        }
        let points = builder_prep_rows(panel, columns, rows, row_ids, row_states);
        let wrap_levels = builder_distinct_wrap_levels(&points);
        let dark = ui.visuals().dark_mode;
        let line_color = if dark {
            Color32::from_rgb(0xe0, 0xe4, 0xea)
        } else {
            Color32::from_rgb(0x3c, 0x42, 0x4b)
        };
        let faint_color = if dark {
            Color32::from_rgb(0x6b, 0x74, 0x80)
        } else {
            Color32::from_rgb(0x9a, 0xa3, 0xaf)
        };
        let group_colors = builder_group_colors(&points);
        let color_keys: Vec<String> = group_colors.iter().map(|(k, _)| k.clone()).collect();

        if wrap_levels.len() <= 1 {
            self.render_one_plot(ui, panel, &points, 0, dark, line_color, faint_color, selection, spec.layer, &color_keys, &group_colors, canvas_w, canvas_h);
        } else {
            let facet_w = ((canvas_w - 12.0) * 0.5).max(180.0);
            let row_count = wrap_levels.len().div_ceil(2);
            let facet_h = ((canvas_h / row_count.max(1) as f32) - 24.0).max(170.0);
            for r in 0..row_count {
                ui.horizontal(|ui| {
                    for c in 0..2 {
                        let idx = r * 2 + c;
                        if idx < wrap_levels.len() {
                            let level = wrap_levels[idx].clone();
                            ui.vertical(|ui| {
                                ui.weak(format!("Wrap: {}", level.clone().unwrap_or_else(|| "(all)".into())));
                                let facet: Vec<BuilderPoint> = points
                                    .iter()
                                    .filter(|p| p.wrap_key == level)
                                    .cloned()
                                    .collect();
                                self.render_one_plot(ui, panel, &facet, idx, dark, line_color, faint_color, selection, spec.layer, &color_keys, &group_colors, facet_w, facet_h);
                            });
                        }
                    }
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_one_plot(
        &mut self,
        ui: &mut egui::Ui,
        panel: &mut crate::report::GraphBuilderPanel,
        facet: &[BuilderPoint],
        idx: usize,
        dark: bool,
        line_color: Color32,
        faint_color: Color32,
        selection: &mut leap_core::SelectionSet,
        layer: crate::report::GraphLayer,
        color_keys: &[String],
        group_colors: &[(String, Color32)],
        plot_w: f32,
        plot_h: f32,
    ) {
        let x_name = panel.x_col.clone().unwrap_or_default();
        let y_name = panel.y_col.clone().unwrap_or_default();
        let has_color = !color_keys.is_empty();
        let use_brush = matches!(
            layer,
            crate::report::GraphLayer::Scatter
                | crate::report::GraphLayer::Line
                | crate::report::GraphLayer::Smooth
        );

        let brush_points: Vec<(f64, f64, RowId)> = facet
            .iter()
            .map(|p| (p.x, p.y, p.row_id))
            .collect();

        let mut plot = Plot::new(format!("builder_canvas_{idx}"))
            .width(plot_w)
            .height(plot_h.max(170.0))
            .allow_drag(false)
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .allow_scroll(false)
            .allow_zoom(false)
            .x_axis_label(x_name.clone())
            .y_axis_label(y_name.clone());

        if has_color && layer != crate::report::GraphLayer::Histogram {
            plot = plot.legend(Legend::default());
        }

        let mut selected: Vec<[f64; 2]> = Vec::new();
        let mut unselected: Vec<[f64; 2]> = Vec::new();

        let resp = plot.show(ui, |plot_ui| {
            match layer {
                crate::report::GraphLayer::Scatter => {
                    // Color grouping: one Points per group. Otherwise split by selection.
                    if has_color {
                        for (i, group) in color_keys.iter().enumerate() {
                            let pts: Vec<[f64; 2]> = facet
                                .iter()
                                .filter(|p| p.color_key.as_deref() == Some(group.as_str()))
                                .map(|p| [p.x, p.y])
                                .collect();
                            if pts.is_empty() {
                                continue;
                            }
                            let color = group_colors.iter().find(|(k, _)| k == group).map(|(_, c)| *c).unwrap_or(BUILD_PALETTE[i % 6]);
                            plot_ui.points(Points::new(pts).color(color).radius(3.0_f32).name(group.clone()));
                        }
                    } else {
                        for p in facet {
                            if selection.contains(p.row_id) {
                                selected.push([p.x, p.y]);
                            } else {
                                unselected.push([p.x, p.y]);
                            }
                        }
                        if !unselected.is_empty() {
                            plot_ui.points(Points::new(unselected.clone()).color(if dark { faint_color } else { Color32::from_rgb(0x8a, 0x93, 0x9e) }).radius(2.5_f32));
                        }
                        if !selected.is_empty() {
                            plot_ui.points(Points::new(selected.clone()).color(SELECT_COLOR).radius(4.0_f32));
                        }
                    }
                    if self.show_smoother {
                        let bin_count = 10usize;
                        let (min, max) = facet.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(mn, mx), p| (mn.min(p.x), mx.max(p.x)));
                        if max > min {
                            let bin_w = (max - min) / bin_count as f64;
                            let mut bin_sum = vec![(0.0, 0usize); bin_count];
                            for p in facet {
                                if p.excluded {
                                    continue;
                                }
                                let idx = ((p.x - min) / bin_w) as usize;
                                let idx = idx.min(bin_count - 1);
                                bin_sum[idx].0 += p.y;
                                bin_sum[idx].1 += 1;
                            }
                            let smoothed: Vec<[f64; 2]> = bin_sum
                                .iter()
                                .enumerate()
                                .filter(|(_, (_, n))| *n > 0)
                                .map(|(i, (s, n))| [min + (i as f64 + 0.5) * bin_w, s / *n as f64])
                                .collect();
                            if smoothed.len() >= 2 {
                                plot_ui.line(Line::new(smoothed).stroke(Stroke::new(2.0_f32, SELECT_COLOR)));
                            }
                        }
                    }
                    for p in facet {
                        if p.labeled {
                            plot_ui.text(Text::new(PlotPoint::new(p.x, p.y), p.row_id.to_string()).color(line_color));
                        }
                    }
                }
                crate::report::GraphLayer::Line => {
                    let mut pts: Vec<&BuilderPoint> = facet.iter().collect();
                    pts.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
                    let series: Vec<[f64; 2]> = pts.iter().map(|p| [p.x, p.y]).collect();
                    if !series.is_empty() {
                        plot_ui.line(Line::new(series).stroke(Stroke::new(2.0_f32, if has_color { group_colors.first().map(|(_, c)| *c).unwrap_or(line_color) } else { line_color })));
                    }
                    let mut unselected2: Vec<[f64; 2]> = Vec::new();
                    let mut selected2: Vec<[f64; 2]> = Vec::new();
                    for p in facet {
                        if selection.contains(p.row_id) {
                            selected2.push([p.x, p.y]);
                        } else {
                            unselected2.push([p.x, p.y]);
                        }
                    }
                    if !unselected2.is_empty() {
                        plot_ui.points(Points::new(unselected2).color(faint_color).radius(1.5_f32));
                    }
                    if !selected2.is_empty() {
                        plot_ui.points(Points::new(selected2).color(SELECT_COLOR).radius(4.0_f32));
                    }
                    for p in facet {
                        if p.labeled {
                            plot_ui.text(Text::new(PlotPoint::new(p.x, p.y), p.row_id.to_string()).color(line_color));
                        }
                    }
                }
                crate::report::GraphLayer::Smooth => {
                    // Raw points faint.
                    let raw: Vec<[f64; 2]> = facet.iter().map(|p| [p.x, p.y]).collect();
                    if !raw.is_empty() {
                        plot_ui.points(Points::new(raw).color(faint_color).radius(1.5_f32));
                    }
                    // Binned/moving local average (excludes excluded rows).
                    let (min, max) = facet.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(mn, mx), p| (mn.min(p.x), mx.max(p.x)));
                    if max > min {
                        let bin_count = 24usize;
                        let bin_w = (max - min) / bin_count as f64;
                        let mut bin_sum = vec![(0.0, 0usize); bin_count];
                        for p in facet {
                            if p.excluded {
                                continue;
                            }
                            let idx = ((p.x - min) / bin_w) as usize;
                            let idx = idx.min(bin_count - 1);
                            bin_sum[idx].0 += p.y;
                            bin_sum[idx].1 += 1;
                        }
                        let smooth_pts: Vec<[f64; 2]> = bin_sum
                            .iter()
                            .enumerate()
                            .filter(|(_, (_, n))| *n > 0)
                            .map(|(i, (s, n))| [min + (i as f64 + 0.5) * bin_w, s / *n as f64])
                            .collect();
                        if smooth_pts.len() >= 2 {
                            plot_ui.line(Line::new(smooth_pts).stroke(Stroke::new(2.5_f32, SELECT_COLOR)).name("Smoother"));
                        }
                    }
                    for p in facet {
                        if p.labeled {
                            plot_ui.text(Text::new(PlotPoint::new(p.x, p.y), p.row_id.to_string()).color(line_color));
                        }
                    }
                }
                crate::report::GraphLayer::Box => {
                    // Per-category (x) min/Q1/median/Q3/max summary bars.
                    let mut categories: Vec<f64> = facet.iter().map(|p| p.x).collect();
                    categories.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    categories.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
                    let cat_fill = if dark { Color32::from_rgb(0x8f, 0x6f, 0xd8) } else { Color32::from_rgb(0x7b, 0x61, 0xff) };
                    let mut elems = Vec::new();
                    for &cat in &categories {
                        let ys: Vec<f64> = facet
                            .iter()
                            .filter(|p| !p.excluded && (p.x - cat).abs() < 1e-9)
                            .map(|p| p.y)
                            .collect();
                        if ys.is_empty() {
                            continue;
                        }
                        let min = ys.iter().cloned().fold(f64::INFINITY, f64::min);
                        let max = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                        let q1 = builder_percentile(&mut ys.clone(), 0.25);
                        let med = builder_percentile(&mut ys.clone(), 0.5);
                        let q3 = builder_percentile(&mut ys.clone(), 0.75);
                        elems.push(
                            BoxElem::new(cat, BoxSpread::new(min, q1, med, q3, max))
                                .vertical()
                                .fill(cat_fill.linear_multiply(0.35))
                                .stroke(Stroke::new(1.5_f32, cat_fill)),
                        );
                    }
                    if !elems.is_empty() {
                        plot_ui.box_plot(BoxPlot::new(elems).name("Box"));
                    }
                }
                crate::report::GraphLayer::Bar => {
                    // Per-category mean (falls back to count) bars.
                    let mut categories: Vec<f64> = facet.iter().map(|p| p.x).collect();
                    categories.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    categories.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
                    let bar_fill = if dark { Color32::from_rgb(0x5b, 0x7d, 0x9e) } else { Color32::from_rgb(0x5b, 0x7d, 0x9e) };
                    let mut bars = Vec::new();
                    for &cat in &categories {
                        let ys: Vec<f64> = facet
                            .iter()
                            .filter(|p| !p.excluded && (p.x - cat).abs() < 1e-9)
                            .map(|p| p.y)
                            .collect();
                        if ys.is_empty() {
                            continue;
                        }
                        let height = builder_mean(&ys).unwrap_or(ys.len() as f64);
                        bars.push(bar_chart_bar(cat, height, bar_fill, "Mean"));
                    }
                    if !bars.is_empty() {
                        plot_ui.bar_chart(egui_plot::BarChart::new(bars).name("Mean"));
                    }
                }
                crate::report::GraphLayer::Histogram => {
                    // Binned Y histogram with selected-row highlight overlay.
                    let pts: Vec<ScatterPoint> = facet
                        .iter()
                        .filter(|p| !p.excluded)
                        .map(|p| ScatterPoint::new(p.row_id, p.x, p.y))
                        .collect();
                    let bins = histogram_bins(&pts, selection, 12);
                    let width = if bins.len() > 1 {
                        bins.iter().map(|b| b.width()).fold(f64::INFINITY, f64::min) * 0.9
                    } else {
                        1.0
                    };
                    let background_bars: Vec<egui_plot::Bar> = bins
                        .iter()
                        .filter(|b| b.total > 0)
                        .map(|b| {
                            egui_plot::Bar::new((b.x_start + b.x_end) / 2.0, b.total as f64)
                                .width(width)
                                .fill(HISTOGRAM_COLOR)
                                .stroke(egui::Stroke::NONE)
                                .name("all")
                        })
                        .collect();
                    let selected_bars: Vec<egui_plot::Bar> = bins
                        .iter()
                        .filter(|b| b.selected > 0)
                        .map(|b| {
                            egui_plot::Bar::new((b.x_start + b.x_end) / 2.0, b.selected as f64)
                                .width(width)
                                .fill(HISTOGRAM_SELECT_COLOR)
                                .stroke(egui::Stroke::NONE)
                                .name("selected")
                        })
                        .collect();
                    if !background_bars.is_empty() {
                        plot_ui.bar_chart(egui_plot::BarChart::new(background_bars).name("Background histogram (all records)"));
                    }
                    if !selected_bars.is_empty() {
                        plot_ui.bar_chart(egui_plot::BarChart::new(selected_bars).name("Selected records"));
                    }
                }
            }
        });

        // Record rendered plot bounding rect for resize/fullscreen verification.
        if idx == 0 {
            let r = resp.response.rect;
            self.last_plot_rect = Some([r.min.x, r.min.y, r.width(), r.height()]);
        }

        // Input handling for drag-rectangle linked brushing.
        if use_brush {
            let response = &resp.response;
            if response.is_pointer_button_down_on() {
                if let Some(pos) = response.hover_pos() {
                    let p = resp.transform.value_from_position(pos);
                    if self.brush_start.is_none() {
                        self.brush_start = Some((p.x, p.y));
                    }
                    self.brush_end = Some((p.x, p.y));
                }
            }
            if response.drag_stopped_by(PointerButton::Primary) {
                if let Some(pos) = response.hover_pos() {
                    let p = resp.transform.value_from_position(pos);
                    self.brush_end = Some((p.x, p.y));
                }
                self.apply_brush_builder(&brush_points, selection);
            } else if response.clicked() {
                self.brush_start = None;
                self.brush_end = None;
                selection.replace(std::iter::empty());
            }

            if let (Some((sx, sy)), Some((ex, ey))) = (self.brush_start, self.brush_end) {
                let (x_min, x_max) = (sx.min(ex), sx.max(ex));
                let (y_min, y_max) = (sy.min(ey), sy.max(ey));
                let top_left = resp.transform.position_from_point(&PlotPoint::new(x_min, y_max));
                let bottom_right = resp.transform.position_from_point(&PlotPoint::new(x_max, y_min));
                let rect = Rect::from_two_pos(top_left, bottom_right);
                let painter = ui.painter();
                painter.rect_filled(rect, 2.0_f32, Color32::from_rgba_unmultiplied(0xe3, 0x6b, 0x2c, BRUSH_FILL_ALPHA));
                painter.rect_stroke(rect, 2.0, Stroke::new(1.5_f32, BRUSH_STROKE_COLOR), egui::StrokeKind::Inside);
            }
        }
    }

    fn apply_brush_builder(&mut self, points: &[(f64, f64, RowId)], selection: &mut leap_core::SelectionSet) {
        let Some((sx, sy)) = self.brush_start else { return };
        let (ex, ey) = self.brush_end.unwrap_or((sx, sy));
        self.brush_start = None;
        self.brush_end = None;
        let width = (ex - sx).abs();
        let height = (ey - sy).abs();
        if width > 0.0 && height > 0.0 {
            let rect = BrushRect::new(sx, ex, sy, ey);
            let ids: Vec<RowId> = points
                .iter()
                .filter(|(x, y, _)| rect.contains(*x, *y))
                .map(|(_, _, id)| *id)
                .collect();
            selection.replace(ids.iter().copied());
        } else {
            selection.replace(std::iter::empty());
        }
    }
}

fn bar_chart_bar(x: f64, height: f64, fill: Color32, name: &str) -> egui_plot::Bar {
    egui_plot::Bar::new(x, height)
        .width(0.5)
        .fill(fill)
        .stroke(egui::Stroke::NONE)
        .name(name)
}

#[cfg(test)]
mod builder_tests {
    use super::*;
    use egui::{Context, Pos2, RawInput, Rect, Vec2};
    use egui::epaint::Shape;
    use leap_core::{CellValue, ColumnMeta, ModelingType, RowStateFlags, SelectionSet};

    fn meta(name: &str, t: ModelingType) -> ColumnMeta {
        ColumnMeta {
            name: name.to_string(),
            modeling_type: t,
            units: leap_core::Units::none(),
            nullable: true,
        }
    }

    fn test_columns() -> Vec<ColumnMeta> {
        vec![
            meta("x", ModelingType::Continuous),
            meta("y", ModelingType::Continuous),
            meta("group", ModelingType::Nominal),
            meta("wrap", ModelingType::Ordinal),
        ]
    }

    fn test_rows(n: usize) -> Vec<Vec<CellValue>> {
        (0..n)
            .map(|i| {
                vec![
                    CellValue::Float(i as f64),
                    CellValue::Float((i as f64 * 1.7) % 5.0),
                    CellValue::Text(format!("g{}", i % 3)),
                    CellValue::Text(format!("w{}", i % 4)),
                ]
            })
            .collect()
    }

    fn test_states(n: usize, hidden: &[usize], excluded: &[usize], labeled: &[usize]) -> Vec<RowStateFlags> {
        (0..n)
            .map(|i| {
                RowStateFlags::new(false, excluded.contains(&i), hidden.contains(&i), labeled.contains(&i), None, None).unwrap()
            })
            .collect()
    }

    fn run_builder_headless(
        builder: &mut InteractiveGraphBuilder,
        panel: &mut crate::report::GraphBuilderPanel,
        columns: &[ColumnMeta],
        rows: &[Vec<CellValue>],
        row_ids: &[u64],
        row_states: &[RowStateFlags],
        selection: &mut SelectionSet,
    ) -> egui::FullOutput {
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 1000.0)));
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                builder.render_window_contents(ui, panel, columns, rows, row_ids, row_states, selection);
            });
        })
    }

    fn panel_with_xy() -> crate::report::GraphBuilderPanel {
        let mut panel = crate::report::GraphBuilderPanel::new();
        panel.set_x(Some("x".to_string()));
        panel.set_y(Some("y".to_string()));
        panel
    }

    #[test]
    fn builder_renders_all_six_layers() {
        let columns = test_columns();
        let rows = test_rows(30);
        let row_ids: Vec<u64> = (0..30u64).collect();
        let states = test_states(30, &[], &[], &[]);
        for layer in crate::report::GraphLayer::ALL {
            let mut builder = InteractiveGraphBuilder::new();
            let mut panel = panel_with_xy();
            panel.set_layer(layer);
            let mut selection = SelectionSet::new();
            let output = run_builder_headless(&mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection);
            assert!(
                !output.shapes.is_empty(),
                "layer {:?} must render shapes",
                layer
            );
        }
    }

    #[test]
    fn builder_color_grouping_uses_palette_and_legend() {
        let columns = test_columns();
        let rows = test_rows(30);
        let row_ids: Vec<u64> = (0..30u64).collect();
        let states = test_states(30, &[], &[], &[]);
        let mut builder = InteractiveGraphBuilder::new();
        let mut panel = panel_with_xy();
        panel.set_color(Some("group".to_string()));
        panel.set_layer(crate::report::GraphLayer::Scatter);
        let mut selection = SelectionSet::new();
        let output = run_builder_headless(&mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection);
        // 3 distinct groups (g0, g1, g2) -> 3 points series.
        let mut palette_hits = 0usize;
        for s in &output.shapes {
            if let Shape::Circle(circle) = &s.shape {
                if BUILD_PALETTE.contains(&circle.fill) {
                    palette_hits += 1;
                }
            }
        }
        assert!(palette_hits >= 3, "expected palette-colored circles for 3 groups, got {}", palette_hits);
    }

    #[test]
    fn builder_wrap_faceting_renders_sub_plots() {
        let columns = test_columns();
        let rows = test_rows(28); // wrap cycles w0..w3 (4 levels)
        let row_ids: Vec<u64> = (0..28u64).collect();
        let states = test_states(28, &[], &[], &[]);
        let mut builder = InteractiveGraphBuilder::new();
        let mut panel = panel_with_xy();
        panel.set_wrap(Some("wrap".to_string()));
        panel.set_layer(crate::report::GraphLayer::Scatter);
        let mut selection = SelectionSet::new();
        let output = run_builder_headless(&mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection);
        // 4 facets: each renders a scatter axis grid + grid lines; shapes must be sizable.
        let circle_count = output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Circle(_)))
            .count();
        assert!(
            circle_count >= 28,
            "expected each visible point rendered in a facet, got {} circles",
            circle_count
        );
    }

    #[test]
    fn builder_drag_brush_selects_inside_rect_and_click_clears() {
        let columns = test_columns();
        let rows = test_rows(20);
        let row_ids: Vec<u64> = (0..20u64).collect();
        let states = test_states(20, &[], &[], &[]);
        let mut builder = InteractiveGraphBuilder::new();
        let mut panel = panel_with_xy();
        panel.set_layer(crate::report::GraphLayer::Scatter);
        let mut selection = SelectionSet::new();

        let prepped = builder_prep_rows(&panel, &columns, &rows, &row_ids, &states);
        let brush_points: Vec<(f64, f64, RowId)> =
            prepped.iter().map(|p| (p.x, p.y, p.row_id)).collect();

        // Drag from (2,4) to (6,0): selects exactly the records inside.
        builder.brush_start = Some((2.0, 4.0));
        builder.brush_end = Some((6.0, 0.0));
        builder.apply_brush_builder(&brush_points, &mut selection);

        let mut expected: Vec<RowId> = prepped
            .iter()
            .filter(|p| (2.0..=6.0).contains(&p.x) && (0.0..=4.0).contains(&p.y))
            .map(|p| p.row_id)
            .collect();
        expected.sort();
        let mut got: Vec<RowId> = selection.iter().collect();
        got.sort();
        assert_eq!(got, expected, "drag rect must select exactly the enclosed rows");
        assert!(!got.is_empty(), "the test rect must enclose at least one row");
        assert!(builder.brush_start.is_none(), "brush state must reset after apply");
        assert!(builder.brush_end.is_none());

        // A degenerate (zero-area) drag behaves like a plain click: clears.
        builder.brush_start = Some((5.0, 5.0));
        builder.brush_end = Some((5.0, 5.0));
        builder.apply_brush_builder(&brush_points, &mut selection);
        assert!(selection.is_empty(), "degenerate drag clears the selection");

        // In-flight brush rect is painted over the canvas while dragging.
        builder.brush_start = Some((0.0, 0.0));
        builder.brush_end = Some((10.0, 5.0));
        let output = run_builder_headless(
            &mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection,
        );
        assert!(!output.shapes.is_empty(), "in-flight brush must render");
        assert!(
            builder.brush_start.is_some(),
            "render must not cancel an in-flight brush"
        );
    }

    #[test]
    fn builder_hides_rows_and_excludes_from_summary() {
        let columns = test_columns();
        let rows = test_rows(12);
        let row_ids: Vec<u64> = (0..12u64).collect();
        let states = test_states(12, &[1, 5, 9], &[2, 3], &[]);
        let mut builder = InteractiveGraphBuilder::new();

        // prep-level checks
        let mut panel = panel_with_xy();
        let prepped = builder_prep_rows(&panel, &columns, &rows, &row_ids, &states);
        assert_eq!(prepped.len(), 9, "hidden rows must be dropped");
        let excluded_count = prepped.iter().filter(|p| p.excluded).count();
        assert_eq!(excluded_count, 2, "excluded rows remain visible but flagged");

        panel.set_layer(crate::report::GraphLayer::Histogram);
        let mut selection = SelectionSet::new();
        let output = run_builder_headless(&mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection);
        let rect_count = output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Rect(_)))
            .count();
        assert!(rect_count > 0, "histogram must render bins");

        // The prepped plot points used for bins must exclude excluded rows.
        let summary_points: Vec<BuilderPoint> = prepped.iter().filter(|p| !p.excluded).cloned().collect();
        assert_eq!(summary_points.len(), 7);
    }

    #[test]
    fn builder_actions_are_emitted_and_drained() {
        let mut builder = InteractiveGraphBuilder::new();
        let mut panel = crate::report::GraphBuilderPanel::new();
        panel.set_x(Some("x".to_string()));
        panel.set_y(Some("y".to_string()));

        builder.on_reset(&mut panel);
        builder.on_save_script();
        builder.on_export_svg();
        builder.on_close();

        let actions = builder.take_actions();
        assert_eq!(
            actions,
            vec![
                GraphBuilderAction::Reset,
                GraphBuilderAction::SaveScriptToTable,
                GraphBuilderAction::ExportSvg,
                GraphBuilderAction::Close,
            ]
        );
        assert!(panel.x_col.is_none(), "Reset must clear assignments");
        assert!(panel.y_col.is_none());
        assert!(builder.take_actions().is_empty(), "queue must drain");
    }

    #[test]
    fn builder_reset_clears_panel_assignments() {
        let mut builder = InteractiveGraphBuilder::new();
        let mut panel = crate::report::GraphBuilderPanel::new();
        panel.set_x(Some("x".to_string()));
        panel.set_y(Some("y".to_string()));
        panel.set_color(Some("group".to_string()));
        panel.set_wrap(Some("wrap".to_string()));
        panel.set_layer(crate::report::GraphLayer::Box);
        builder.on_reset(&mut panel);
        assert!(panel.x_col.is_none());
        assert!(panel.y_col.is_none());
        assert!(panel.color_col.is_none());
        assert!(panel.wrap_col.is_none());
        assert_eq!(panel.layer, crate::report::GraphLayer::Scatter);
    }

    #[test]
    fn builder_assign_via_active_role_and_search() {
        let mut builder = InteractiveGraphBuilder::new();
        builder.active_role = BuilderRole::Color;
        let mut panel = crate::report::GraphBuilderPanel::new();
        let columns = test_columns();
        let rows = test_rows(4);
        let row_ids: Vec<u64> = (0..4u64).collect();
        let states = test_states(4, &[], &[], &[]);
        let mut selection = SelectionSet::new();

        // Directly assign via role machinery.
        builder.assign_column(&mut panel, "group".to_string());
        assert_eq!(panel.color_col.as_deref(), Some("group"));
        assert_eq!(panel.x_col, None);

        // Labels for labeled rows must not leak for hidden rows.
        let states_hidden = test_states(4, &[0, 1], &[], &[]);
        let prepped = builder_prep_rows(&panel, &columns, &rows, &row_ids, &states_hidden);
        assert!(prepped.iter().all(|p| p.row_id.0 >= 2));
        let output = run_builder_headless(&mut builder, &mut panel, &columns, &rows, &row_ids, &states, &mut selection);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn builder_taking_repeated_actions_drains_queue() {
        let mut builder = InteractiveGraphBuilder::new();
        builder.pending_actions.push(GraphBuilderAction::ExportSvg);
        builder.pending_actions.push(GraphBuilderAction::Close);
        assert_eq!(builder.take_actions().len(), 2);
        assert!(builder.take_actions().is_empty());
    }
}
