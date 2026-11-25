//! R04 desktop prototype: headless egui 0.31 + egui_plot 0.31 vertical slice.
//!
//! This crate is a disposable, isolated research prototype. It renders a
//! vertical slice of the target workflow — virtualized grid -> cell edit /
//! undo / redo -> fitted model output -> linked plots -> keyboard navigation —
//! entirely headless: no windowing, X11/Wayland or GPU are involved. Frames
//! are driven by `egui::Context::run` with an explicit [`egui::RawInput`].
//!
//! Evidence: every latency number produced here is **headless CPU** and is
//! explicitly NOT representative of GPU wgpu frame pacing.

use std::collections::HashSet;

use serde::Serialize;

/// Total rows in the shared synthetic fixture.
pub const ROW_COUNT: usize = 100_000;
/// Columns: 4 numeric (x,y,z,w) + 2 string (group,note).
pub const COL_COUNT: usize = 6;
/// Visible-row height used by the virtualized grid.
pub const ROW_HEIGHT: f32 = 22.0;
/// Fixed histogram bin count.
pub const HIST_BINS: usize = 40;

/// Deterministic, hash-based synthetic dataset (no external rng; reproducible).
#[derive(Clone, Debug)]
pub struct Dataset {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub z: Vec<f64>,
    pub w: Vec<f64>,
    pub groups: Vec<String>,
    pub notes: Vec<String>,
}

/// Hash-based deterministic pseudo-random f64 in [0, 1).
fn hash_unit(i: u64) -> f64 {
    let mut x = i
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0x1234_5678_9ABC_DEF1);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

impl Dataset {
    pub fn synthetic(rows: usize) -> Self {
        let mut x = Vec::with_capacity(rows);
        let mut y = Vec::with_capacity(rows);
        let mut z = Vec::with_capacity(rows);
        let mut w = Vec::with_capacity(rows);
        let mut groups = Vec::with_capacity(rows);
        let mut notes = Vec::with_capacity(rows);
        for i in 0..rows {
            let u = hash_unit(i as u64);
            let xval = u * 100.0;
            // y = 2.5 + 1.7 * x + noise (deterministic), well-behaved for OLS fitting.
            let yval = 2.5 + 1.7 * xval + (hash_unit(i as u64 ^ 0xA5A5_A5A5) - 0.5) * 20.0;
            let zval = -1.0 + 5.0 * hash_unit(i as u64 ^ 0x5A5A_5A5A);
            let wval = u * u * 50.0;
            x.push(xval);
            y.push(yval);
            z.push(zval);
            w.push(wval);
            groups.push(format!("g{}", i % 7));
            notes.push(format!("note-{i}"));
        }
        Dataset { x, y, z, w, groups, notes }
    }

    pub fn len(&self) -> usize {
        self.x.len()
    }

    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    pub fn is_numeric(col: usize) -> bool {
        col < 4
    }

    pub fn numeric(&self, col: usize) -> &Vec<f64> {
        match col {
            0 => &self.x,
            1 => &self.y,
            2 => &self.z,
            3 => &self.w,
            _ => panic!("numeric column index out of range: {col}"),
        }
    }

    pub fn numeric_mut(&mut self, col: usize) -> &mut Vec<f64> {
        match col {
            0 => &mut self.x,
            1 => &mut self.y,
            2 => &mut self.z,
            3 => &mut self.w,
            _ => panic!("numeric column index out of range: {col}"),
        }
    }

    pub fn string_col(&self, col: usize) -> &Vec<String> {
        match col {
            4 => &self.groups,
            5 => &self.notes,
            _ => panic!("string column index out of range: {col}"),
        }
    }

    pub fn string_col_mut(&mut self, col: usize) -> &mut Vec<String> {
        match col {
            4 => &mut self.groups,
            5 => &mut self.notes,
            _ => panic!("string column index out of range: {col}"),
        }
    }

    pub fn cell_value(&self, row: usize, col: usize) -> String {
        if col < 4 {
            format!("{:.4}", self.numeric(col)[row])
        } else {
            self.string_col(col)[row].clone()
        }
    }

    pub fn set_cell(&mut self, row: usize, col: usize, value: &str) -> Result<(), String> {
        if col < 4 {
            let v: f64 = value
                .parse()
                .map_err(|_| format!("not a number: {value:?}"))?;
            self.numeric_mut(col)[row] = v;
        } else {
            if value.is_empty() {
                return Err("value must not be empty".to_string());
            }
            let col_values = self.string_col_mut(col);
            let cell = col_values.get_mut(row).ok_or("row out of range")?;
            *cell = value.to_string();
        }
        Ok(())
    }

