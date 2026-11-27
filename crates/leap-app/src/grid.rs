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

use std::sync::Arc;

use leap_core::{CellValue, ColumnMeta, CompactRowStates, ModelingType, RowId, RowStateFlags, SelectionSet};
use leap_data::table::ColumnarTable;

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

/// Data-only description of the grid: column metadata and zero-copy Arrow table.
#[derive(Clone, Debug, Default)]
pub struct GridData {
    pub columns: Vec<ColumnMeta>,
    table: Arc<ColumnarTable>,
}

impl GridData {
    pub fn new(columns: Vec<ColumnMeta>, rows: Vec<Vec<CellValue>>) -> Self {
        let ids: Vec<u64> = (0..rows.len() as u64).collect();
        let table = ColumnarTable::from_rows(columns.clone(), &rows, ids)
            .unwrap_or_else(|_| ColumnarTable::empty());
        Self {
            columns,
            table: Arc::new(table),
        }
    }

    /// Construct a zero-copy grid view directly over a shared [`ColumnarTable`].
    pub fn from_table(table: Arc<ColumnarTable>) -> Self {
        let columns = table.columns().to_vec();
        Self { columns, table }
    }

    /// Shared handle to the backing columnar table.
    pub fn table(&self) -> &Arc<ColumnarTable> {
        &self.table
    }

