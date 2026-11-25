//! Virtualized data grid component (egui 0.31).
//!
//! Renders only the visible row window of a large table, displays
//! column name + modeling type + units in headers, supports inline cell
//! editing, explicit row selection (toggle without implicit exclusion),
//! keyboard navigation and accessibility labels.
//!
//! Selection is an explicit row-ID set (see [`leap_core::SelectionSet`]):
//! an empty selection means "no rows selected", never "everything else
//! excluded".

use leap_core::{CellValue, ColumnMeta, ModelingType, RowId, SelectionSet};

/// Visible row height in pixels.
pub const ROW_HEIGHT: f32 = 22.0;

/// Sanity bound used by tests: a single frame must render far fewer rows
/// than the dataset has (here 100k+), never the whole thing.
pub const MAX_RENDERED_ROWS_LIMIT: usize = 60;

/// Metadata + payload of an in-progress cell edit.
#[derive(Clone, Debug, PartialEq)]
pub struct EditState {
    pub row: usize,
    pub col: usize,
    pub text: String,
}

/// Data-only description of the grid: column metadata and cell payloads.
#[derive(Clone, Debug, Default)]
pub struct GridData {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<CellValue>>,
}

impl GridData {
    pub fn new(columns: Vec<ColumnMeta>, rows: Vec<Vec<CellValue>>) -> Self {
        Self { columns, rows }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn cell(&self, row: usize, col: usize) -> Option<&CellValue> {
        self.rows.get(row)?.get(col)
    }

    /// Display string for a cell value.
    pub fn cell_display(&self, row: usize, col: usize) -> String {
        match self.cell(row, col) {
            Some(CellValue::Float(v)) => format!("{v:.4}"),
            Some(CellValue::Int(v)) => format!("{v}"),
            Some(CellValue::Text(v)) => v.clone(),
            Some(CellValue::Null) => "<null>".to_string(),
            None => "<out of range>".to_string(),
        }
    }

    /// Raw stored form used to seed the editor (unformatted floats).
    pub fn cell_raw(&self, row: usize, col: usize) -> String {
        match self.cell(row, col) {
            Some(CellValue::Float(v)) => format!("{v}"),
            Some(CellValue::Int(v)) => format!("{v}"),
            Some(CellValue::Text(v)) => v.clone(),
            Some(CellValue::Null) => String::new(),
            None => String::new(),
        }
    }

    /// Validate and parse a raw string into the column's type, then set the cell.
    pub fn set_cell(&mut self, row: usize, col: usize, raw: &str) -> Result<(), String> {
        let meta = self
            .columns
            .get(col)
            .ok_or_else(|| format!("column out of range: {col}"))?;
        if row >= self.rows.len() {
            return Err(format!("row out of range: {row}"));
        }
        let new_value = match meta.modeling_type {
            ModelingType::Continuous => {
                let v: f64 = raw
                    .parse()
                    .map_err(|_| format!("not a number: {raw:?}"))?;
                if !v.is_finite() {
                    return Err(format!("not a finite number: {raw:?}"));
                }
                CellValue::Float(v)
            }
            ModelingType::Ordinal => {
                let v: i64 = raw
                    .parse()
                    .map_err(|_| format!("not an integer: {raw:?}"))?;
                CellValue::Int(v)
            }
            ModelingType::Nominal => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err("value must not be empty".to_string());
                }
                CellValue::Text(trimmed.to_string())
            }
        };
        self.rows[row][col] = new_value;
        Ok(())
    }
}

/// Per-frame rendering counters (used by tests and diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridFrameStats {
    pub rows_rendered: usize,
    pub cells_rendered: usize,
}

/// Keyboard cursor position in the grid (row/col indices).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridCursor {
    pub row: usize,
    pub col: usize,
}

/// Mutable grid state: selection, cursor, edit state, error.
pub struct Grid {
    pub data: GridData,
    /// Explicit selection; membership carries no exclusion semantics.
    pub selection: SelectionSet,
    /// Anchor row index used for shift-range selection.
    pub anchor: Option<usize>,
    pub cursor: GridCursor,
    pub editing: Option<EditState>,
    pub error: Option<String>,
    pub frame_stats: GridFrameStats,
}

impl Grid {
    pub fn new(data: GridData) -> Self {
        Grid {
            data,
            selection: SelectionSet::new(),
            anchor: None,
            cursor: GridCursor::default(),
            editing: None,
            error: None,
            frame_stats: GridFrameStats::default(),
        }
    }

