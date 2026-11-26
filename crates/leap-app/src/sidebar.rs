//! Clean-room 3-pane Data Table sidebar (ADR-0006).
//!
//! Three stacked panes:
//! * **Table** — dataset name, version, row/col counts, editable table note.
//! * **Columns** — one row per column with a clean-room modeling-type glyph
//!   (Continuous / Ordinal / Nominal) and units; clicking a column row cycles
//!   its modeling type.
//! * **Rows** — live counts (Total / Selected / Excluded / Hidden / Labeled)
//!   plus quick-action buttons emitting typed [`SidebarAction`] events.
//!
//! Selection and exclusion are non-coupled by ADR-0006, with one strict
//! invariant enforced everywhere: a row is never both `selected` and
//! `excluded`. `Exclude Selected` therefore un-selects and excludes rows in
//! one step; `Invert Selection` never selects an excluded row.

use leap_core::{ColumnMeta, ModelingType, RowStateFlags};

/// Typed events emitted by the sidebar. Dispatched by the caller; the sidebar
/// itself only records them so tests can assert them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarAction {
    /// Table note text changed (keystroke commit or final save).
    NoteChanged(String),
    /// A column's modeling type was cycled by a click.
    ModelingTypeCycled {
        column: usize,
        old: ModelingType,
        new: ModelingType,
    },
    ClearSelection,
    InvertSelection,
    ExcludeSelected,
    ClearExclusions,
    RunScript(String),
    HideSelected,
    UnhideAll,
    LabelSelected,
    ClearLabels,
}

/// Live row-state counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowCounts {
    pub total: usize,
    pub selected: usize,
    pub excluded: usize,
    pub hidden: usize,
    pub labeled: usize,
}

/// Modeling-type glyphs (clean-room; ASCII/font-safe, never copied proprietary marks).
pub fn glyph_for(t: ModelingType) -> &'static str {
    match t {
        ModelingType::Continuous => "[C]",
        ModelingType::Ordinal => "[O]",
        ModelingType::Nominal => "[N]",
    }
}

/// Paint a crisp 12x12 vector modeling-type badge via `ui.painter()`.
/// Continuous = teal ramp/triangle; Ordinal = amber 3-step bars;
/// Nominal = violet 3 distinct categorical bars/dots.
pub fn paint_modeling_badge(ui: &mut egui::Ui, ty: ModelingType) {
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    let painter = ui.painter();
    let dark = ui.visuals().dark_mode;
    let fill = match ty {
        ModelingType::Continuous => {
            if dark { egui::Color32::from_rgb(64, 200, 190) } else { egui::Color32::from_rgb(0, 120, 112) }
        }
        ModelingType::Ordinal => {
            if dark { egui::Color32::from_rgb(255, 190, 80) } else { egui::Color32::from_rgb(150, 95, 10) }
        }
        ModelingType::Nominal => {
            if dark { egui::Color32::from_rgb(205, 150, 255) } else { egui::Color32::from_rgb(95, 40, 160) }
        }
    };
    let r = rect;
    match ty {
        ModelingType::Continuous => {
            // Teal ramp: three ascending steps plus a triangle silhouette.
            let steps = [0.45f32, 0.7, 1.0];
            for (i, h) in steps.iter().enumerate() {
                let w = r.width() / 3.0;
                let x = r.left() + i as f32 * w;
                let bar_h = r.height() * h;
                painter.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x, r.bottom() - bar_h), egui::vec2(w - 1.0, bar_h)),
                    1.0,
                    fill,
                );
            }
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(r.left(), r.bottom()),
                    egui::pos2(r.right(), r.bottom()),
                    egui::pos2(r.right(), r.top()),
                ],
                fill.linear_multiply(0.4),
                egui::Stroke::NONE,
            ));
        }
        ModelingType::Ordinal => {
            // Amber 3-step bars, increasing height.
            let steps = [0.35f32, 0.65, 1.0];
            for (i, h) in steps.iter().enumerate() {
                let w = r.width() / 3.0;
                let x = r.left() + i as f32 * w + 0.5;
                let bar_h = r.height() * h;
                painter.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x, r.bottom() - bar_h), egui::vec2(w - 1.5, bar_h)),
                    1.0,
                    fill,
                );
            }
        }
        ModelingType::Nominal => {
            // Violet 3 distinct categorical marks (dot, ring, small square).
            let cy = r.center().y;
            let spacing = r.width() / 3.0;
            for i in 0..3 {
                let cx = r.left() + spacing * (i as f32 + 0.5);
                match i {
                    0 => painter.circle_filled(egui::pos2(cx, cy), 2.6, fill),
                    1 => painter.circle_stroke(egui::pos2(cx, cy), 2.6, egui::Stroke::new(1.6f32, fill)),
                    _ => painter.rect_filled(
                        egui::Rect::from_center_size(egui::pos2(cx, cy), egui::vec2(4.6, 4.6)),
                        1.0,
                        fill,
                    ),
                };
            }
        }
    }
}