    pub fn column_label(col: usize) -> &'static str {
        match col {
            0 => "x",
            1 => "y",
            2 => "z",
            3 => "w",
            4 => "group",
            5 => "note",
            _ => unreachable!(),
        }
    }
}

/// A recorded cell edit (an undoable unit).
#[derive(Clone, Debug)]
struct Edit {
    row: usize,
    col: usize,
    prev: String,
    new: String,
}

/// OLS fit y = intercept + slope * x over the current dataset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    pub intercept: f64,
    pub slope: f64,
    pub n: usize,
}

impl Model {
    pub fn fit_line(data: &Dataset) -> Model {
        let n = data.len();
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;
        let mut sum_xy = 0.0;
        let mut sum_xx = 0.0;
        for i in 0..n {
            let x = data.x[i];
            let y = data.y[i];
            sum_x += x;
            sum_y += y;
            sum_xy += x * y;
            sum_xx += x * x;
        }
        let denom = n as f64 * sum_xx - sum_x * sum_x;
        let slope = if denom.abs() < f64::EPSILON {
            0.0
        } else {
            (n as f64 * sum_xy - sum_x * sum_y) / denom
        };
        let intercept = (sum_y - slope * sum_x) / n as f64;
        Model { intercept, slope, n }
    }
}

/// Keyboard focus/navigation state for the grid.
#[derive(Clone, Debug, Default)]
pub struct KeyboardNav {
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub in_edit: bool,
}

/// State of an in-progress cell edit.
#[derive(Clone, Debug)]
pub struct EditState {
    pub row: usize,
    pub col: usize,
    pub text: String,
}

/// Snapshot of per-frame grid/plot rendering state (used by tests).
#[derive(Clone, Debug, Default)]
pub struct FrameStats {
    pub rows_rendered: usize,
    pub cells_rendered: usize,
    pub selected_points_rendered: usize,
}

/// The whole application state.
pub struct App {
    pub data: Dataset,
    /// Explicit row-ID selection set. Plots render this; nothing is
    /// implicitly excluded from the plots.
    pub selected: HashSet<u32>,
    /// Anchor row for shift-range selection.
    pub anchor: Option<u32>,
    pub cursor: KeyboardNav,
    pub editing: Option<EditState>,
    pub model: Option<Model>,
    pub model_stale: bool,
    pub error: Option<String>,
    undo_stack: Vec<Edit>,
    redo_stack: Vec<Edit>,
    pub frame_stats: FrameStats,
    hist_cache: Option<Vec<f64>>,
    hist_dirty: bool,
}

impl App {
    pub fn new(rows: usize) -> Self {
        App {
            data: Dataset::synthetic(rows),
            selected: HashSet::new(),
            anchor: None,
            cursor: KeyboardNav { cursor_row: 0, cursor_col: 0, in_edit: false },
            editing: None,
            model: None,
            model_stale: true,
            error: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            frame_stats: FrameStats::default(),
            hist_cache: None,
            hist_dirty: true,
        }
    }

    // ---- selection (explicit row-ID set) ----

    pub fn toggle_row(&mut self, row: u32) {
        if !self.selected.insert(row) {
            self.selected.remove(&row);
        }
        self.anchor = Some(row);
    }

    pub fn range_select(&mut self, from: u32, to: u32) {
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        for r in a..=b {
            self.selected.insert(r);
        }
        self.anchor = Some(to);
    }