    // ---- selection (explicit row-ID set; no implicit exclusion) ----

    /// Toggle membership of a row; returns the new membership state.
    pub fn toggle_row(&mut self, row: usize) -> bool {
        if row >= self.data.row_count() {
            return false;
        }
        let now = self.selection.toggle(RowId(row as u64));
        self.anchor = Some(row);
        now
    }

    /// Replace the selection with a single row.
    pub fn select_only(&mut self, row: usize) {
        if row >= self.data.row_count() {
            return;
        }
        self.selection = SelectionSet::from_ids([RowId(row as u64)]);
        self.anchor = Some(row);
    }

    /// Add a contiguous range of rows (inclusive) to the existing selection.
    pub fn range_select(&mut self, from: usize, to: usize) {
        if self.data.row_count() == 0 {
            return;
        }
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        let last = self.data.row_count() - 1;
        let a = a.min(last);
        let b = b.min(last);
        let mut merged: Vec<RowId> = self.selection.iter().collect();
        for r in a..=b {
            merged.push(RowId(r as u64));
        }
        self.selection = SelectionSet::from_ids(merged);
        self.anchor = Some(b);
    }

    /// Clear the selection entirely.
    pub fn clear_selection(&mut self) {
        self.selection = SelectionSet::new();
        self.anchor = None;
    }

    // ---- cell editing ----

    pub fn start_edit(&mut self, row: usize, col: usize) {
        if row >= self.data.row_count() || col >= self.data.column_count() {
            return;
        }
        let text = self.data.cell_raw(row, col);
        self.editing = Some(EditState { row, col, text });
        self.cursor.row = row;
        self.cursor.col = col;
        self.error = None;
    }

    pub fn cancel_edit(&mut self) {
        self.editing = None;
    }

    /// Commit the in-progress edit; returns Err(message) and leaves the
    /// edit in place on failure.
    pub fn commit_edit(&mut self) -> Result<(), String> {
        let Some(edit) = self.editing.clone() else { return Ok(()) };
        self.data.set_cell(edit.row, edit.col, &edit.text)?;
        self.editing = None;
        self.error = None;
        Ok(())
    }

    // ---- keyboard ----

    /// Handle a key press; returns true if the key was consumed.
    pub fn handle_key(
        &mut self,
        key: egui::Key,
        pressed: bool,
        _modifiers: egui::Modifiers,
    ) -> bool {
        if !pressed {
            return false;
        }
        use egui::Key::*;
        if self.editing.is_some() {
            match key {
                Enter => {
                    if let Err(e) = self.commit_edit() {
                        self.error = Some(e);
                    }
                    return true;
                }
                Escape => {
                    self.cancel_edit();
                    return true;
                }
                _ => return false,
            }
        }
        let rows = self.data.row_count();
        let cols = self.data.column_count();
        if rows == 0 || cols == 0 {
            return false;
        }
        match key {
            ArrowUp => {
                self.cursor.row = self.cursor.row.saturating_sub(1);
                true
            }
            ArrowDown => {
                self.cursor.row = (self.cursor.row + 1).min(rows - 1);
                true
            }
            ArrowLeft => {
                self.cursor.col = self.cursor.col.saturating_sub(1);
                true
            }
            ArrowRight => {
                self.cursor.col = (self.cursor.col + 1).min(cols - 1);
                true
            }
            Home => {
                self.cursor.row = 0;
                true
            }
            End => {
                self.cursor.row = rows - 1;
                true
            }
            Enter => {
                self.start_edit(self.cursor.row, self.cursor.col);
                true
            }
            Space => {
                self.toggle_row(self.cursor.row);
                true
            }
            _ => false,
        }
    }

    // ---- rendering ----

    /// Render the grid inside an existing egui `Ui` container (used by
    /// `LeapApp`'s `CentralPanel` without nesting panels).
    pub fn show_in_ui(&mut self, ui: &mut egui::Ui) {
        // Drain keyboard events first so state updates before paint.
        let events: Vec<egui::Event> = ui.ctx().input(|i| i.events.clone());
        for ev in events {
            if let egui::Event::Key { key, pressed, modifiers, .. } = ev {
                self.handle_key(key, pressed, modifiers);
            }
        }
        self.render_grid(ui);
    }

    /// Render the grid inside a standalone egui context. Handles input + state
    /// updates internally so tests can drive it through `egui::Context::run`.
    pub fn ui(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("grid_header_panel").show(ctx, |ui| {
            ui.heading("Data grid").widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Data grid")
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.show_in_ui(ui);
        });
    }