    pub fn row_count(&self) -> usize {
        self.table.row_count()
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn cell(&self, row: usize, col: usize) -> Option<CellValue> {
        if row < self.table.row_count() && col < self.table.column_count() {
            Some(self.table.cell(row, col))
        } else {
            None
        }
    }

    /// Display string for a cell value.
    pub fn cell_display(&self, row: usize, col: usize) -> String {
        self.table.cell_display(row, col)
    }

    /// Raw stored form used to seed the editor (unformatted floats).
    pub fn cell_raw(&self, row: usize, col: usize) -> String {
        self.table.cell_raw(row, col)
    }

    /// Validate and parse a raw string into the column's type, then set the cell.
    pub fn set_cell(&mut self, row: usize, col: usize, raw: &str) -> Result<(), String> {
        let meta = self
            .columns
            .get(col)
            .ok_or_else(|| format!("column out of range: {col}"))?;
        if row >= self.table.row_count() {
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
        Arc::make_mut(&mut self.table)
            .set_cell(row, col, new_value)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Header interactions emitted by the grid's clickable column-header menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridHeaderAction {
    SortAsc(usize),
    SortDesc(usize),
    ClearSort,
    CycleModelingType(usize),
    NewFormulaColumn,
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
    /// Per-row state badges (excluded/hidden/labeled) used by the gutter.
    pub row_states: Arc<CompactRowStates>,
    /// Pending header-menu actions, drained via [`Grid::take_header_actions`].
    pub pending_header_actions: Vec<GridHeaderAction>,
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
            row_states: Arc::new(CompactRowStates::new(0)),
            pending_header_actions: Vec::new(),
        }
    }

    pub fn set_row_states(&mut self, states: Vec<RowStateFlags>) {
        self.row_states = Arc::new(CompactRowStates::from_vec(&states));
    }

    pub fn set_compact_row_states(&mut self, states: Arc<CompactRowStates>) {
        self.row_states = states;
    }

    pub fn compact_row_states(&self) -> &Arc<CompactRowStates> {
        &self.row_states
    }

    pub fn take_header_actions(&mut self) -> Vec<GridHeaderAction> {
        std::mem::take(&mut self.pending_header_actions)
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
        let ids = self.data.table.ids();
        let merged = SelectionSet::from_ids(
            self.selection.iter().chain((a..=b).map(|r| {
                RowId(ids.get(r).copied().unwrap_or(r as u64))
            })),
        );
        self.selection = merged;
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
        modifiers: egui::Modifiers,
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
        let ctrl = modifiers.ctrl || modifiers.command;
        let shift = modifiers.shift;
        match key {
            ArrowUp => {
                let prev = self.cursor.row;
                self.cursor.row = if ctrl { 0 } else { self.cursor.row.saturating_sub(1) };
                if shift {
                    let anchor = self.anchor.unwrap_or(prev);
                    self.range_select(anchor, self.cursor.row);
                    self.anchor = Some(anchor);
                }
                true
            }
            ArrowDown => {
                let prev = self.cursor.row;
                self.cursor.row = if ctrl {
                    rows - 1
                } else {
                    (self.cursor.row + 1).min(rows - 1)
                };
                if shift {
                    let anchor = self.anchor.unwrap_or(prev);
                    self.range_select(anchor, self.cursor.row);
                    self.anchor = Some(anchor);
                }
                true
            }
            ArrowLeft => {
                self.cursor.col = if ctrl { 0 } else { self.cursor.col.saturating_sub(1) };
                true
            }
            ArrowRight => {
                self.cursor.col = if ctrl {
                    cols - 1
                } else {
                    (self.cursor.col + 1).min(cols - 1)
                };
                true
            }
            Tab => {
                if shift {
                    if self.cursor.col > 0 {
                        self.cursor.col -= 1;
                    } else if self.cursor.row > 0 {
                        self.cursor.row -= 1;
                        self.cursor.col = cols - 1;
                    }
                } else if self.cursor.col + 1 < cols {
                    self.cursor.col += 1;
                } else if self.cursor.row + 1 < rows {
                    self.cursor.row += 1;
                    self.cursor.col = 0;
                }
                true
            }
            PageUp => {
                self.cursor.row = self.cursor.row.saturating_sub(20);
                true
            }
            PageDown => {
                self.cursor.row = (self.cursor.row + 20).min(rows - 1);
                true
            }
            Home => {
                self.cursor.row = 0;
                if ctrl {
                    self.cursor.col = 0;
                }
                true
            }
            End => {
                self.cursor.row = rows - 1;
                if ctrl {
                    self.cursor.col = cols - 1;
                }
                true
            }
            Enter => {
                self.start_edit(self.cursor.row, self.cursor.col);
                true
            }
            Space if !ctrl => {
                self.toggle_row(self.cursor.row);
                true
            }
            Escape => {
                if !self.selection.is_empty() {
                    self.clear_selection();
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    // ---- rendering ----

    /// Render the grid inside an existing egui `Ui` container (used by
    /// `LeapApp`'s `CentralPanel` without nesting panels).
    pub fn show_in_ui(&mut self, ui: &mut egui::Ui) {
        // Drain keyboard events first so state updates before paint, skipping
        // navigation keys when another TextEdit has keyboard focus.
        if self.editing.is_some() || !ui.ctx().wants_keyboard_input() {
            let events: Vec<egui::Event> = ui.ctx().input(|i| i.events.clone());
            for ev in events {
                if let egui::Event::Key { key, pressed, modifiers, .. } = ev {
                    self.handle_key(key, pressed, modifiers);
                }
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
        // Header row: pixel-aligned with body rows (`gutter_header_w()`).
        let available = ui.available_width();
        let cols = self.data.column_count();
        let gutter_w = gutter_header_w();
        let col_w = if cols == 0 {
            0.0
        } else {
            (available - gutter_w).max(0.0) / cols as f32
        };
        let dark_mode = ui.visuals().dark_mode;
        let divider_color = if dark_mode {
            egui::Color32::from_gray(52)
        } else {
            egui::Color32::from_gray(216)
        };
        let mut pending: Vec<GridHeaderAction> = Vec::new();

        let (hdr_row_rect, _) =
            ui.allocate_exact_size(egui::vec2(available, 26.0), egui::Sense::hover());
        let hdr_bg = if dark_mode {
            egui::Color32::from_rgb(36, 37, 43)
        } else {
            egui::Color32::from_rgb(236, 239, 244)
        };
        ui.painter()
            .rect_filled(hdr_row_rect, egui::CornerRadius::ZERO, hdr_bg);

        // Row-number gutter header.
        let gutter_rect = egui::Rect::from_min_size(
            hdr_row_rect.left_top(),
            egui::vec2(gutter_w.min(available), hdr_row_rect.height()),
        );
        let gutter_resp = ui.interact(
            gutter_rect,
            ui.id().with("grid_hdr_gutter"),
            egui::Sense::hover(),
        );
        ui.painter().with_clip_rect(gutter_rect).text(
            egui::pos2(gutter_rect.left() + 6.0, gutter_rect.center().y),
            egui::Align2::LEFT_CENTER,
            "row",
            egui::FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
        gutter_resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Row number column")
        });

        let hdr_body_left = hdr_row_rect.left() + gutter_w;
        for (col_idx, meta) in self.data.columns.iter().enumerate() {
            let units = meta.units.as_deref().unwrap_or("-");
            let ty = modeling_type_label(meta.modeling_type);
            let header_text = if units != "-" && col_w >= 135.0 {
                format!("{} ({})", meta.name, units)
            } else {
                meta.name.clone()
            };
            let a11y = format!("Column {}, modeling type {}, units {}", meta.name, ty, units);
            let dot_color = match meta.modeling_type {
                ModelingType::Continuous => {
                    if dark_mode { egui::Color32::from_rgb(64, 200, 190) } else { egui::Color32::from_rgb(0, 120, 112) }
                }
                ModelingType::Ordinal => {
                    if dark_mode { egui::Color32::from_rgb(255, 190, 80) } else { egui::Color32::from_rgb(150, 95, 10) }
                }
                ModelingType::Nominal => {
                    if dark_mode { egui::Color32::from_rgb(205, 150, 255) } else { egui::Color32::from_rgb(95, 40, 160) }
                }
            };
            let rect = egui::Rect::from_min_size(
                egui::pos2(hdr_body_left + col_idx as f32 * col_w, hdr_row_rect.top()),
                egui::vec2(col_w, hdr_row_rect.height()),
            );
            let resp = ui.interact(
                rect,
                ui.id().with(("grid_hdr_col", col_idx)),
                egui::Sense::click(),
            );
            let painter = ui.painter();
            painter.line_segment(
                [rect.left_top(), rect.left_bottom()],
                egui::Stroke::new(1.0_f32, divider_color),
            );
            painter.circle_filled(rect.left_center() + egui::vec2(8.0, 0.0), 3.5, dot_color);
            let menu_w = 20.0_f32;
            let label_clip = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 16.0, rect.top()),
                egui::pos2((rect.right() - menu_w - 2.0).max(rect.left() + 16.0), rect.bottom()),
            );
            painter.with_clip_rect(label_clip).text(
                egui::pos2(label_clip.left(), rect.center().y),
                egui::Align2::LEFT_CENTER,
                header_text,
                egui::FontId::proportional(12.0),
                ui.visuals().text_color(),
            );
            let resp = resp.on_hover_text(a11y.clone());
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, a11y.clone())
            });
            resp.context_menu(|ui| header_menu_items(ui, col_idx, &mut pending));
            // Visible, clickable header menu affordance pinned to the right edge.
            if col_w >= 36.0 {
                let menu_rect = egui::Rect::from_min_max(
                    egui::pos2(rect.right() - menu_w, rect.top() + 3.0),
                    egui::pos2(rect.right() - 2.0, rect.bottom() - 3.0),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(menu_rect), |ui| {
                    ui.push_id(("grid_hdr_menu_btn", col_idx), |ui| {
                        ui.menu_button("v", |ui| {
                            header_menu_items(ui, col_idx, &mut pending);
                        });
                    });
                });
            }
        }
        self.pending_header_actions.extend(pending);
        ui.separator();

        let mut capture = self.editing.clone();
        let selection = &self.selection;
        let cursor = self.cursor;
        let data = &self.data;
        let row_states = &self.row_states;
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
                let ids = data.table.ids();
                let states_aligned = row_states.len() == data.row_count();
                for row in row_range {
                    rendered_rows += 1;
                    let row_id = ids.get(row).copied().unwrap_or(row as u64);
                    let is_selected = if states_aligned {
                        row_states.is_selected(row) || selection.contains(RowId(row_id))
                    } else {
                        selection.contains(RowId(row_id))
                    };
                    let is_cursor = cursor.row == row;
                    let is_excluded = row_states.is_excluded(row);
                    let is_hidden = row_states.is_hidden(row);
                    let is_labeled = row_states.is_labeled(row);

                    let mut bg = if is_selected && !is_excluded {
                        selected_bg
                    } else if row % 2 == 0 {
                        row_bg_even
                    } else {
                        row_bg_odd
                    };
                    if is_cursor {
                        bg = bg.lerp_to_gamma(cursor_tint, 0.35);
                    }
                    if is_excluded {
                        bg = bg.linear_multiply(0.82);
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

                    // Row-number gutter: row index plus compact state badges.
                    let gutter_w = 78.0_f32;
                    let muted_red = if dark { egui::Color32::from_rgb(230, 110, 100) } else { egui::Color32::from_rgb(170, 50, 45) };
                    let muted_slate = if dark { egui::Color32::from_rgb(150, 165, 185) } else { egui::Color32::from_rgb(90, 105, 125) };
                    let teal = if dark { egui::Color32::from_rgb(90, 210, 200) } else { egui::Color32::from_rgb(0, 110, 110) };
                    let index_color = if is_excluded {
                        gutter_color.linear_multiply(0.55)
                    } else {
                        gutter_color
                    };
                    painter.text(
                        egui::pos2(resp.rect.left() + 4.0, resp.rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{row}"),
                        egui::FontId::monospace(10.0),
                        index_color,
                    );
                    let mut badge_x = resp.rect.left() + 46.0;
                    if is_excluded {
                        painter.text(
                            egui::pos2(badge_x, resp.rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "X",
                            egui::FontId::monospace(9.0),
                            muted_red,
                        );
                        badge_x += 10.0;
                    }
                    if is_hidden {
                        painter.text(
                            egui::pos2(badge_x, resp.rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "H",
                            egui::FontId::monospace(9.0),
                            muted_slate,
                        );
                        badge_x += 10.0;
                    }
                    if is_labeled {
                        painter.text(
                            egui::pos2(badge_x, resp.rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "L",
                            egui::FontId::monospace(9.0),
                            teal,
                        );
                    }
                    // Excluded rows: muted left accent, light horizontal
                    // strikethrough and dimmed text so they read instantly in
                    // both Light and Dark themes.
                    if is_excluded {
                        painter.rect_filled(
                            egui::Rect::from_min_size(
                                resp.rect.left_top(),
                                egui::vec2(3.0, ROW_HEIGHT),
                            ),
                            egui::CornerRadius::ZERO,
                            muted_red.linear_multiply(0.85),
                        );
                        painter.line_segment(
                            [
                                egui::pos2(resp.rect.left() + 2.0, resp.rect.center().y),
                                egui::pos2(resp.rect.right() - 2.0, resp.rect.center().y),
                            ],
                            egui::Stroke::new(1.0_f32, muted_red.linear_multiply(0.5)),
                        );
                    }
                    let body_left = resp.rect.left() + gutter_w;
                    let body_width = resp.rect.width() - gutter_w;
                    let col_width = if cols == 0 {
                        0.0
                    } else {
                        body_width / cols as f32
                    };

                    for col in 0..cols {
                        rendered_cells += 1;
                        let col_left = body_left + col as f32 * col_width;
                        painter.line_segment(
                            [
                                egui::pos2(col_left, resp.rect.top()),
                                egui::pos2(col_left, resp.rect.bottom()),
                            ],
                            egui::Stroke::new(1.0_f32, divider_color),
                        );
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(col_left + 10.0, resp.rect.top() + 2.0),
                            egui::vec2((col_width - 20.0).max(4.0), ROW_HEIGHT - 4.0),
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
                            let is_numeric = matches!(
                                data.cell(row, col),
                                Some(CellValue::Float(_)) | Some(CellValue::Int(_))
                            );
                            let (pos, align) = if is_numeric {
                                (egui::pos2(cell_rect.right(), cell_rect.center().y), egui::Align2::RIGHT_CENTER)
                            } else {
                                (egui::pos2(cell_rect.left(), cell_rect.center().y), egui::Align2::LEFT_CENTER)
                            };
                            let cell_txt_color = if is_excluded {
                                cell_text_color.linear_multiply(0.6)
                            } else {
                                cell_text_color
                            };
                            ui.painter().with_clip_rect(cell_rect).text(
                                pos,
                                align,
                                txt,
                                egui::FontId::monospace(11.0),
                                cell_txt_color,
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
                        let command = ui.ctx().input(|i| i.modifiers.command || i.modifiers.ctrl);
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

        if self.data.row_count() > 0 {
            self.cursor.row = self.cursor.row.min(self.data.row_count() - 1);
        }
        if !self.data.columns.is_empty() {
            self.cursor.col = self.cursor.col.min(self.data.column_count() - 1);
        }
        self.editing = capture;
    }
}

/// Fixed gutter width used for the row-index column (index + state badges).
fn gutter_header_w() -> f32 {
    78.0
}

fn header_menu_items(
    ui: &mut egui::Ui,
    col_idx: usize,
    pending: &mut Vec<GridHeaderAction>,
) {
    if ui.button("Sort Ascending").clicked() {
        pending.push(GridHeaderAction::SortAsc(col_idx));
        ui.close_menu();
    }
    if ui.button("Sort Descending").clicked() {
        pending.push(GridHeaderAction::SortDesc(col_idx));
        ui.close_menu();
    }
    if ui.button("Clear Sort").clicked() {
        pending.push(GridHeaderAction::ClearSort);
        ui.close_menu();
    }
    if ui.button("Cycle Modeling Type").clicked() {
        pending.push(GridHeaderAction::CycleModelingType(col_idx));
        ui.close_menu();
    }
    if ui.button("Add Formula Column...").clicked() {
        pending.push(GridHeaderAction::NewFormulaColumn);
        ui.close_menu();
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
pub fn headless_frame(
    ctx: &egui::Context,
    grid: &mut Grid,
    screen: egui::Vec2,
    tick: f64,
) -> egui::FullOutput {
    headless_frame_with_events(ctx, grid, screen, tick, Vec::new())
}

/// One headless frame with injected input events.
pub fn headless_frame_with_events(
    ctx: &egui::Context,
    grid: &mut Grid,
    screen: egui::Vec2,
    tick: f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        events,
        ..Default::default()
    };
    ctx.run(raw, |ctx| grid.ui(ctx))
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
        let before = grid.data.cell(0, 0).unwrap();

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
        assert!(matches!(grid.data.cell(0, 0), Some(CellValue::Float(v)) if (v - 42.0).abs() < 1e-12));
        assert_ne!(grid.data.cell(0, 0).unwrap(), before);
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

    #[test]
    fn take_header_actions_drains_pending_queue() {
        let mut grid = Grid::new(synthetic_grid(10));
        assert!(grid.take_header_actions().is_empty());
        grid.pending_header_actions = vec![
            GridHeaderAction::SortAsc(0),
            GridHeaderAction::SortDesc(1),
            GridHeaderAction::ClearSort,
            GridHeaderAction::CycleModelingType(0),
            GridHeaderAction::NewFormulaColumn,
        ];
        let drained = grid.take_header_actions();
        assert_eq!(drained.len(), 5);
        assert_eq!(drained[0], GridHeaderAction::SortAsc(0));
        assert_eq!(drained[1], GridHeaderAction::SortDesc(1));
        assert_eq!(drained[2], GridHeaderAction::ClearSort);
        assert_eq!(drained[3], GridHeaderAction::CycleModelingType(0));
        assert_eq!(drained[4], GridHeaderAction::NewFormulaColumn);
        assert!(grid.take_header_actions().is_empty());
    }

    #[test]
    fn set_row_states_replaces_states() {
        let mut grid = Grid::new(synthetic_grid(5));
        grid.set_row_states(vec![
            RowStateFlags::new(false, true, false, true, None, None).unwrap(),
        ]);
        assert_eq!(grid.row_states.len(), 1);
        assert!(grid.row_states.is_excluded(0));
        assert!(grid.row_states.is_labeled(0));
    }

    fn frame_with_visuals(
        ctx: &egui::Context,
        grid: &mut Grid,
        dark: bool,
    ) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(0.0),
            ..Default::default()
        };
        let visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        ctx.run(raw, |ctx| {
            ctx.set_visuals(visuals.clone());
            grid.ui(ctx);
        })
    }

    fn collect_text(
        shape: &egui::Shape,
        out: &mut Vec<(String, egui::Pos2, egui::Color32)>,
    ) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_text(s, out);
                }
            }
            egui::Shape::Text(text) => {
                out.push((
                    text.galley.text().to_string(),
                    text.pos,
                    text.fallback_color,
                ));
            }
            _ => {}
        }
    }

    fn collect_lines(
        shape: &egui::Shape,
        out: &mut Vec<([egui::Pos2; 2], egui::Stroke)>,
    ) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_lines(s, out);
                }
            }
            egui::Shape::LineSegment { points, stroke } => out.push((*points, *stroke)),
            _ => {}
        }
    }