    pub fn select_only(&mut self, row: u32) {
        self.selected.clear();
        self.selected.insert(row);
        self.anchor = Some(row);
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    // ---- cell editing ----

    pub fn start_edit(&mut self, row: usize, col: usize) {
        let text = self.data.cell_value(row, col);
        self.editing = Some(EditState { row, col, text });
        self.cursor.in_edit = true;
        self.cursor.cursor_row = row;
        self.cursor.cursor_col = col;
    }

    pub fn cancel_edit(&mut self) {
        self.editing = None;
        self.cursor.in_edit = false;
    }

    pub fn commit_edit(&mut self) -> Result<(), String> {
        let Some(edit) = self.editing.clone() else { return Ok(()) };
        // Capture the previous value with full precision (shortest round-trip
        // repr for numeric columns) so undo restores exactly.
        let prev = if Dataset::is_numeric(edit.col) {
            format!("{}", self.data.numeric(edit.col)[edit.row])
        } else {
            self.data.string_col(edit.col)[edit.row].clone()
        };
        let raw = edit.text.clone();
        self.data.set_cell(edit.row, edit.col, &raw)?;
        let unchanged = Dataset::is_numeric(edit.col)
            && prev.parse::<f64>().map(|p| raw.parse::<f64>().map(|r| p == r).unwrap_or(false)).unwrap_or(false);
        if !unchanged {
            self.undo_stack.push(Edit { row: edit.row, col: edit.col, prev, new: raw.clone() });
            self.redo_stack.clear();
            self.model_stale = true;
            self.hist_dirty = true;
        }
        self.editing = None;
        self.cursor.in_edit = false;
        Ok(())
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo_stack.pop() else { return false };
        let _ = self.data.set_cell(edit.row, edit.col, &edit.prev);
        self.redo_stack.push(Edit {
            row: edit.row,
            col: edit.col,
            prev: edit.prev.clone(),
            new: edit.new.clone(),
        });
        self.model_stale = true;
        self.hist_dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo_stack.pop() else { return false };
        let _ = self.data.set_cell(edit.row, edit.col, &edit.new);
        self.undo_stack.push(Edit {
            row: edit.row,
            col: edit.col,
            prev: edit.prev.clone(),
            new: edit.new.clone(),
        });
        self.model_stale = true;
        self.hist_dirty = true;
        true
    }

    pub fn refit_model(&mut self) {
        self.model = Some(Model::fit_line(&self.data));
        self.model_stale = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    // ---- keyboard ----

    pub fn handle_key(&mut self, key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> bool {
        if !pressed {
            return false;
        }
        use egui::Key::*;
        if modifiers.command {
            match key {
                Z => {
                    if modifiers.shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
                    return true;
                }
                Y => {
                    self.redo();
                    return true;
                }
                _ => {}
            }
        }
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
                _ => {}
            }
            return false;
        }
        let rows = self.data.len();
        match key {
            ArrowUp => {
                self.cursor.cursor_row = self.cursor.cursor_row.saturating_sub(1);
                true
            }
            ArrowDown => {
                self.cursor.cursor_row = (self.cursor.cursor_row + 1).min(rows - 1);
                true
            }
            ArrowLeft => {
                self.cursor.cursor_col = self.cursor.cursor_col.saturating_sub(1);
                true
            }
            ArrowRight => {
                self.cursor.cursor_col = (self.cursor.cursor_col + 1).min(COL_COUNT - 1);
                true
            }
            Home => {
                self.cursor.cursor_row = 0;
                true
            }
            End => {
                self.cursor.cursor_row = rows - 1;
                true
            }
            Enter => {
                self.start_edit(self.cursor.cursor_row, self.cursor.cursor_col);
                true
            }
            _ => false,
        }
    }

    // ---- plots data ----

    pub fn hist_bins(&mut self) -> Vec<f64> {
        if self.hist_dirty || self.hist_cache.is_none() {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &v in &self.data.y {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
            let width = ((max - min) / HIST_BINS as f64).max(f64::EPSILON);
            let mut bins = vec![0.0; HIST_BINS];
            for &v in &self.data.y {
                let idx = ((v - min) / width) as usize;
                bins[idx.min(HIST_BINS - 1)] += 1.0;
            }
            self.hist_cache = Some(bins);
            self.hist_dirty = false;
        }
        self.hist_cache.as_ref().unwrap().clone()
    }

    pub fn histogram_edges(&self) -> (f64, f64) {
        // Deterministic edge range matching the binning in hist_bins.
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for &v in &self.data.y {
            if v < min {
                min = v;
            }
            if v > max {
                max = v;
            }
        }
        (min, max)
    }

    // ---- rendering ----

    pub fn ui(&mut self, ctx: &egui::Context) {
        // Drain keyboard events first so the model updates before paint.
        let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());
        for ev in events {
            if let egui::Event::Key { key, pressed, modifiers, .. } = ev {
                self.handle_key(key, pressed, modifiers);
            }
        }

        egui::TopBottomPanel::top("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let stale_label = if self.model_stale { "STALE: model needs refit" } else { "model: up to date" };
                ui.label(stale_label)
                    .on_hover_text("Cell edits mark the fitted model stale until you refit")
                    .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Model status: {stale_label}")));
                ui.add_space(10.0);
                let refit_resp = ui.button("Refit model");
                refit_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Refit the linear model"));
                if refit_resp.clicked() {
                    self.refit_model();
                }
                if let Some(m) = self.model {
                    ui.label(format!("y = {:.3} + {:.3} * x  (n={})", m.intercept, m.slope, m.n))
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!(
                            "Model: y equals {:.3} plus {:.3} times x, n equals {}",
                            m.intercept, m.slope, m.n
                        )));
                } else {
                    ui.label("no model fitted yet").widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "No model fitted"));
                }
                if let Some(err) = &self.error {
                    ui.label(format!("error: {err}")).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Error: {err}")));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("selection: {} rows", self.selected.len()))
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Selected rows: {}", self.selected.len())));
                    ui.label(format!("cursor: r{} c{}", self.cursor.cursor_row, self.cursor.cursor_col))
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Keyboard cursor position"));
                    ui.label(if self.can_undo() { "undo available" } else { "nothing to undo" })
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Undo availability"));
                    ui.label(if self.can_redo() { "redo available" } else { "nothing to redo" })
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Redo availability"));
                });
            });
        });

        egui::SidePanel::left("grid_panel")
            .resizable(true)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.heading("Data grid (100k rows, virtualized)")
                    .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Virtualized data grid"));
                self.render_grid(ui);
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Linked plots")
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Linked plots"));
            self.render_scatter(ui);
            ui.add_space(6.0);
            self.render_histogram(ui);
            ui.add_space(6.0);
            ui.label("Selection = explicit row-ID set. Plots render it; nothing is implicitly excluded.")
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Selection model: explicit row-ID set"));
            if !self.selected.is_empty() {
                let clear_resp = ui.button("Clear selection");
                clear_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear selection"));
                if clear_resp.clicked() {
                    self.clear_selection();
                }
            }
        });
    }


    fn render_grid(&mut self, ui: &mut egui::Ui) {
        // Static header row above the virtualized viewport.
        let header_width = ui.available_width();
        let col_w = header_width / COL_COUNT as f32;
        ui.horizontal(|ui| {
            for col in 0..COL_COUNT {
                ui.allocate_ui(egui::vec2(col_w, 20.0), |ui| {
                    let ty = if Dataset::is_numeric(col) { "f64" } else { "string" };
                    ui.label(format!("{}  {}", Dataset::column_label(col), ty)).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Column {}, type {ty}", Dataset::column_label(col))));
                });
            }
        });
        ui.separator();

        // Settings cloned before the closure so we can mutate afterwards.
        let mut capture = self.editing.clone();
        let selected = self.selected.clone();
        let cursor = self.cursor.clone();
        let _anchor = self.anchor;
        let data = &self.data;
        let mut rendered_rows = 0usize;
        let mut rendered_cells = 0usize;
        let mut click: Option<(usize, bool, bool)> = None; // (row, shift, command/ctrl)

        egui::ScrollArea::vertical().id_salt("grid_area").show_rows(
            ui,
            ROW_HEIGHT,
            data.len(),
            |ui, row_range| {
                for row in row_range {
                    rendered_rows += 1;
                    let is_selected = selected.contains(&(row as u32));
                    let is_cursor = !cursor.in_edit
                        && cursor.cursor_row == row;

                    let mut bg = if is_selected {
                        egui::Color32::from_rgb(40, 70, 110)
                    } else {
                        egui::Color32::from_rgb(28, 28, 32)
                    };
                    if is_cursor {
                        bg = bg.lerp_to_gamma(egui::Color32::from_rgb(120, 120, 60), 0.35);
                    }

                    let row_rect =
                        ui.allocate_space(egui::vec2(ui.available_width(), ROW_HEIGHT)).1;
                    let (resp, painter) = ui.allocate_painter(row_rect.size(), egui::Sense::click());
                    painter.rect_filled(resp.rect, egui::CornerRadius::ZERO, bg);
                    if is_cursor {
                        painter.rect_stroke(
                            resp.rect,
                            egui::CornerRadius::ZERO,
                            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(230, 230, 230)),
                            egui::StrokeKind::Inside,
                        );
                    }

                    let col_width = resp.rect.width() / COL_COUNT as f32;
                    for col in 0..COL_COUNT {
                        rendered_cells += 1;
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(resp.rect.left() + col as f32 * col_width + 4.0, resp.rect.top() + 2.0),
                            egui::vec2(col_width - 8.0, ROW_HEIGHT - 4.0),
                        );
                        let edited_here = capture.as_ref().map(|e| e.row == row && e.col == col).unwrap_or(false);
                        if edited_here {
                            // Render an editable cell.
                            let new_text = ui
                                .scope_builder(egui::UiBuilder::new().max_rect(cell_rect), |cell_ui| {
                                    let mut te_text = capture.as_ref().unwrap().text.clone();
                                    let _resp = egui::TextEdit::singleline(&mut te_text)
                                        .margin(egui::vec2(4.0, 2.0))
                                        .show(cell_ui);
                                    te_text
                                })
                                .inner;
                            // Persist the typed text back into the capture state.
                            if let Some(ed) = capture.as_mut() {
                                ed.text = new_text;
                            }
                        } else {
                            let txt = data.cell_value(row, col);
                            ui.painter().text(
                                egui::pos2(cell_rect.left(), cell_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                txt,
                                egui::FontId::monospace(11.0),
                                egui::Color32::from_gray(225),
                            );
                        }
                    }

                    if resp.clicked() {
                        let shift = ui.ctx().input(|i| i.modifiers.shift);
                        let command = ui.ctx().input(|i| i.modifiers.command);
                        click = Some((row, shift, command));
                    }
                }
            },
        );

        self.frame_stats.rows_rendered = rendered_rows;
        self.frame_stats.cells_rendered = rendered_cells;

        // Apply selection clicks outside the closure. If an edit is in
        // progress and the user clicked somewhere else, commit it first.
        if let Some((row, shift, command)) = click {
            if self.editing.is_some() {
                if let Err(e) = self.commit_edit() {
                    self.error = Some(e);
                }
                capture = None;
            }
            if command {
                self.toggle_row(row as u32);
            } else if shift {
                let a = self.anchor.unwrap_or(row as u32);
                self.range_select(a, row as u32);
            } else {
                self.select_only(row as u32);
            }
        }

        self.editing = capture;
    }

    fn render_scatter(&mut self, ui: &mut egui::Ui) {
        let all_points: Vec<[f64; 2]> = (0..self.data.len())
            .map(|i| [self.data.x[i], self.data.y[i]])
            .collect();
        let selected_pts: Vec<[f64; 2]> = self
            .selected
            .iter()
            .filter(|&&r| (r as usize) < self.data.len())
            .map(|&r| [self.data.x[r as usize], self.data.y[r as usize]])
            .collect();
        self.frame_stats.selected_points_rendered = selected_pts.len();

        egui_plot::Plot::new("scatter_plot")
            .height(210.0)
            .show(ui, |plot_ui| {
                if !all_points.is_empty() {
                    plot_ui.points(
                        egui_plot::Points::new(all_points)
                            .name("all rows")
                            .radius(1.0_f32)
                            .color(egui::Color32::from_gray(90)),
                    );
                }
                if !selected_pts.is_empty() {
                    plot_ui.points(
                        egui_plot::Points::new(selected_pts)
                            .name("selected")
                            .radius(3.0_f32)
                            .color(egui::Color32::from_rgb(240, 180, 60)),
                    );
                }
            });
    }

    fn render_histogram(&mut self, ui: &mut egui::Ui) {
        let bins = self.hist_bins();
        let (hmin, hmax) = self.histogram_edges();
        let width = if bins.is_empty() { 1.0 } else { (hmax - hmin) / bins.len() as f64 };
        let bars: Vec<egui_plot::Bar> = bins
            .iter()
            .enumerate()
            .map(|(i, &count)| {
                let argument = hmin + (i as f64 + 0.5) * width;
                egui_plot::Bar::new(argument, count).width(width * 0.9)
            })
            .collect();
        egui_plot::Plot::new("hist_plot")
            .height(150.0)
            .show(ui, |plot_ui| {
                plot_ui.bar_chart(
                    egui_plot::BarChart::new(bars)
                        .name("y histogram")
                        .color(egui::Color32::from_rgb(90, 140, 200)),
                );
            });
    }
}