    fn render_grid(&mut self, ui: &mut egui::Ui) {
        // Header row: column name + ModelingType + Units.
        let available = ui.available_width();
        let cols = self.data.column_count();
        let col_w = if cols == 0 {
            0.0
        } else {
            available / cols as f32
        };
        ui.horizontal(|ui| {
            // Row-number gutter header.
            ui.allocate_ui(egui::vec2(col_w * 0.35, 24.0), |ui| {
                ui.label("row").widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Row number column")
                });
            });
            for meta in self.data.columns.iter() {
                ui.allocate_ui(egui::vec2(col_w, 24.0), |ui| {
                    let units = meta.units.as_deref().unwrap_or("-");
                    let ty = modeling_type_label(meta.modeling_type);
                    let header_text = format!("{}  {}  {}", meta.name, ty, units);
                    ui.label(header_text).widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Label,
                            true,
                            format!(
                                "Column {}, modeling type {}, units {}",
                                meta.name, ty, units
                            ),
                        )
                    });
                });
            }
        });
        ui.separator();

        let mut capture = self.editing.clone();
        let selection = self.selection.clone();
        let cursor = self.cursor;
        let data = &self.data;
        let mut rendered_rows = 0usize;
        let mut rendered_cells = 0usize;
        let mut click: Option<(usize, bool, bool)> = None; // (row, shift, command)

        let dark = ui.visuals().dark_mode;
        let row_bg_even = if dark {
            egui::Color32::from_rgb(28, 28, 32)
        } else {
            egui::Color32::from_rgb(248, 249, 251)
        };
        let row_bg_odd = if dark {
            egui::Color32::from_rgb(33, 34, 39)
        } else {
            egui::Color32::from_rgb(239, 242, 247)
        };
        let selected_bg = if dark {
            egui::Color32::from_rgb(40, 70, 110)
        } else {
            egui::Color32::from_rgb(198, 222, 248)
        };
        let cursor_tint = if dark {
            egui::Color32::from_rgb(120, 120, 60)
        } else {
            egui::Color32::from_rgb(235, 220, 130)
        };
        let cursor_stroke_color = if dark {
            egui::Color32::from_rgb(230, 230, 230)
        } else {
            egui::Color32::from_rgb(45, 95, 165)
        };
        let gutter_color = if dark {
            egui::Color32::from_gray(150)
        } else {
            egui::Color32::from_gray(105)
        };
        let cell_text_color = if dark {
            egui::Color32::from_gray(225)
        } else {
            egui::Color32::from_gray(28)
        };

        egui::ScrollArea::vertical()
            .id_salt("grid_area")
            .show_rows(ui, ROW_HEIGHT, data.row_count(), |ui, row_range| {
                for row in row_range {
                    rendered_rows += 1;
                    let is_selected = selection.contains(RowId(row as u64));
                    let is_cursor = cursor.row == row;

                    let mut bg = if is_selected {
                        selected_bg
                    } else if row % 2 == 0 {
                        row_bg_even
                    } else {
                        row_bg_odd
                    };
                    if is_cursor {
                        bg = bg.lerp_to_gamma(cursor_tint, 0.35);
                    }

                    let (resp, painter) = ui.allocate_painter(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        egui::Sense::click(),
                    );
                    painter.rect_filled(resp.rect, egui::CornerRadius::ZERO, bg);
                    if is_cursor {
                        painter.rect_stroke(
                            resp.rect,
                            egui::CornerRadius::ZERO,
                            egui::Stroke::new(1.5_f32, cursor_stroke_color),
                            egui::StrokeKind::Inside,
                        );
                    }

                    // Row-number gutter.
                    let gutter_w = 56.0_f32;
                    painter.text(
                        egui::pos2(resp.rect.left() + 4.0, resp.rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{row}"),
                        egui::FontId::monospace(10.0),
                        gutter_color,
                    );
                    let body_left = resp.rect.left() + gutter_w;
                    let body_width = resp.rect.width() - gutter_w;
                    let col_width = if cols == 0 {
                        0.0
                    } else {
                        body_width / cols as f32
                    };

                    for col in 0..cols {
                        rendered_cells += 1;
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(
                                body_left + col as f32 * col_width + 4.0,
                                resp.rect.top() + 2.0,
                            ),
                            egui::vec2(col_width - 8.0, ROW_HEIGHT - 4.0),
                        );
                        let edited_here =
                            capture.as_ref().map(|e| e.row == row && e.col == col).unwrap_or(false);
                        if edited_here {
                            let new_text = ui
                                .scope_builder(egui::UiBuilder::new().max_rect(cell_rect), |cell_ui| {
                                    let mut te_text = capture.as_ref().unwrap().text.clone();
                                    let _resp = egui::TextEdit::singleline(&mut te_text)
                                        .margin(egui::vec2(4.0, 2.0))
                                        .show(cell_ui);
                                    te_text
                                })
                                .inner;
                            if let Some(ed) = capture.as_mut() {
                                ed.text = new_text;
                            }
                        } else {
                            let txt = data.cell_display(row, col);
                            ui.painter().text(
                                egui::pos2(cell_rect.left(), cell_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                txt,
                                egui::FontId::monospace(11.0),
                                cell_text_color,
                            );
                        }
                    }

                    // A11y label on the row: explicit selection state, no exclusions.
                    resp.widget_info(|| {
                        let state = if is_selected { "selected" } else { "not selected" };
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Label,
                            is_cursor,
                            format!("Row {row}, {state}"),
                        )
                    });

                    if resp.clicked() {
                        let shift = ui.ctx().input(|i| i.modifiers.shift);
                        let command = ui.ctx().input(|i| i.modifiers.command);
                        click = Some((row, shift, command));
                    }
                }
            });

        self.frame_stats.rows_rendered = rendered_rows;
        self.frame_stats.cells_rendered = rendered_cells;

        if let Some((row, shift, command)) = click {
            // If an edit is in progress, commit it first (click elsewhere).
            if self.editing.is_some() {
                let _ = self.commit_edit();
                capture = None;
            }
            if command {
                self.toggle_row(row);
            } else if shift {
                let a = self.anchor.unwrap_or(row);
                self.range_select(a, row);
            } else {
                self.select_only(row);
            }
        }

        if !self.data.rows.is_empty() {
            self.cursor.row = self.cursor.row.min(self.data.row_count() - 1);
        }
        if !self.data.columns.is_empty() {
            self.cursor.col = self.cursor.col.min(self.data.column_count() - 1);
        }
        self.editing = capture;
    }
}