/// A row may only keep its selection while it is not excluded; this folds the
/// strict `selected`/`excluded` invariant into one expression.
fn selectable(f: &RowStateFlags) -> bool {
    f.is_selected() && !f.is_excluded()
}

/// Cycle order used by the click-to-cycle interaction.
pub fn next_type(t: ModelingType) -> ModelingType {
    match t {
        ModelingType::Continuous => ModelingType::Ordinal,
        ModelingType::Ordinal => ModelingType::Nominal,
        ModelingType::Nominal => ModelingType::Continuous,
    }
}

/// A table script entry (clean-room; payload stays as opaque JSON).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TableScript {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub payload_json: String,
}

/// Clean-room 3-pane sidebar state + renderer.
#[derive(Debug, Clone, Default)]
pub struct Sidebar {
    pub dataset_name: String,
    pub version: u64,
    pub columns: Vec<ColumnMeta>,
    pub note: String,
    flags: Vec<RowStateFlags>,
    pending_actions: Vec<SidebarAction>,
    pub scripts: Vec<TableScript>,
    /// Screen rects of the script `Run` buttons from the most recent frame.
    /// Exposed so headless interaction tests can drive the real widget path.
    pub last_script_run_rects: Vec<egui::Rect>,
}

impl Sidebar {
    pub fn new(dataset_name: impl Into<String>, version: u64, columns: Vec<ColumnMeta>, row_count: usize) -> Self {
        Self {
            dataset_name: dataset_name.into(),
            version,
            columns,
            note: String::new(),
            flags: vec![RowStateFlags::default(); row_count],
            pending_actions: Vec::new(),
            scripts: Vec::new(),
            last_script_run_rects: Vec::new(),
        }
    }

    pub fn with_flags(mut self, flags: Vec<RowStateFlags>) -> Self {
        self.flags = flags;
        self
    }

    pub fn flags(&self) -> &[RowStateFlags] {
        &self.flags
    }

    pub fn actions(&self) -> &[SidebarAction] {
        &self.pending_actions
    }

    pub fn take_actions(&mut self) -> Vec<SidebarAction> {
        std::mem::take(&mut self.pending_actions)
    }

    pub fn set_scripts(&mut self, scripts: Vec<TableScript>) {
        self.scripts = scripts;
    }

    pub fn add_script(&mut self, script: TableScript) {
        self.scripts.push(script);
    }

    pub fn set_flags(&mut self, flags: Vec<RowStateFlags>) {
        self.flags = flags;
    }