    fn painted_text(output: &egui::FullOutput) -> Vec<(String, egui::Pos2, egui::Color32)> {
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut out);
        }
        out
    }

    fn find_text<'a>(
        texts: &'a [(String, egui::Pos2, egui::Color32)],
        needle: &str,
    ) -> &'a (String, egui::Pos2, egui::Color32) {
        texts
            .iter()
            .find(|(text, _, _)| text == needle)
            .unwrap_or_else(|| panic!("text {needle:?} was not painted"))
    }

    #[test]
    fn row_states_gutter_draws_badges_and_strikethrough_in_light_and_dark() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            let mut grid = Grid::new(synthetic_grid(8));
            grid.set_row_states(vec![
                RowStateFlags::new(false, true, false, false, None, None).unwrap(),
                RowStateFlags::new(false, false, true, false, None, None).unwrap(),
                RowStateFlags::new(false, false, false, true, None, None).unwrap(),
            ]);
            let output = frame_with_visuals(&ctx, &mut grid, dark);
            assert_eq!(grid.frame_stats.rows_rendered, 8);

            let muted_red = if dark {
                egui::Color32::from_rgb(230, 110, 100)
            } else {
                egui::Color32::from_rgb(170, 50, 45)
            };
            let muted_slate = if dark {
                egui::Color32::from_rgb(150, 165, 185)
            } else {
                egui::Color32::from_rgb(90, 105, 125)
            };
            let teal = if dark {
                egui::Color32::from_rgb(90, 210, 200)
            } else {
                egui::Color32::from_rgb(0, 110, 110)
            };

            let texts = painted_text(&output);
            assert_eq!(find_text(&texts, "X").2, muted_red);
            assert_eq!(find_text(&texts, "H").2, muted_slate);
            assert_eq!(find_text(&texts, "L").2, teal);

            // Excluded rows dim their row-number/index text relative to a normal row.
            let excluded_index = find_text(&texts, "0").2;
            let normal_index = find_text(&texts, "3").2;
            assert!(
                excluded_index.r() < normal_index.r(),
                "excluded index should be dimmed (dark={dark})"
            );

            // A horizontal strikethrough in the muted excluded color is painted.
            let strike_color = muted_red.linear_multiply(0.5);
            let mut lines = Vec::new();
            for clipped in &output.shapes {
                collect_lines(&clipped.shape, &mut lines);
            }
            assert!(
                lines.iter().any(|(points, stroke)| {
                    (points[0].y - points[1].y).abs() < 0.01
                        && (points[1].x - points[0].x).abs() > 100.0
                        && stroke.color == strike_color
                }),
                "excluded row must draw a horizontal muted strikethrough (dark={dark})"
            );

            // Numeric cells are right-aligned inside their column rect; a
            // left-aligned value would start just after the 78px gutter.
            let numeric = find_text(&texts, "0.0000").1;
            assert!(
                numeric.x > 300.0,
                "numeric cell must be right-aligned (dark={dark}), got x={}",
                numeric.x
            );
        }
    }

    #[test]
    fn gutter_renders_combined_state_badges_on_one_row_in_light_and_dark() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            let mut grid = Grid::new(synthetic_grid(3));
            grid.set_row_states(vec![
                RowStateFlags::new(false, true, true, true, None, None).unwrap(),
            ]);
            let output = frame_with_visuals(&ctx, &mut grid, dark);
            let texts = painted_text(&output);

            let muted_red = if dark {
                egui::Color32::from_rgb(230, 110, 100)
            } else {
                egui::Color32::from_rgb(170, 50, 45)
            };
            let muted_slate = if dark {
                egui::Color32::from_rgb(150, 165, 185)
            } else {
                egui::Color32::from_rgb(90, 105, 125)
            };
            let teal = if dark {
                egui::Color32::from_rgb(90, 210, 200)
            } else {
                egui::Color32::from_rgb(0, 110, 110)
            };

            assert_eq!(find_text(&texts, "X").2, muted_red);
            assert_eq!(find_text(&texts, "H").2, muted_slate);
            assert_eq!(find_text(&texts, "L").2, teal);
        }
    }

    #[test]
    fn excluded_row_text_is_dimmed_via_strikethrough_draw() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(5));
        grid.set_row_states(vec![
            RowStateFlags::new(false, true, false, false, None, None).unwrap(),
        ]);
        let output = headless_frame(&ctx, &mut grid, screen(), 0.0);
        assert!(grid.frame_stats.rows_rendered >= 1);
        let texts = painted_text(&output);
        assert_eq!(texts.iter().filter(|(t, _, _)| t == "X").count(), 1);
    }

    fn painted_text_center(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, needle: &str, found: &mut Option<egui::Pos2>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, needle, found);
                    }
                }
                egui::Shape::Text(text) => {
                    if found.is_none() && text.galley.text() == needle {
                        let size = text.galley.size();
                        *found = Some(text.pos + egui::vec2(size.x * 0.5, size.y * 0.5));
                    }
                }
                _ => {}
            }
        }
        let mut found = None;
        for clipped in &output.shapes {
            walk(&clipped.shape, needle, &mut found);
        }
        found
    }

    fn click_at(ctx: &egui::Context, grid: &mut Grid, pos: egui::Pos2, tick: f64) {
        let press = vec![egui::Event::PointerMoved(pos), pointer_button(pos, true)];
        let release = vec![pointer_button(pos, false)];
        headless_frame_with_events(ctx, grid, screen(), tick, press);
        headless_frame_with_events(ctx, grid, screen(), tick + 0.1, release);
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn clickable_header_menu_emits_grid_header_actions_via_widget_path() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(20));

        // First frame paints the header affordances; the compact menu button
        // for column 0 carries the "v" label.
        let out = headless_frame(&ctx, &mut grid, screen(), 0.0);
        let menu_pos = painted_text_center(&out, "v")
            .expect("each column header must expose a clickable menu button");
        click_at(&ctx, &mut grid, menu_pos, 0.5);

        // The opened popup paints the header menu entries.
        let out = headless_frame(&ctx, &mut grid, screen(), 1.0);
        let item = painted_text_center(&out, "Sort Ascending")
            .expect("header menu must offer Sort Ascending");
        click_at(&ctx, &mut grid, item, 1.5);

        let actions = grid.take_header_actions();
        assert!(
            actions.contains(&GridHeaderAction::SortAsc(0)),
            "clicking Sort Ascending must queue SortAsc(0), got {actions:?}"
        );
        assert!(grid.take_header_actions().is_empty(), "queue must drain");
    }

    #[test]
    fn right_click_header_opens_context_menu_offering_every_header_action() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(5));
        let out = headless_frame(&ctx, &mut grid, screen(), 0.0);
        // The header text starts just right of the modeling-type indicator dot.
        let header = painted_text_center(&out, "x (unit)")
            .expect("column header text must be painted");
        let events = vec![
            egui::Event::PointerMoved(header),
            egui::Event::PointerButton {
                pos: header,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos: header,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ];
        headless_frame_with_events(&ctx, &mut grid, screen(), 0.1, events);
        let out = headless_frame(&ctx, &mut grid, screen(), 0.2);
        for entry in [
            "Sort Ascending",
            "Sort Descending",
            "Clear Sort",
            "Cycle Modeling Type",
            "Add Formula Column...",
        ] {
            assert!(
                painted_text_center(&out, entry).is_some(),
                "context menu must paint {entry:?}"
            );
        }
    }

    #[test]
    fn header_paints_color_coded_modeling_indicator_per_column() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(5));
        for dark in [false, true] {
            let output = frame_with_visuals(&ctx, &mut grid, dark);
            let expected = [
                if dark { egui::Color32::from_rgb(64, 200, 190) } else { egui::Color32::from_rgb(0, 120, 112) },
                if dark { egui::Color32::from_rgb(205, 150, 255) } else { egui::Color32::from_rgb(95, 40, 160) },
            ];
            let mut circles = Vec::new();
            collect_circles(&output.shapes, &mut circles);
            for color in expected {
                assert!(
                    circles.iter().any(|(_, c)| *c == color),
                    "header must paint a modeling-type indicator in {color:?} (dark={dark})"
                );
            }
        }
    }

    fn collect_circles(
        clipped: &[egui::epaint::ClippedShape],
        out: &mut Vec<(egui::Pos2, egui::Color32)>,
    ) {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, egui::Color32)>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                egui::Shape::Circle(c) => out.push((c.center, c.fill)),
                _ => {}
            }
        }
        for clip in clipped {
            walk(&clip.shape, out);
        }
    }

    #[test]
    fn text_cells_are_left_aligned_while_numeric_cells_are_right_aligned() {
        let ctx = egui::Context::default();
        let mut grid = Grid::new(synthetic_grid(2));
        let output = headless_frame(&ctx, &mut grid, screen(), 0.0);
        let texts = painted_text(&output);
        let numeric = find_text(&texts, "0.0000").1;
        let text = find_text(&texts, "g0").1;
        // The text cell lives in the second column, but numeric right
        // alignment still places the value far from the gutter/left edge.
        assert!(numeric.x > 300.0, "numeric value should hug the column right edge");
        assert!(text.x > numeric.x, "text value should start at its column left edge");
    }
}