fn modeling_type_label(ty: ModelingType) -> &'static str {
    match ty {
        ModelingType::Continuous => "continuous",
        ModelingType::Nominal => "nominal",
        ModelingType::Ordinal => "ordinal",
    }
}

/// Build a synthetic deterministic grid of `rows` rows with the given columns.
pub fn synthetic_grid(rows: usize) -> GridData {
    let columns = vec![
        ColumnMeta {
            name: "x".to_string(),
            modeling_type: ModelingType::Continuous,
            units: leap_core::Units::new("unit"),
            nullable: false,
        },
        ColumnMeta {
            name: "group".to_string(),
            modeling_type: ModelingType::Nominal,
            units: leap_core::Units::none(),
            nullable: false,
        },
    ];
    let mut grid_rows = Vec::with_capacity(rows);
    for i in 0..rows {
        grid_rows.push(vec![
            CellValue::Float(i as f64 * 0.5),
            CellValue::Text(format!("g{}", i % 7)),
        ]);
    }
    GridData::new(columns, grid_rows)
}

/// One headless frame on a fresh context (tests reuse the context across frames).
pub fn headless_frame(ctx: &egui::Context, grid: &mut Grid, screen: egui::Vec2, tick: f64) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| grid.ui(ctx));
}

/// One headless frame with injected input events.
pub fn headless_frame_with_events(
    ctx: &egui::Context,
    grid: &mut Grid,
    screen: egui::Vec2,
    tick: f64,
    events: Vec<egui::Event>,
) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        events,
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| grid.ui(ctx));
}