// ---- headless driving ----

/// One headless frame on a fresh [`egui::Context`] is not needed; callers
/// reuse the context to persist scroll/edit state across frames.
pub fn headless_frame(ctx: &egui::Context, app: &mut App, screen: egui::Vec2, tick: f64) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| app.ui(ctx));
}

/// One headless frame with a list of input events (e.g. keyboard presses).
pub fn headless_frame_with_events(
    ctx: &egui::Context,
    app: &mut App,
    screen: egui::Vec2,
    tick: f64,
    events: Vec<egui::Event>,
) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        events,
        modifiers: egui::Modifiers::default(),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| app.ui(ctx));
}

/// Build a synthetic `Event::Key` for injection.
pub fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

/// Build a synthetic `Event::Key` with modifiers.
pub fn key_event_with_modifiers(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Run `frame_count` headless frames (after `warmup` warmup frames) and
/// return per-frame latency in milliseconds.
pub fn measure_latency(app: &mut App, frame_count: usize, warmup: usize) -> Vec<f64> {
    let ctx = egui::Context::default();
    let screen = egui::vec2(1280.0, 800.0);
    let mut latencies = Vec::with_capacity(frame_count);
    for i in 0..(warmup + frame_count) {
        let before = std::time::Instant::now();
        headless_frame(&ctx, app, screen, i as f64 / 60.0);
        let ms = before.elapsed().as_secs_f64() * 1000.0;
        if i >= warmup {
            latencies.push(ms);
        }
    }
    latencies
}

#[derive(Serialize, Debug)]
pub struct LatencyStats {
    pub label: String,
    pub frames: usize,
    pub warmup: usize,
    pub min_ms: f64,
    pub max_ms: f64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub latencies_ms: Vec<f64>,
    pub screen_size: [f32; 2],
    pub target_os: &'static str,
    pub target_arch: &'static str,
    pub crate_version: &'static str,
    pub egui_version: &'static str,
    pub note: &'static str,
}

pub fn summarize_latencies(latencies: &[f64], warmup: usize) -> LatencyStats {
    let mut sorted = latencies.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = sorted.len();
    let percentile = |p: f64| -> f64 {
        if n == 0 {
            return 0.0;
        }
        let idx = ((p / 100.0) * (n - 1) as f64).ceil() as usize;
        sorted[idx.min(n - 1)]
    };
    let mean = latencies.iter().sum::<f64>() / n.max(1) as f64;
    LatencyStats {
        label: "headless CPU / nonrepresentative of GPU wgpu frame pacing".to_string(),
        frames: n,
        warmup,
        min_ms: sorted.first().copied().unwrap_or(0.0),
        max_ms: sorted.last().copied().unwrap_or(0.0),
        mean_ms: mean,
        p50_ms: percentile(50.0),
        p95_ms: percentile(95.0),
        p99_ms: percentile(99.0),
        latencies_ms: latencies.to_vec(),
        screen_size: [1280.0, 800.0],
        target_os: std::env::consts::OS,
        target_arch: std::env::consts::ARCH,
        crate_version: env!("CARGO_PKG_VERSION"),
        egui_version: "0.31",
        note: "Measured in a headless sandbox with no GPU/wgpu; numbers do NOT represent GPU wgpu frame pacing on target hardware.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ols_fit_recovers_slope_approximately() {
        let data = Dataset::synthetic(2000);
        let m = Model::fit_line(&data);
        // Ground truth slope is 1.7; with noise, expect within a few percent.
        assert!((m.slope - 1.7).abs() < 0.2, "slope {}", m.slope);
    }

    #[test]
    fn set_cell_validates_numeric() {
        let mut data = Dataset::synthetic(10);
        assert!(data.set_cell(0, 0, "not-a-number").is_err());
        assert!(data.set_cell(0, 0, "3.5").is_ok());
        assert_eq!(data.x[0], 3.5);
    }

    #[test]
    fn empty_string_cell_rejected() {
        let mut data = Dataset::synthetic(10);
        assert!(data.set_cell(0, 4, "").is_err());
    }

    #[test]
    fn undo_redo_restores_and_reevaluates() {
        let mut app = App::new(100);
        app.refit_model();
        let before = app.data.x[0];
        app.start_edit(0, 0);
        if let Some(e) = app.editing.as_mut() {
            e.text = "42.0".to_string();
        }
        app.commit_edit().unwrap();
        assert!(app.model_stale);
        assert!((app.data.x[0] - 42.0).abs() < 1e-12);
        assert!(app.undo());
        assert!((app.data.x[0] - before).abs() < 1e-12);
        assert!(app.redo());
        assert!((app.data.x[0] - 42.0).abs() < 1e-12);
    }
}
