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

/// Cycle order used by the click-to-cycle interaction.
pub fn next_type(t: ModelingType) -> ModelingType {
    match t {
        ModelingType::Continuous => ModelingType::Ordinal,
        ModelingType::Ordinal => ModelingType::Nominal,
        ModelingType::Nominal => ModelingType::Continuous,
    }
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
                        let resp = ui.add(
                            egui::Button::new(btn_label).frame(false).min_size(egui::vec2(0.0, 20.0)),
                        );
                        if resp.clicked() {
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
                });
                });
            });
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
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0))),
            time: Some(0.0),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| sidebar.render_panes(ctx));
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
}