    /// Hide rows currently selected (invariant preserved).
    ///
    /// The selection flag is forwarded as `selected && !excluded` so a row can
    /// never end up both selected and excluded, whatever the incoming state.
    pub fn hide_selected(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            if f.is_selected() {
                self.flags[i] = self.make_flags(&f, selectable(&f), f.is_excluded(), true, f.is_labeled());
            }
        }
        self.emit(SidebarAction::HideSelected);
    }

    /// Clear the hidden flag on every row, normalizing the selection flag so
    /// an excluded row never remains selected.
    pub fn unhide_all(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            self.flags[i] = self.make_flags(&f, selectable(&f), f.is_excluded(), false, f.is_labeled());
        }
        self.emit(SidebarAction::UnhideAll);
    }

    /// Label rows currently selected (invariant preserved, see
    /// [`Sidebar::hide_selected`]).
    pub fn label_selected(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            if f.is_selected() {
                self.flags[i] = self.make_flags(&f, selectable(&f), f.is_excluded(), f.is_hidden(), true);
            }
        }
        self.emit(SidebarAction::LabelSelected);
    }

    /// Clear the labeled flag on every row, normalizing the selection flag so
    /// an excluded row never remains selected.
    pub fn clear_labels(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            self.flags[i] = self.make_flags(&f, selectable(&f), f.is_excluded(), f.is_hidden(), false);
        }
        self.emit(SidebarAction::ClearLabels);
    }

    fn emit(&mut self, action: SidebarAction) {
        self.pending_actions.push(action);
    }

    // ── panes ─────────────────────────────────────────────────────────────

    pub fn counts(&self) -> RowCounts {
        let mut c = RowCounts { total: self.flags.len(), ..Default::default() };
        for f in &self.flags {
            if f.is_selected() {
                c.selected += 1;
            }
            if f.is_excluded() {
                c.excluded += 1;
            }
            if f.is_hidden() {
                c.hidden += 1;
            }
            if f.is_labeled() {
                c.labeled += 1;
            }
        }
        c
    }

    /// Cycle a column's modeling type one step. Returns the typed action.
    pub fn cycle_column(&mut self, column: usize) -> Option<SidebarAction> {
        let col = self.columns.get_mut(column)?;
        let old = col.modeling_type;
        let new = next_type(old);
        col.modeling_type = new;
        let action = SidebarAction::ModelingTypeCycled { column, old, new };
        self.emit(action.clone());
        Some(action)
    }

    pub fn set_note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if note != self.note {
            self.note = note.clone();
            self.emit(SidebarAction::NoteChanged(note));
        }
    }

    pub fn clear_selection(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            self.flags[i] = self.make_flags(&f, false, f.is_excluded(), f.is_hidden(), f.is_labeled());
        }
        self.emit(SidebarAction::ClearSelection);
    }

    /// Invert the selection flag. Excluded rows are left alone (they must
    /// never be selected — strict invariant).
    pub fn invert_selection(&mut self) {
        for i in 0..self.flags.len() {
            if self.flags[i].is_excluded() {
                continue;
            }
            let old = self.flags[i].is_selected();
            self.flags[i] = self.make_flags(
                &self.flags[i],
                !old,
                false,
                self.flags[i].is_hidden(),
                self.flags[i].is_labeled(),
            );
        }
        self.emit(SidebarAction::InvertSelection);
    }

    /// Exclude every selected row; those rows are un-selected in the same
    /// step (selected rows can never be excluded).
    pub fn exclude_selected(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            if f.is_selected() {
                let (color, marker) = self.flags_meta(&f);
                self.flags[i] = RowStateFlags::new(false, true, f.is_hidden(), f.is_labeled(), color, marker)
                    .unwrap_or_else(|_| RowStateFlags::default());
            }
        }
        self.emit(SidebarAction::ExcludeSelected);
    }

    pub fn clear_exclusions(&mut self) {
        for i in 0..self.flags.len() {
            let f = self.flags[i].clone();
            if f.is_excluded() {
                let (color, marker) = self.flags_meta(&f);
                self.flags[i] = RowStateFlags::new(f.is_selected(), false, f.is_hidden(), f.is_labeled(), color, marker)
                    .unwrap_or_else(|_| RowStateFlags::default());
            }
        }
        self.emit(SidebarAction::ClearExclusions);
    }

    /// Build flags preserving color/marker while flipping selected/excluded.
    fn make_flags(
        &self,
        old: &RowStateFlags,
        selected: bool,
        excluded: bool,
        hidden: bool,
        labeled: bool,
    ) -> RowStateFlags {
        let (color, marker) = self.flags_meta(old);
        RowStateFlags::new(selected, excluded, hidden, labeled, color, marker)
            .unwrap_or_else(|_| RowStateFlags::default())
    }

    fn flags_meta(&self, f: &RowStateFlags) -> (Option<[u8; 3]>, Option<u8>) {
        (f.color(), f.marker())
    }

    // ── rendering ─────────────────────────────────────────────────────────

    /// Render the three panes inside the current egui frame. Emits typed
    /// actions into the pending queue; drain with [`Sidebar::take_actions`].
    pub fn render_panes(&mut self, ctx: &egui::Context) {
        let screen_w = ctx.screen_rect().width().max(640.0);
        let default_w = (screen_w * 0.22).clamp(170.0, 250.0);
        let max_w = (screen_w * 0.30).max(190.0);
        let mut script_run_rects: Vec<egui::Rect> = Vec::new();
        egui::SidePanel::left("sidebar_3_pane")
            .resizable(true)
            .default_width(default_w)
            .min_width(150.0)
            .max_width(max_w)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("sidebar_3_pane_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                ui.vertical(|ui| {
                    // ── Table pane ──────────────────────────────────────────
                    ui.heading("Table");
                    ui.horizontal(|ui| {
                        ui.strong(&self.dataset_name);
                        ui.weak(format!("v{}", self.version));
                    });
                    let counts = self.counts();
                    ui.weak(format!(
                        "{} rows · {} cols",
                        counts.total,
                        self.columns.len()
                    ));
                    ui.label("Note");
                    let mut note = self.note.clone();
                    let resp = ui.add(
                        egui::TextEdit::multiline(&mut note)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                    if resp.changed() {
                        self.set_note(note);
                    }
                    if !self.scripts.is_empty() {
                        ui.separator();
                        ui.heading("Scripts");
                        for idx in 0..self.scripts.len() {
                            let script = self.scripts[idx].clone();
                            let mut ran = false;
                            ui.horizontal(|ui| {
                                ui.weak(format!("[{}]", script.kind));
                                ui.label(&script.label);
                                let run_resp = ui.small_button("Run");
                                script_run_rects.push(run_resp.rect);
                                if run_resp.clicked() {
                                    ran = true;
                                }
                            });
                            if ran {
                                self.emit(SidebarAction::RunScript(script.id.clone()));
                            }
                        }
                    }
                    ui.separator();

                    // ── Columns pane ─────────────────────────────────────────
                    ui.heading("Columns");
                    ui.weak("click a column to cycle its modeling type");
                    for idx in 0..self.columns.len() {
                        let col = &self.columns[idx];
                        let glyph = glyph_for(col.modeling_type);
                        let units = col.units.as_deref().unwrap_or("—");
                        let type_label = format!("{:?}", col.modeling_type);
                        let btn_label = format!("{glyph}  {}  ·  {type_label}  ·  {units}", col.name);
                        let modeling_type = col.modeling_type;
                        let mut clicked = false;
                        ui.horizontal(|ui| {
                            paint_modeling_badge(ui, modeling_type);
                            if ui.add(
                                egui::Button::new(btn_label).frame(false).min_size(egui::vec2(0.0, 20.0)),
                            ).clicked() {
                                clicked = true;
                            }
                        });
                        if clicked {
                            self.cycle_column(idx);
                        }
                    }
                    ui.separator();

                    // ── Rows pane ────────────────────────────────────────────
                    ui.heading("Rows");
                    ui.label(format!("Total    {}", counts.total));
                    ui.label(format!("Selected {}", counts.selected));
                    ui.label(format!("Excluded {}", counts.excluded));
                    ui.label(format!("Hidden   {}", counts.hidden));
                    ui.label(format!("Labeled  {}", counts.labeled));
                    ui.separator();
                    if ui.button("Clear Selection").clicked() {
                        self.clear_selection();
                    }
                    if ui.button("Invert Selection").clicked() {
                        self.invert_selection();
                    }
                    if ui.button("Exclude Selected").clicked() {
                        self.exclude_selected();
                    }
                    if ui.button("Clear Exclusions").clicked() {
                        self.clear_exclusions();
                    }
                    let buttons: [(&str, &str); 4] = [
                        ("Hide Selected", "hide"),
                        ("Unhide All", "unhide"),
                        ("Label Selected", "label"),
                        ("Clear Labels", "clear_labels"),
                    ];
                    let mut clicked: Option<&str> = None;
                    ui.horizontal_wrapped(|ui| {
                        for (label, key) in buttons {
                            if ui.button(label).clicked() {
                                clicked = Some(key);
                            }
                        }
                    });
                    match clicked {
                        Some("hide") => self.hide_selected(),
                        Some("unhide") => self.unhide_all(),
                        Some("label") => self.label_selected(),
                        Some("clear_labels") => self.clear_labels(),
                        _ => {}
                    }
                });
                });
            });
        self.last_script_run_rects = script_run_rects;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::ModelingType as MT;

    fn sample_columns() -> Vec<ColumnMeta> {
        vec![
            ColumnMeta { name: "x".into(), modeling_type: MT::Continuous, units: leap_core::Units::new("mm"), nullable: false },
            ColumnMeta { name: "grp".into(), modeling_type: MT::Nominal, units: leap_core::Units::none(), nullable: true },
        ]
    }

    fn sample_sidebar(row_count: usize) -> Sidebar {
        Sidebar::new("sample-dataset", 1, sample_columns(), row_count)
    }

    fn headless_frame(ctx: &egui::Context, sidebar: &mut Sidebar) {
        let _ = headless_frame_with_events(ctx, sidebar, 0.0, Vec::new());
    }

    fn headless_frame_with_events(
        ctx: &egui::Context,
        sidebar: &mut Sidebar,
        tick: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            time: Some(tick),
            events,
            ..Default::default()
        };
        ctx.run(raw, |ctx| sidebar.render_panes(ctx))
    }

    fn pointer_click_events(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        let mut events = Vec::new();
        if pressed {
            events.push(egui::Event::PointerMoved(pos));
        }
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
        events
    }

    #[test]
    fn headless_render_shows_three_panes_without_panic() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(4);
        sidebar.set_note("hello");
        headless_frame(&ctx, &mut sidebar);
        assert!(!sidebar.dataset_name.is_empty());
        assert_eq!(sidebar.counts().total, 4);
        assert_eq!(sidebar.columns.len(), 2);
    }

    #[test]
    fn cycle_column_emits_typed_action_and_preserves_glyph_cycle() {
        let mut sidebar = sample_sidebar(1);
        let action = sidebar.cycle_column(0).unwrap();
        assert_eq!(
            action,
            SidebarAction::ModelingTypeCycled { column: 0, old: MT::Continuous, new: MT::Ordinal }
        );
        assert_eq!(sidebar.columns[0].modeling_type, MT::Ordinal);
        assert_eq!(sidebar.take_actions(), vec![action]);
        headless_frame_no_panic(&mut sidebar);
    }

    fn headless_frame_no_panic(sidebar: &mut Sidebar) {
        let ctx = egui::Context::default();
        headless_frame(&ctx, sidebar);
    }

    #[test]
    fn exclude_selected_unselects_and_excludes() {
        let mut sidebar = sample_sidebar(3);
        // Select rows 0 and 2.
        for i in [0, 2] {
            sidebar.flags[i] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        }
        sidebar.exclude_selected();
        let counts = sidebar.counts();
        assert_eq!(counts.selected, 0);
        assert_eq!(counts.excluded, 2);
        assert_eq!(
            sidebar.take_actions(),
            vec![SidebarAction::ExcludeSelected]
        );
        // invariant: no row is selected && excluded
        for f in sidebar.flags() {
            assert!(!(f.is_selected() && f.is_excluded()));
        }
    }

    #[test]
    fn invert_selection_never_selects_excluded_rows() {
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, true, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(false, true, false, false, None, None).unwrap();
        sidebar.invert_selection();
        // row 0: selected -> deselected
        assert!(!sidebar.flags[0].is_selected());
        // row 1: excluded, never selected
        assert!(sidebar.flags[1].is_excluded());
        assert!(!sidebar.flags[1].is_selected());
        // row 2: not selected -> selected
        assert!(sidebar.flags[2].is_selected());
        assert!(!sidebar.flags[2].is_excluded());
    }

    #[test]
    fn clear_exclusions_clears_exclusions_only() {
        let mut sidebar = sample_sidebar(2);
        sidebar.flags[0] = RowStateFlags::new(false, true, false, false, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        sidebar.clear_exclusions();
        assert!(!sidebar.flags[0].is_excluded());
        assert!(sidebar.flags[1].is_selected());
        assert_eq!(sidebar.counts().excluded, 0);
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::ClearExclusions]);
    }

    #[test]
    fn clear_selection_clears_selected_and_emits_action() {
        let mut sidebar = sample_sidebar(2);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        sidebar.clear_selection();
        assert_eq!(sidebar.counts().selected, 0);
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::ClearSelection]);
    }

    #[test]
    fn counts_reflect_flags() {
        let mut sidebar = sample_sidebar(4);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, true, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(false, true, true, false, None, None).unwrap();
        let counts = sidebar.counts();
        assert_eq!(counts.total, 4);
        assert_eq!(counts.selected, 1);
        assert_eq!(counts.excluded, 1);
        assert_eq!(counts.hidden, 1);
        assert_eq!(counts.labeled, 1);
    }

    #[test]
    fn note_change_emits_typed_action() {
        let mut sidebar = sample_sidebar(1);
        sidebar.set_note("hello");
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::NoteChanged("hello".into())]);
        sidebar.set_note("hello"); // unchanged: no action
        assert!(sidebar.take_actions().is_empty());
    }

    fn sample_script(id: &str) -> TableScript {
        TableScript {
            id: id.into(),
            label: format!("script-{id}"),
            kind: "transform".into(),
            payload_json: "{}".into(),
        }
    }

    #[test]
    fn set_and_add_scripts_exposes_script_metadata() {
        let mut sidebar = sample_sidebar(1);
        assert!(sidebar.scripts.is_empty());
        sidebar.set_scripts(vec![sample_script("a"), sample_script("b")]);
        assert_eq!(sidebar.scripts.len(), 2);
        sidebar.add_script(sample_script("c"));
        assert_eq!(sidebar.scripts.len(), 3);
        assert_eq!(sidebar.scripts[0].kind, "transform");
        assert_eq!(sidebar.scripts[2].id, "c");
    }

    #[test]
    fn run_script_button_click_emits_run_script_via_widget_path() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(2);
        sidebar.set_scripts(vec![sample_script("a"), sample_script("b")]);

        // First frame lays out the panes and records the real Run button rects.
        headless_frame_with_events(&ctx, &mut sidebar, 0.0, Vec::new());
        assert_eq!(sidebar.last_script_run_rects.len(), 2);
        let center = sidebar.last_script_run_rects[1].center();

        // Press on the second script's Run button, then release on it.
        headless_frame_with_events(&ctx, &mut sidebar, 0.1, pointer_click_events(center, true));
        assert!(
            sidebar.actions().is_empty(),
            "click must be emitted on release, not press"
        );
        headless_frame_with_events(&ctx, &mut sidebar, 0.2, pointer_click_events(center, false));

        assert_eq!(
            sidebar.take_actions(),
            vec![SidebarAction::RunScript("b".into())],
            "the clicked Run button must emit the script id"
        );
    }

    #[test]
    fn scripts_render_in_table_pane_without_panic() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(2);
        sidebar.add_script(sample_script("g"));
        headless_frame(&ctx, &mut sidebar);
        assert!(!sidebar.scripts.is_empty());
        assert_eq!(sidebar.last_script_run_rects.len(), 1);
        assert!(sidebar.last_script_run_rects[0].width() > 0.0);
    }

    fn collect_painted_shapes(shape: &egui::Shape, circles: &mut usize, rects: &mut usize, paths: &mut usize) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_painted_shapes(s, circles, rects, paths);
                }
            }
            egui::Shape::Circle(_) => *circles += 1,
            egui::Shape::Rect(_) => *rects += 1,
            egui::Shape::Path(_) => *paths += 1,
            _ => {}
        }
    }

    #[test]
    fn modeling_badge_paints_vector_shapes_for_each_type() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(320.0, 200.0),
            )),
            time: Some(0.0),
            ..Default::default()
        };
        let output = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for ty in [MT::Continuous, MT::Ordinal, MT::Nominal] {
                    paint_modeling_badge(ui, ty);
                }
            });
        });
        let mut circles = 0usize;
        let mut rects = 0usize;
        let mut paths = 0usize;
        for clipped in &output.shapes {
            collect_painted_shapes(&clipped.shape, &mut circles, &mut rects, &mut paths);
        }
        assert!(rects >= 7, "expected bar/step rectangles for all badges, got {rects}");
        assert!(circles >= 2, "expected nominal dot/ring circles, got {circles}");
        assert!(paths >= 1, "expected the continuous ramp path, got {paths}");
    }

    #[test]
    fn set_flags_replaces_flags() {
        let mut sidebar = sample_sidebar(3);
        let flags = vec![
            RowStateFlags::new(true, false, false, false, None, None).unwrap(),
            RowStateFlags::new(false, false, true, true, None, None).unwrap(),
            RowStateFlags::new(false, true, false, false, None, None).unwrap(),
        ];
        sidebar.set_flags(flags);
        assert_eq!(sidebar.counts().selected, 1);
        assert_eq!(sidebar.counts().hidden, 1);
        assert_eq!(sidebar.counts().labeled, 1);
        assert_eq!(sidebar.counts().excluded, 1);
    }

    #[test]
    fn hide_selected_hides_only_selected_rows() {
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(false, false, false, false, None, None).unwrap();
        sidebar.flags[2] = RowStateFlags::new(true, false, false, true, None, None).unwrap();
        sidebar.hide_selected();
        assert!(sidebar.flags[0].is_hidden() && sidebar.flags[0].is_selected());
        assert!(!sidebar.flags[1].is_hidden());
        assert!(sidebar.flags[2].is_hidden() && sidebar.flags[2].is_labeled());
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::HideSelected]);
        for f in sidebar.flags() {
            assert!(!(f.is_selected() && f.is_excluded()));
        }
    }

    #[test]
    fn unhide_all_clears_hidden_flag() {
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(false, false, true, false, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(true, false, true, false, None, None).unwrap();
        sidebar.unhide_all();
        for f in sidebar.flags() {
            assert!(!f.is_hidden());
        }
        assert!(sidebar.flags[1].is_selected());
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::UnhideAll]);
    }

    #[test]
    fn label_selected_labels_only_selected_rows() {
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        sidebar.flags[2] = RowStateFlags::new(false, false, false, false, None, None).unwrap();
        sidebar.label_selected();
        assert!(sidebar.flags[0].is_labeled());
        assert!(!sidebar.flags[2].is_labeled());
        assert_eq!(sidebar.counts().labeled, 1);
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::LabelSelected]);
    }

    #[test]
    fn clear_labels_clears_labeled_flag() {
        let mut sidebar = sample_sidebar(2);
        sidebar.flags[0] = RowStateFlags::new(false, false, false, true, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(true, false, false, true, None, None).unwrap();
        sidebar.clear_labels();
        for f in sidebar.flags() {
            assert!(!f.is_labeled());
        }
        assert!(sidebar.flags[1].is_selected());
        assert_eq!(sidebar.take_actions(), vec![SidebarAction::ClearLabels]);
    }

    #[test]
    fn badge_paint_does_not_panic_in_both_themes() {
        let ctx = egui::Context::default();
        for dark in [false, true] {
            let mut sidebar = sample_sidebar(1);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0))),
                time: Some(0.0),
                ..Default::default()
            };
            let visuals = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            let _ = ctx.run(raw, |ctx| {
                ctx.set_visuals(visuals.clone());
                sidebar.render_panes(ctx);
            });
        }
    }

    #[test]
    fn row_state_actions_preserve_selected_excluded_invariant() {
        // All four row-state actions must normalize flags that enter through
        // set_flags, leaving no row both selected and excluded.
        let flags = || {
            vec![
                RowStateFlags::new(true, false, false, false, None, None).unwrap(),
                RowStateFlags::new(false, true, false, false, None, None).unwrap(),
                RowStateFlags::new(false, false, true, true, None, None).unwrap(),
            ]
        };
        for action in 0..4 {
            let mut sidebar = sample_sidebar(3);
            sidebar.set_flags(flags());
            match action {
                0 => sidebar.hide_selected(),
                1 => sidebar.unhide_all(),
                2 => sidebar.label_selected(),
                _ => sidebar.clear_labels(),
            }
            for f in sidebar.flags() {
                assert!(
                    !(f.is_selected() && f.is_excluded()),
                    "action {action} left a row selected and excluded"
                );
            }
        }
    }

    #[test]
    fn unhide_all_and_clear_labels_keep_selection_without_hidden_or_labeled() {
        let mut sidebar = sample_sidebar(2);
        sidebar.set_flags(vec![
            RowStateFlags::new(true, false, false, false, None, None).unwrap(),
            RowStateFlags::new(false, false, true, true, None, None).unwrap(),
        ]);
        sidebar.unhide_all();
        assert!(!sidebar.flags[1].is_hidden());
        assert!(sidebar.flags[0].is_selected());
        sidebar.clear_labels();
        for f in sidebar.flags() {
            assert!(!f.is_labeled());
            assert!(!(f.is_selected() && f.is_excluded()));
        }
        assert!(sidebar.flags[0].is_selected());
    }

    #[test]
    fn hide_selected_preserves_invariant_with_excluded_rows() {
        let mut sidebar = sample_sidebar(4);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(false, true, false, false, None, None).unwrap();
        sidebar.flags[2] = RowStateFlags::new(false, true, false, true, None, None).unwrap();
        sidebar.hide_selected();
        sidebar.label_selected();
        for f in sidebar.flags() {
            assert!(
                !(f.is_selected() && f.is_excluded()),
                "no row may be selected and excluded"
            );
        }
        // Excluded rows stay excluded and unselected while picking up the
        // hide/label request only where it applies.
        assert!(sidebar.flags[1].is_excluded() && !sidebar.flags[1].is_selected());
        assert!(!sidebar.flags[1].is_hidden(), "hide targets selected rows only");
        assert!(!sidebar.flags[1].is_labeled());
        assert!(sidebar.flags[2].is_labeled());
        // The originally selected row keeps its selection, hidden and labeled.
        assert!(sidebar.flags[0].is_selected());
        assert!(sidebar.flags[0].is_hidden());
        assert!(sidebar.flags[0].is_labeled());
    }

    #[test]
    fn table_script_serde_roundtrip() {
        let script = sample_script("r");
        let json = serde_json::to_string(&script).expect("serialize");
        let back: TableScript = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, script);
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
                    if text.galley.text() == needle {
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

    fn click_painted_label(
        ctx: &egui::Context,
        sidebar: &mut Sidebar,
        label: &str,
        tick: f64,
    ) -> egui::FullOutput {
        let out = headless_frame_with_events(ctx, sidebar, tick, Vec::new());
        let center = painted_text_center(&out, label)
            .unwrap_or_else(|| panic!("label {label:?} was not painted by the Rows pane"));
        headless_frame_with_events(ctx, sidebar, tick + 0.1, pointer_click_events(center, true));
        headless_frame_with_events(ctx, sidebar, tick + 0.2, pointer_click_events(center, false))
    }

    #[test]
    fn rows_pane_label_button_emits_action_via_widget_path() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[1] = RowStateFlags::new(true, false, false, false, None, None).unwrap();
        click_painted_label(&ctx, &mut sidebar, "Label Selected", 0.0);
        assert!(
            sidebar.actions().contains(&SidebarAction::LabelSelected),
            "clicking Label Selected must emit the typed action, got {:?}",
            sidebar.actions()
        );
        assert!(sidebar.flags[1].is_labeled());
    }

    #[test]
    fn rows_pane_hide_and_clear_labels_buttons_emit_actions_via_widget_path() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(true, false, false, true, None, None).unwrap();
        click_painted_label(&ctx, &mut sidebar, "Hide Selected", 0.0);
        assert!(sidebar.actions().contains(&SidebarAction::HideSelected));
        assert!(sidebar.flags[0].is_hidden());

        click_painted_label(&ctx, &mut sidebar, "Clear Labels", 1.0);
        assert!(sidebar.actions().contains(&SidebarAction::ClearLabels));
        for f in sidebar.flags() {
            assert!(!f.is_labeled());
        }
    }

    #[test]
    fn rows_pane_unhide_all_button_emits_action_via_widget_path() {
        let ctx = egui::Context::default();
        let mut sidebar = sample_sidebar(3);
        sidebar.flags[0] = RowStateFlags::new(false, false, true, false, None, None).unwrap();
        sidebar.flags[1] = RowStateFlags::new(true, false, true, false, None, None).unwrap();
        click_painted_label(&ctx, &mut sidebar, "Unhide All", 0.0);
        assert!(
            sidebar.actions().contains(&SidebarAction::UnhideAll),
            "clicking Unhide All must emit the typed action, got {:?}",
            sidebar.actions()
        );
        for f in sidebar.flags() {
            assert!(!f.is_hidden());
        }
        assert!(sidebar.flags[1].is_selected(), "unhide must not alter selection");
    }

    #[test]
    fn glyph_unchanged_for_backward_compat() {
        assert_eq!(glyph_for(MT::Continuous), "[C]");
        assert_eq!(glyph_for(MT::Ordinal), "[O]");
        assert_eq!(glyph_for(MT::Nominal), "[N]");
    }
}