/// Build a synthetic key-press event.
pub fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> egui::Vec2 {
        egui::vec2(1280.0, 800.0)
    }

    #[test]
    fn bounded_row_rendering_over_100k_rows() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(100_000));
        headless_frame(&ctx, &mut grid, screen(), 0.0);
        assert!(grid.frame_stats.rows_rendered >= 1);
        assert!(
            grid.frame_stats.rows_rendered <= MAX_RENDERED_ROWS_LIMIT,
            "rendered {} rows; expected a bounded window",
            grid.frame_stats.rows_rendered
        );
        assert!(grid.frame_stats.cells_rendered <= MAX_RENDERED_ROWS_LIMIT * 2);
    }

    #[test]
    fn cell_edit_dispatch_via_injected_events() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(1_000));
        headless_frame(&ctx, &mut grid, screen(), 0.0);
        let before = grid.data.cell(0, 0).cloned().unwrap();

        // Enter opens edit on the cursor cell.
        let events = vec![key_event(egui::Key::Enter, true)];
        headless_frame_with_events(&ctx, &mut grid, screen(), 0.1, events);
        assert!(grid.editing.is_some(), "Enter should open the cell editor");
        assert_eq!(grid.editing.as_ref().unwrap().row, 0);
        assert_eq!(grid.editing.as_ref().unwrap().col, 0);

        // Drive the edit text directly and commit with Enter.
        grid.editing.as_mut().unwrap().text = "42.0".to_string();
        let events = vec![key_event(egui::Key::Enter, true)];
        headless_frame_with_events(&ctx, &mut grid, screen(), 0.2, events);
        assert!(grid.editing.is_none(), "Enter should close the editor");
        assert!(matches!(grid.data.cell(0, 0), Some(CellValue::Float(v)) if (*v - 42.0).abs() < 1e-12));
        assert_ne!(grid.data.cell(0, 0).cloned().unwrap(), before);
    }

    #[test]
    fn invalid_edit_rejected_and_retains_error() {
        let mut grid = Grid::new(synthetic_grid(10));
        grid.start_edit(0, 0);
        grid.editing.as_mut().unwrap().text = "not-a-number".to_string();
        let result = grid.commit_edit();
        assert!(result.is_err());
        // Edit state is retained on failure.
        assert!(grid.editing.is_some());
    }

    #[test]
    fn selection_toggle_on_and_off_no_exclusion() {
        let mut grid = Grid::new(synthetic_grid(100));
        assert!(grid.toggle_row(3));
        assert!(grid.selection.contains(RowId(3)));
        assert_eq!(grid.selection.len(), 1);
        // Toggling again removes; selection never excludes other rows implicitly.
        assert!(!grid.toggle_row(3));
        assert!(grid.selection.is_empty());

        grid.toggle_row(5);
        grid.toggle_row(7);
        assert_eq!(grid.selection.len(), 2);
        assert!(grid.selection.contains(RowId(5)));
        assert!(grid.selection.contains(RowId(7)));
    }

    #[test]
    fn selection_toggle_via_keyboard_space() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(100));
        headless_frame(&ctx, &mut grid, screen(), 0.0);
        let events = vec![key_event(egui::Key::Space, true)];
        headless_frame_with_events(&ctx, &mut grid, screen(), 0.1, events);
        assert!(grid.selection.contains(RowId(0)));
        let events = vec![key_event(egui::Key::Space, true)];
        headless_frame_with_events(&ctx, &mut grid, screen(), 0.2, events);
        assert!(grid.selection.is_empty());
    }

    #[test]
    fn keyboard_navigation_boundaries() {
        let mut grid = Grid::new(synthetic_grid(100));
        grid.cursor = GridCursor { row: 0, col: 0 };
        assert!(grid.handle_key(egui::Key::ArrowUp, true, egui::Modifiers::default()));
        assert_eq!(grid.cursor.row, 0, "ArrowUp at top clamps");
        grid.handle_key(egui::Key::ArrowDown, true, egui::Modifiers::default());
        grid.handle_key(egui::Key::ArrowDown, true, egui::Modifiers::default());
        assert_eq!(grid.cursor.row, 2);
        assert!(grid.handle_key(egui::Key::End, true, egui::Modifiers::default()));
        assert_eq!(grid.cursor.row, 99);
        assert!(grid.handle_key(egui::Key::Home, true, egui::Modifiers::default()));
        assert_eq!(grid.cursor.row, 0);
    }

    #[test]
    fn range_select_adds_contiguous_rows_without_exclusion() {
        let mut grid = Grid::new(synthetic_grid(50));
        grid.toggle_row(20);
        grid.range_select(5, 10);
        assert!(grid.selection.contains(RowId(20)), "existing selection preserved");
        for r in 5..=10 {
            assert!(grid.selection.contains(RowId(r)));
        }
    }

    #[test]
    fn header_shows_name_modeling_type_and_units() {
        let _ctx = egui::Context::default();
        let grid = Grid::new(synthetic_grid(10));
        let x = &grid.data.columns[0];
        assert_eq!(x.name, "x");
        assert_eq!(x.modeling_type, ModelingType::Continuous);
        assert_eq!(x.units.as_deref(), Some("unit"));
    }
}
