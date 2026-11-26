//! Leap desktop application — the G3 vertical-slice wiring.
//!
//! Architecture notes (read before extending):
//! - The production `.leap` project format and the immutable-snapshot engine
//!   live in `leap-data` and are built on the `arrow` data engine. This crate
//!   deliberately keeps no direct dependency on `arrow`; the batch is therefore
//!   never named or mutated here. Instead:
//!     - every import is validated and typed through `leap_data::io`
//!       (CSV/Parquet), which also produces the authoritative column metadata,
//!     - cells reach the grid through a stable CSV bridge (the engine's own
//!       export + a plain-text re-parse), which never alters values,
//!     - edits live in the application's authoritative in-memory state,
//!     - persistence rebuilds the batch from the current state through the
//!       same CSV bridge (`leap_data::io::import_csv` of a CSV the application
//!       writes) and saves it through `leap_data::project` — the crash-safe
//!       `.leap` format.
//! - Undo/redo is driven by bounded full-state snapshots in the application;
//!   the versioning audit trail comes from `leap_data::history::History`.
//! - Sort/filter are view operations (they never reorder the underlying rows,
//!   so record identity is invariant across them); edits mutate the underlying rows.
//!
//! Invariants:
//! - `rows` and `ids` are parallel; record identity is the stable import-time
//!   index stored in `ids`.
//! - `history.current_version()` is the application's current dataset version.
//! - The grid and the linked plots always render the same underlying data.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use std::collections::HashMap;

use egui::Context;
use leap_core::{
    AnalysisPlatform, CellValue, ColumnMeta, DatasetVersion, EditOp, LeapError, ModelingType,
    RowId, SelectionSet, Units,
};
use leap_data::formula::{FormulaSet, Value as FormulaValue};
use leap_data::history::History;
use leap_data::project::{AnalysisRecord, CrashPoint, Project, ProjectStore, SelectionRecord};
use leap_data::query::SortOrder;

pub mod analysis;
pub mod bayes_panel;
pub mod doe_panel;
pub mod grid;
pub mod harness;
pub mod launch;
pub mod plots;
pub mod plugin_panel;
pub mod quality_panel;
pub mod reliability_panel;
pub mod report;
pub mod sidebar;
pub mod timeseries_panel;
pub mod workspace;

pub use analysis::AnalysisState;
pub use grid::Grid;
pub use plots::{LinkedPlots, ScatterPoint};

pub use doe_panel::DoePanel;
pub use quality_panel::QualityPanel;
pub use reliability_panel::ReliabilityState;
pub use launch::{AnalysisLaunchDialog, LaunchRequest};
pub use report::{default_report_tree, GraphBuilderPanel, ReportAction, ReportActionSink, ReportNode};
pub use sidebar::{Sidebar, SidebarAction, RowCounts};
pub use workspace::{MenuAction, WorkspaceConfig, WorkspaceProfile};

/// Stable identity column appended by the save path (never a grid column).
pub const STABLE_ID_COLUMN: &str = "id";
/// Maximum undo-history depth retained per mutation chain.
pub const MAX_UNDO_DEPTH: usize = 100;
/// Number of bins used for the OLS profiler summary grid.
pub const PROFILER_BINS: usize = 4;

/// Full application state snapshot used by undo/redo.
#[derive(Debug, Clone)]
struct StateSnapshot {
    rows: Vec<Vec<CellValue>>,
    ids: Vec<u64>,
    columns: Vec<ColumnMeta>,
    history: History,
}

impl StateSnapshot {
    fn capture(app: &LeapApp) -> Self {
        Self {
            rows: app.rows.clone(),
            ids: app.ids.clone(),
            columns: app.columns.clone(),
            history: app.history.clone(),
        }
    }

    fn apply(&self, app: &mut LeapApp) {
        app.rows = self.rows.clone();
        app.ids = self.ids.clone();
        app.columns = self.columns.clone();
        app.history = self.history.clone();
    }
}

/// Outcome of one role-based launch: title, summary lines and the collapsible
/// report tree the launch populates.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOutcome {
    pub platform: AnalysisPlatform,
    pub title: String,
    pub summary_lines: Vec<String>,
    /// Collapsible outline tree (one section node per line).
    pub tree: Vec<report::ReportNode>,
}

/// Build a collapsible report tree: a root node with one child per summary line.
fn launch_report_tree(headline: String, lines: &[String]) -> Vec<report::ReportNode> {
    let children: Vec<report::ReportNode> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| report::ReportNode::new(format!("launch.section.{i}"), line.clone()))
        .collect();
    vec![report::ReportNode::new("launch", headline).with_children(children)]
}

/// Which engineering workbench tab is open (None = closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineeringTab {
    Doe,
    Quality,
    Reliability,
    Timeseries,
    Bayes,
    Plugins,
}

impl EngineeringTab {
    pub fn label(self) -> &'static str {
        match self {
            EngineeringTab::Doe => "DOE Workbench",
            EngineeringTab::Quality => "Quality & Process",
            EngineeringTab::Reliability => "Reliability & Survival",
            EngineeringTab::Timeseries => "Time Series & DSP",
            EngineeringTab::Bayes => "Bayesian & Mixed Models",
            EngineeringTab::Plugins => "Plugins & Extensions",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_lowercase().as_str() {
            "doe" | "design_of_experiments" | "doe_workbench" => Some(EngineeringTab::Doe),
            "quality" | "quality_process" | "quality&process" => Some(EngineeringTab::Quality),
            "reliability" | "reliability_survival" | "reliability&survival" => {
                Some(EngineeringTab::Reliability)
            }
            "timeseries" | "time_series" | "time-series" | "time_series_dsp" | "timeseries&dsp" => {
                Some(EngineeringTab::Timeseries)
            }
            "bayes" | "bayesian" | "bayesian_inference" | "bayes_inference" | "bayesian_mixed_models" => {
                Some(EngineeringTab::Bayes)
            }
            "plugins" | "plugin" | "plugins_extensions" | "plugins&extensions" => {
                Some(EngineeringTab::Plugins)
            }
            _ => None,
        }
    }
}

/// Eligible row set used for analysis and plots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Eligibility {
    /// Row indices into `rows`/`ids` that are eligible.
    pub indices: Vec<usize>,
    /// Stable ids of the eligible records.
    pub row_ids: Vec<RowId>,
    /// True when the selection is a non-empty explicit subset of rows.
    pub selected_only: bool,
}

/// Report returned by `fit_ols`, summarizing what the panel will show.
#[derive(Debug, Clone, PartialEq)]
pub struct FitReport {
    /// Number of eligible rows that yielded a finite x/y pair.
    pub n_used: usize,
    /// Total rows eligible for the fit (before finite filtering).
    pub n_eligible: usize,
    /// Number of eligible rows dropped because x/y was missing or non-finite.
    pub n_dropped: usize,
    /// Coefficients (intercept first).
    pub coefficients: Vec<leap_core::CoefficientRow>,
    pub r_squared: f64,
    pub adjusted_r_squared: f64,
    pub residual_sd: f64,
    pub rss: f64,
    pub tss: f64,
    /// True when an explicit selection restricted the fit.
    pub selected_only: bool,
}

/// Monotonic per-process counter for unique demo-registry mount tags.
static PLUGIN_MOUNT_SEQ: AtomicU32 = AtomicU32::new(0);

/// Leap desktop application: the G3 vertical-slice wiring.
///
/// The type is the single authority for import, edits, selections, sorts,
/// filters, fit results and persistence. It is deliberately `!Send`-free and
/// avoids any direct `arrow` dependency (see module docs).
pub struct LeapApp {
    dataset_id: String,
    source_path: Option<PathBuf>,
    rows: Vec<Vec<CellValue>>,
    ids: Vec<u64>,
    columns: Vec<ColumnMeta>,
    history: History,
    undo_stack: Vec<StateSnapshot>,
    redo_stack: Vec<StateSnapshot>,
    selection: SelectionSet,
    grid: Grid,
    linked: LinkedPlots,
    analysis: AnalysisState,
    x_col: Option<String>,
    y_col: Option<String>,
    saved_analyses: Vec<AnalysisRecord>,
    sort_view: Option<(String, SortOrder)>,
    filter_view: Option<(String, CmpOp, f64)>,
    // ── G4 Alpha wiring ───────────────────────────────────────────────────
    workspace: workspace::WorkspaceConfig,
    sidebar: sidebar::Sidebar,
    report_tree: Vec<report::ReportNode>,
    report_sink: report::ReportActionSink,
    launch_dialog: launch::AnalysisLaunchDialog,
    launch_open: bool,
    graph_builder: report::GraphBuilderPanel,
    show_graph_builder: bool,
    formula_columns: Vec<(String, String)>,
    formula_open: bool,
    formula_name: String,
    formula_src: String,
    summary_open: bool,
    import_open: bool,
    import_path_input: String,
    import_error: Option<String>,
    sidebar_synced_key: (u64, usize, usize),
    last_launch: Option<LaunchOutcome>,
    // ── G5 Engineering Beta wiring ───────────────────────────────────────
    engineering_tab: Option<EngineeringTab>,
    doe_panel: doe_panel::DoePanel,
    quality_panel: quality_panel::QualityPanel,
    reliability_panel: reliability_panel::ReliabilityState,
    // -- G7 Expansion wiring --
    timeseries_panel: timeseries_panel::TimeSeriesPanel,
    bayes_panel: bayes_panel::BayesPanel,
    plugin_panel: plugin_panel::PluginPanel,
    /// Unique per-instance tag for the demo-registry mount path.
    plugins_mount_tag: u32,
    /// Last demo-registry mount failure (if any), surfaced to tests/users.
    last_engineering_mount_error: Option<String>,
}

/// Comparison operator for the view filter (numeric only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Gt,
    Lt,
    Gte,
    Lte,
    Eq,
    Ne,
}

impl CmpOp {
    fn eval(&self, value: f64, expected: f64) -> bool {
        match self {
            CmpOp::Gt => value > expected,
            CmpOp::Lt => value < expected,
            CmpOp::Gte => value >= expected,
            CmpOp::Lte => value <= expected,
            CmpOp::Eq => (value - expected).abs() < f64::EPSILON,
            CmpOp::Ne => (value - expected).abs() >= f64::EPSILON,
        }
    }
}

impl LeapApp {
    /// Construct a fresh, empty Leap application.
    pub fn new() -> Self {
        Self {
            dataset_id: format!("dataset-{}", random_hex()),
            source_path: None,
            rows: Vec::new(),
            ids: Vec::new(),
            columns: Vec::new(),
            history: History::new(DatasetVersion(1)),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            selection: SelectionSet::new(),
            grid: Grid::new(grid::GridData::default()),
            linked: LinkedPlots::new(),
            analysis: AnalysisState::new(DatasetVersion(1)),
            x_col: None,
            y_col: None,
            saved_analyses: Vec::new(),
            sort_view: None,
            filter_view: None,
            workspace: workspace::WorkspaceConfig::default(),
            sidebar: sidebar::Sidebar::new("no data", 1, Vec::new(), 0),
            report_tree: Vec::new(),
            report_sink: report::ReportActionSink::default(),
            launch_dialog: launch::AnalysisLaunchDialog::new(AnalysisPlatform::Distribution),
            launch_open: false,
            graph_builder: report::GraphBuilderPanel::new(),
            show_graph_builder: true,
            formula_columns: Vec::new(),
            formula_open: false,
            formula_name: String::new(),
            formula_src: String::new(),
            summary_open: false,
            import_open: false,
            import_path_input: String::new(),
            import_error: None,
            sidebar_synced_key: (0, 0, 0),
            last_launch: None,
            engineering_tab: None,
            doe_panel: doe_panel::DoePanel::new(),
            quality_panel: quality_panel::QualityPanel::default(),
            reliability_panel: reliability_panel::ReliabilityState::default(),
            timeseries_panel: timeseries_panel::TimeSeriesPanel::new(),
            bayes_panel: bayes_panel::BayesPanel::new(),
            plugin_panel: plugin_panel::PluginPanel::new(),
            plugins_mount_tag: PLUGIN_MOUNT_SEQ.fetch_add(1, Ordering::Relaxed),
            last_engineering_mount_error: None,
        }
    }

    // ── accessors ─────────────────────────────────────────────────────────

    pub fn title(&self) -> &'static str {
        "LEAP — Linked Exploratory Analysis & Plotting"
    }

    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// The application's current dataset version (history-driven).
    pub fn version(&self) -> DatasetVersion {
        self.history.current_version()
    }

    pub fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    pub fn rows(&self) -> &[Vec<CellValue>] {
        &self.rows
    }

    /// Stable row identity (import-time row order), parallel to `rows`.
    pub fn ids(&self) -> &[u64] {
        &self.ids
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// The current explicit selection (never implies exclusion).
    pub fn selection(&self) -> SelectionSet {
        self.selection.clone()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn linked(&self) -> &LinkedPlots {
        &self.linked
    }

    pub fn analysis(&self) -> &AnalysisState {
        &self.analysis
    }

    pub fn x_col(&self) -> Option<&str> {
        self.x_col.as_deref()
    }

    pub fn y_col(&self) -> Option<&str> {
        self.y_col.as_deref()
    }

    pub fn saved_analyses(&self) -> &[AnalysisRecord] {
        &self.saved_analyses
    }

    pub fn sort_view(&self) -> Option<(String, SortOrder)> {
        self.sort_view.as_ref().map(|(c, o)| (c.clone(), *o))
    }

    /// Current view filter: (column, op, value).
    pub fn filter_view(&self) -> Option<(String, CmpOp, f64)> {
        self.filter_view.as_ref().map(|(c, o, v)| (c.clone(), *o, *v))
    }

    /// True once an import has populated the application.
    pub fn is_ready(&self) -> bool {
        !self.rows.is_empty()
    }

    /// Row indices after view sort+filter (never mutates underlying data).
    pub fn visible_rows(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        if let Some((col, order_dir)) = &self.sort_view {
            if let Some(col_idx) = self.column_index(col) {
                order.sort_by(|&a, &b| {
                    let ord = compare_cells(self.rows[a].get(col_idx), self.rows[b].get(col_idx));
                    match order_dir {
                        SortOrder::Ascending => ord,
                        SortOrder::Descending => ord.reverse(),
                    }
                });
            }
        }
        if let Some((col, op, value)) = &self.filter_view {
            if let Some(col_idx) = self.column_index(col) {
                let limit = Some(*value);
                order.retain(|&i| {
                    limit.map(|l| {
                        self.rows[i]
                            .get(col_idx)
                            .map(|c| c.clone())
                            .and_then(cell_as_f64)
                            .map(|v| op.eval(v, l))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
                });
            }
        }
        order
    }

    // ── data operations ───────────────────────────────────────────────────

    /// Import a CSV or Parquet file into the application.
    ///
    /// On success the application is fresh at the given version with
    /// undo/redo cleared, the analysis reset and the selection cleared.
    pub fn import_file<P: AsRef<Path>>(&mut self, path: P) -> Result<DatasetVersion, LeapError> {
        let path = path.as_ref().to_path_buf();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let outcome = match ext.as_str() {
            "csv" => leap_data::io::import_csv(&path)?,
            "parquet" | "pq" => leap_data::io::import_parquet(&path)?,
            other => {
                return Err(LeapError::InvalidInput(format!(
                    "unsupported import format: {other:?} (expected csv, parquet or pq)"
                )))
            }
        };

        // Cell materialization. The batch is never named in this crate; the
        // grid is built by re-parsing CSV text, which never alters values.
        // CSV imports read the file text directly (preserving the original
        // cell values); Parquet imports go through the engine's canonical CSV
        // export (integer-vs-float cell distinction may drift for `1`/`1.0`).
        let text = if ext == "csv" {
            std::fs::read_to_string(&path).map_err(|e| {
                LeapError::Storage(format!("cannot read CSV {}: {e}", path.display()))
            })?
        } else {
            let csv_tmp = temp_file("leap-import");
            leap_data::io::export_csv(&outcome.batch, &csv_tmp)?;
            let t = std::fs::read_to_string(&csv_tmp).map_err(|e| {
                LeapError::Storage(format!("cannot read staged CSV {}: {e}", csv_tmp.display()))
            })?;
            let _ = std::fs::remove_file(&csv_tmp);
            t
        };

        let raw = parse_csv_text(&text)?;

        // Stable ids: prefer the engine-appended `row_id` column.
        let row_id_idx = raw.headers.iter().position(|h| h == leap_data::io::ROW_ID_COLUMN);
        let ids: Vec<u64> = match row_id_idx {
            Some(idx) => raw
                .rows
                .iter()
                .map(|r| parse_id_cell(&r[idx]))
                .collect::<Result<Vec<u64>, _>>()?,
            None => (0..raw.rows.len() as u64).collect(),
        };

        // Columns visible in the grid (row_id excluded — it lives in `ids`).
        let grid_names: Vec<String> = raw
            .headers
            .iter()
            .enumerate()
            .filter(|(i, h)| *i != row_id_idx.unwrap_or(usize::MAX) && *h != STABLE_ID_COLUMN)
            .map(|(_, h)| h.clone())
            .collect();

        let mut columns: Vec<ColumnMeta> = Vec::new();
        for name in &grid_names {
            let meta = outcome
                .columns
                .iter()
                .find(|c| &c.name == name)
                .map(|c| ColumnMeta {
                    name: c.name.clone(),
                    modeling_type: c.modeling_type,
                    units: Units::none(),
                    nullable: c.nullable,
                })
                .unwrap_or(ColumnMeta {
                    name: name.clone(),
                    modeling_type: ModelingType::Continuous,
                    units: Units::none(),
                    nullable: true,
                });
            columns.push(meta);
        }

        let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity(raw.rows.len());
        for raw_row in &raw.rows {
            let mut cells: Vec<CellValue> = Vec::with_capacity(grid_names.len());
            for name in &grid_names {
                let idx = raw.headers.iter().position(|h| h == name).expect("grid column present");
                let text = raw_row[idx].as_deref().unwrap_or("");
                cells.push(parse_cell_text(text));
            }
            rows.push(cells);
        }

        self.dataset_id = format!("dataset-{}", &random_hex()[..8]);
        self.source_path = Some(path);
        self.rows = rows;
        self.ids = ids;
        self.columns = columns;
        self.history = History::new(DatasetVersion(1));
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.selection = SelectionSet::new();
        self.linked = LinkedPlots::new();
        self.analysis = AnalysisState::new(DatasetVersion(1));
        self.x_col = None;
        self.y_col = None;
        self.saved_analyses.clear();
        self.sort_view = None;
        self.filter_view = None;
        self.refresh_sidebar();
        self.report_tree = Vec::new();
        self.report_sink = report::ReportActionSink::default();
        self.formula_columns.clear();
        self.last_launch = None;
        self.sync_grid();

        Ok(self.history.current_version())
    }

    /// Assign units / modeling type to one column. Metadata-only edit.
    pub fn assign_column_meta(&mut self, column: &str, new_meta: ColumnMeta) -> Result<(), LeapError> {
        let idx = self.column_index(column).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {column:?}"))
        })?;
        let old = self.columns[idx].clone();
        if old == new_meta {
            return Err(LeapError::InvalidInput("column metadata unchanged".to_string()));
        }
        let op = EditOp::SetColumnMeta {
            col: column.to_string(),
            old: old.clone(),
            new: new_meta.clone(),
        };
        self.undo_stack.push(StateSnapshot::capture(self));
        self.redo_stack.clear();
        self.history
            .apply(vec![op])
            .inspect_err(|_| { self.undo_stack.pop(); })?;
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.columns[idx] = new_meta;
        self.sync_grid();
        Ok(())
    }

    /// Edit one cell. `raw` is the typed input: ints/floats/text/empty (null).
    ///
    /// Returns `false` (no-op) when the cell value is unchanged.
    pub fn edit_cell(&mut self, row_idx: usize, column: &str, raw: &str) -> Result<bool, LeapError> {
        let col_idx = self.column_index(column).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {column:?}"))
        })?;
        if row_idx >= self.rows.len() {
            return Err(LeapError::InvalidInput(format!(
                "row index {row_idx} out of range ({} rows)",
                self.rows.len()
            )));
        }
        let old_value = self.rows[row_idx][col_idx].clone();
        let new_value = parse_cell_text(raw);
        if old_value == new_value {
            return Ok(false);
        }

        let op = EditOp::SetCell {
            row_id: RowId(self.ids[row_idx]),
            col: column.to_string(),
            old: Some(old_value.clone()),
            new: new_value.clone(),
        };
        self.undo_stack.push(StateSnapshot::capture(self));
        self.redo_stack.clear();
        self.history
            .apply(vec![op])
            .inspect_err(|_| { self.undo_stack.pop(); })?;
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.rows[row_idx][col_idx] = new_value.clone();

        // If the edited column is the one the current analysis fitted against,
        // staleness is already derived from the version bump in `history`.
        self.sync_grid();
        Ok(true)
    }

    /// Set the x and y columns used for the linked plots and OLS fit.
    pub fn set_xy(&mut self, x_col: &str, y_col: &str) {
        if self.column_index(x_col).is_some() {
            self.x_col = Some(x_col.to_string());
        }
        if self.column_index(y_col).is_some() {
            self.y_col = Some(y_col.to_string());
        }
    }

    /// Scatter points for the linked plots. Linked plots show every visible
    /// record; the explicit selection only highlights records, it never
    /// excludes records from rendering (no implicit exclusion).
    pub fn plot_points(&self) -> Vec<ScatterPoint> {
        let x_col = self.x_col.as_deref().unwrap_or("x");
        let y_col = self.y_col.as_deref().unwrap_or("y");
        let x_idx = self.column_index(x_col);
        let y_idx = self.column_index(y_col);
        let mut out = Vec::new();
        let (Some(x_idx), Some(y_idx)) = (x_idx, y_idx) else {
            return out;
        };
        for i in self.visible_rows() {
            let x = self.rows[i].get(x_idx).map(|c| c.clone()).and_then(cell_as_f64);
            let y = self.rows[i].get(y_idx).map(|c| c.clone()).and_then(cell_as_f64);
            if let (Some(x), Some(y)) = (x, y) {
                if x.is_finite() && y.is_finite() {
                    out.push(ScatterPoint::new(RowId(self.ids[i]), x, y));
                }
            }
        }
        out
    }

    /// Replace the selection (never implies exclusion).
    pub fn set_selection(&mut self, sel: SelectionSet) {
        self.selection = sel.clone();
        self.linked.selection = sel.clone();
        self.grid.selection = sel.clone();
        // Mirror selection flags into the 3-pane sidebar while preserving
        // excluded/hidden/labeled flags (non-coupled ADR-0006 invariant).
        let old = self.sidebar.flags().to_vec();
        let mut next = Vec::with_capacity(self.rows.len());
        for (i, id) in self.ids.iter().enumerate() {
            let prev = old.get(i).cloned().unwrap_or_default();
            let is_sel = !prev.is_excluded() && sel.contains(RowId(*id));
            next.push(
                leap_core::RowStateFlags::new(
                    is_sel,
                    prev.is_excluded(),
                    prev.is_hidden(),
                    prev.is_labeled(),
                    prev.color(),
                    prev.marker(),
                )
                .unwrap_or_default(),
            );
        }
        self.set_sidebar_flags(next);
    }

    pub fn clear_selection(&mut self) {
        self.set_selection(SelectionSet::new());
    }

    /// Sort the view by column (never mutates rows — identity invariant).
    pub fn set_sort_view(&mut self, column: &str, order: SortOrder) {
        if self.column_index(column).is_some() {
            self.sort_view = Some((column.to_string(), order));
        }
    }

    /// Filter the view by a numeric predicate (never mutates rows).
    pub fn set_filter_view(&mut self, column: &str, op: CmpOp, value: f64) {
        if self.column_index(column).is_some() {
            self.filter_view = Some((column.to_string(), op, value));
        }
    }

    pub fn clear_sort(&mut self) {
        self.sort_view = None;
    }

    pub fn clear_filter(&mut self) {
        self.filter_view = None;
    }

    /// Undo the most recent edit batch. Returns false when nothing is undoable.
    pub fn undo(&mut self) -> bool {
        let Some(state) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(StateSnapshot::capture(self));
        state.apply(self);
        self.sync_grid();
        true
    }

    /// Redo the most recently undone edit batch. Returns false when nothing is redoable.
    pub fn redo(&mut self) -> bool {
        let Some(state) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(StateSnapshot::capture(self));
        state.apply(self);
        self.sync_grid();
        true
    }

    // ── derived state ─────────────────────────────────────────────────────

    fn column_index(&self, column: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == column)
    }

    fn sync_grid(&mut self) {
        let data = grid::GridData::new(self.columns.clone(), self.rows.clone());
        self.grid = Grid::new(data);
        // cells' raw form is what the editor shows; cursor is always reset on
        // structural change.
        self.grid.cursor = grid::GridCursor::default();
        self.analysis.current_version = self.version();
    }

    /// Eligible rows for analysis and plots: visible (sort/filter) rows that
    /// are explicitly selected when a selection exists.
    pub fn eligible_rows(&self) -> Eligibility {
        let visible = self.visible_rows();
        if self.selection.is_empty() {
            let row_ids = visible.iter().map(|&i| RowId(self.ids[i])).collect();
            Eligibility { indices: visible, row_ids, selected_only: false }
        } else {
            let filtered: Vec<usize> = visible
                .into_iter()
                .filter(|&i| self.selection.contains(RowId(self.ids[i])))
                .collect();
            let row_ids = filtered.iter().map(|&i| RowId(self.ids[i])).collect();
            Eligibility { indices: filtered, row_ids, selected_only: true }
        }
    }

    /// Eligible rows with finite (x, y) values — the analysis scope.
    fn eligible_points(&self, x_col: &str, y_col: &str) -> (Vec<f64>, Vec<f64>, Vec<u64>, Vec<usize>) {
        let x_idx = self.column_index(x_col);
        let y_idx = self.column_index(y_col);
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut ids = Vec::new();
        let mut indices = Vec::new();
        let (Some(x_idx), Some(y_idx)) = (x_idx, y_idx) else {
            return (xs, ys, ids, indices);
        };
        for i in self.eligible_rows().indices {
            let x = self.rows[i].get(x_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
            let y = self.rows[i].get(y_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
            if let (Some(x), Some(y)) = (x, y) {
                if x.is_finite() && y.is_finite() {
                    xs.push(x);
                    ys.push(y);
                    ids.push(self.ids[i]);
                    indices.push(i);
                }
            }
        }
        (xs, ys, ids, indices)
    }

    /// Fit OLS on the eligible subset and populate the analysis state.
    pub fn fit_ols(&mut self, x_col: &str, y_col: &str) -> Result<FitReport, LeapError> {
        let eligible = self.eligible_rows();
        let (xs, ys, ids, _) = self.eligible_points(x_col, y_col);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData(format!(
                "no eligible rows with numeric ({x_col}, {y_col})"
            )));
        }
        let x_mat: Vec<Vec<f64>> = xs.iter().map(|&x| vec![x]).collect();
        let selected_only = eligible.selected_only;
        let token = leap_core::CancelToken::new();
        let spec = leap_stats::ols::OlsSpec {
            y: &ys,
            x: &x_mat,
            selection: None,
            intercept: true,
            basis: leap_stats::ols::Basis::Linear,
            x_names: Some(&[x_col.to_string()]),
        };
        let stats = leap_stats::ols::fit_ols(&spec, &token)?;

        let version = self.history.current_version();
        let coefficients: Vec<leap_core::CoefficientRow> = stats
            .coefficients
            .iter()
            .map(|c| leap_core::CoefficientRow {
                name: c.name.clone(),
                estimate: c.estimate,
                std_error: c.std_error,
                t_stat: c.t_stat,
                p_value: c.p_value,
            })
            .collect();
        let result = leap_core::OlsResult {
            dataset_version: version,
            n_used: stats.n_used,
            selected_only,
            coefficients,
            r_squared: stats.r_squared,
            residual_sd: stats.residual_sd,
            rss: stats.rss,
            tss: stats.tss,
        };

        // Residual diagnostics (full design matrix with intercept first).
        let design: Vec<Vec<f64>> = xs.iter().map(|&x| vec![1.0, x]).collect();
        let diag_input = leap_stats::diagnostics::DiagnosticsInput {
            row_ids: ids.iter().map(|&id| RowId(id)).collect(),
            y: ys.clone(),
            design,
        };
        let residual_diags = leap_stats::diagnostics::residual_diagnostics(&diag_input)?;
        let diagnostics = diagnostics_from_residual(&residual_diags);

        // Profiler grid: PROFILER_BINS evenly spaced x bins (summary stats).
        let x_min = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let x_max = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let x_mean = xs.iter().sum::<f64>() / xs.len() as f64;
        let x_sxx = xs.iter().map(|&x| (x - x_mean).powi(2)).sum::<f64>();
        let profiler_grid = build_profiler_grid(&xs, &ys, x_col, PROFILER_BINS);

        self.analysis = AnalysisState {
            current_version: version,
            result: Some(result.clone()),
            diagnostics: Some(diagnostics),
            profiler_grid: Some(profiler_grid),
            x_col: x_col.to_string(),
            y_col: y_col.to_string(),
            x_mean,
            x_sxx,
            x_min,
            x_max,
            include_ci: true,
            include_pi: true,
            refit_requested: false,
            banner_present: false,
            profiler_points_rendered: 0,
            last_refit_button_rect: None,
        };
        self.x_col = Some(x_col.to_string());
        self.y_col = Some(y_col.to_string());

        let record = AnalysisRecord {
            id: format!("ols-{}", &random_hex()[..8]),
            kind: "ols".to_string(),
            dataset_version: version,
            spec: serde_json::json!({"x": x_col, "y": y_col, "intercept": true, "basis": "linear"}),
            result: Some(serde_json::to_value(&result).unwrap_or(serde_json::Value::Null)),
        };
        self.saved_analyses.push(record);

        let adjusted_r_squared = analysis::adjusted_r_squared(
            result.r_squared,
            result.n_used,
            result.coefficients.len(),
        )
        .unwrap_or(f64::NAN);

        Ok(FitReport {
            n_used: result.n_used,
            n_eligible: eligible.indices.len(),
            n_dropped: eligible.indices.len().saturating_sub(result.n_used),
            coefficients: result.coefficients.clone(),
            r_squared: result.r_squared,
            adjusted_r_squared,
            residual_sd: result.residual_sd,
            rss: result.rss,
            tss: result.tss,
            selected_only,
        })
    }

    /// True when the displayed result was fitted against an earlier dataset
    /// version (source data or metadata changed since the fit).
    pub fn is_stale(&self) -> bool {
        self.analysis.is_stale()
    }

    // ── G4 Alpha wiring ──────────────────────────────────────────────────

    /// Refresh the sidebar's identity/metadata against current state
    /// (preserves per-row state flags by stable row index).
    fn refresh_sidebar(&mut self) {
        let name = self
            .source_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("no data")
            .to_string();
        let old_flags = self.sidebar.flags().to_vec();
        let old_note = self.sidebar.note.clone();
        let version = self.version().0;
        let columns = self.columns.clone();
        let row_count = self.rows.len();
        let mut flags = Vec::with_capacity(row_count);
        for i in 0..row_count {
            flags.push(old_flags.get(i).cloned().unwrap_or_default());
        }
        let mut new_sidebar = sidebar::Sidebar::new(name, version, columns, row_count).with_flags(flags);
        new_sidebar.note = old_note;
        self.sidebar = new_sidebar;
    }

    // ── workspace profiles ──────────────────────────────────────────────

    /// The active workspace configuration (ADR-0006 dual profile).
    pub fn workspace(&self) -> &workspace::WorkspaceConfig {
        &self.workspace
    }

    /// Mutable access to workspace configuration (harness / settings).
    pub fn workspace_mut(&mut self) -> &mut workspace::WorkspaceConfig {
        &mut self.workspace
    }

    /// Show or hide the Graph Builder panel.
    pub fn set_show_graph_builder(&mut self, open: bool) {
        self.show_graph_builder = open;
    }

    /// Open the role-based launch dialog for `platform`.
    pub fn open_launch_dialog_public(&mut self, platform: AnalysisPlatform) {
        self.open_launch_dialog(platform);
    }

    /// Close all open modal dialogs.
    pub fn close_dialogs(&mut self) {
        self.launch_open = false;
        self.formula_open = false;
        self.summary_open = false;
        self.import_open = false;
    }

    /// Load a built-in deterministic 48-row engineering demo dataset
    /// (`process_yield`) 100% offline so users, tests, and promo recordings
    /// can explore LEAP immediately.
    pub fn load_demo_dataset(&mut self) -> Result<(), LeapError> {
        let csv_tmp = temp_file("leap-demo");
        let mut csv = String::from(
            "temperature_c,pressure_bar,catalyst,batch,yield_pct,defect_flag,defect_count\n",
        );
        let catalysts = ["Alpha", "Beta", "Gamma"];
        let batches = ["B1", "B2", "B3", "B4"];
        for i in 0..48usize {
            let temp = 150.0 + (i % 12) as f64 * 5.0;
            let press = 2.0 + (i / 12) as f64 * 0.75;
            let cat = catalysts[i % catalysts.len()];
            let batch = batches[(i / 3) % batches.len()];
            let cat_bonus = match cat {
                "Alpha" => 0.0,
                "Beta" => 3.4,
                _ => -1.8,
            };
            let ripple = ((i as f64 * 1.37).sin()) * 1.45;
            let yield_pct = 58.0 + 0.16 * (temp - 150.0) + 2.8 * (press - 2.0) + cat_bonus + ripple;
            let defect_flag = if yield_pct < 66.5 { 1 } else { 0 };
            let defect_count = ((78.0 - yield_pct).max(0.0) / 4.5).round() as i64;
            csv.push_str(&format!(
                "{temp:.1},{press:.2},{cat},{batch},{yield_pct:.3},{defect_flag},{defect_count}\n"
            ));
        }
        std::fs::write(&csv_tmp, csv)
            .map_err(|e| LeapError::Storage(format!("cannot write demo CSV: {e}")))?;
        let res = self.import_file(&csv_tmp);
        let _ = std::fs::remove_file(&csv_tmp);
        res?;
        self.source_path = Some(PathBuf::from("process_yield_demo.csv"));
        for col in &mut self.columns {
            match col.name.as_str() {
                "temperature_c" => col.units = Units::new("C"),
                "pressure_bar" => col.units = Units::new("bar"),
                "yield_pct" => col.units = Units::new("%"),
                "catalyst" | "batch" | "defect_flag" => col.modeling_type = ModelingType::Nominal,
                _ => {}
            }
        }
        self.x_col = Some("temperature_c".to_string());
        self.y_col = Some("yield_pct".to_string());
        self.sync_grid();
        self.refresh_sidebar();
        self.sidebar_synced_key = (self.version().0, self.rows.len(), self.columns.len());
        Ok(())
    }

    /// Capture a structured snapshot of live UI + data state for automated
    /// verification harnesses.
    pub fn live_state_snapshot(
        &self,
        ctx: &Context,
        frame_count: u64,
        last_error: Option<String>,
    ) -> harness::LiveStateSnapshot {
        let rect = ctx.screen_rect();
        let counts = self.sidebar.counts();
        harness::LiveStateSnapshot {
            frame_count,
            pixels_per_point: ctx.pixels_per_point(),
            zoom_factor: ctx.zoom_factor(),
            native_pixels_per_point: ctx.native_pixels_per_point(),
            screen_width: rect.width(),
            screen_height: rect.height(),
            profile: self.workspace.profile,
            high_contrast: self.workspace.high_contrast,
            ready: self.is_ready(),
            dataset_name: self.sidebar.dataset_name.clone(),
            version: self.version().0,
            row_count: self.rows.len(),
            column_count: self.columns.len(),
            selected_count: counts.selected.max(self.selection.len()),
            excluded_count: counts.excluded,
            report_nodes: self.report_tree.iter().map(|n| n.title.clone()).collect(),
            launch_open: self.launch_open,
            graph_builder_open: self.show_graph_builder,
            is_stale: self.is_stale(),
            has_ols_fit: self.analysis.result.is_some(),
            last_error,
        }
    }

    /// Flip between ClassicWorkbench and ModernDocked.
    pub fn toggle_profile(&mut self) {
        self.workspace.cycle_profile();
    }

    /// Set the workspace profile explicitly.
    pub fn set_profile(&mut self, profile: workspace::WorkspaceProfile) {
        self.workspace.profile = profile;
    }

    // ── sidebar / report / graph builder ────────────────────────────────

    pub fn sidebar(&self) -> &sidebar::Sidebar {
        &self.sidebar
    }

    pub fn report_tree(&self) -> &[report::ReportNode] {
        &self.report_tree
    }

    pub fn graph_builder(&self) -> &report::GraphBuilderPanel {
        &self.graph_builder
    }

    pub fn graph_builder_mut(&mut self) -> &mut report::GraphBuilderPanel {
        &mut self.graph_builder
    }

    pub fn launch_dialog(&self) -> &launch::AnalysisLaunchDialog {
        &self.launch_dialog
    }

    /// Replace the launch dialog state outright (tests / embedding).
    pub fn set_launch_dialog(&mut self, dialog: launch::AnalysisLaunchDialog) {
        self.launch_dialog = dialog;
    }

    /// Mutable access to the 3-pane sidebar.
    pub fn sidebar_mut(&mut self) -> &mut sidebar::Sidebar {
        &mut self.sidebar
    }

    /// Replace the sidebar's per-row state flags (aligned by stable row index).
    /// Sidebar metadata (name, version, columns, note) is preserved.
    pub fn set_sidebar_flags(&mut self, flags: Vec<leap_core::RowStateFlags>) {
        let prev = std::mem::take(&mut self.sidebar);
        let mut flags = flags;
        flags.resize(self.rows.len(), leap_core::RowStateFlags::default());
        flags.truncate(self.rows.len());
        let mut next = sidebar::Sidebar::new(
            prev.dataset_name,
            prev.version,
            self.columns.clone(),
            self.rows.len(),
        )
        .with_flags(flags);
        next.note = prev.note;
        self.sidebar = next;
    }

    pub fn launch_dialog_mut(&mut self) -> &mut launch::AnalysisLaunchDialog {
        &mut self.launch_dialog
    }

    pub fn last_launch(&self) -> Option<&LaunchOutcome> {
        self.last_launch.as_ref()
    }

    pub fn formula_columns(&self) -> &[(String, String)] {
        &self.formula_columns
    }

    /// Create a formula column computed from existing data columns
    /// (deterministic, offline, via `leap_data::formula`).
    pub fn add_formula_column(&mut self, name: &str, formula: &str) -> Result<(), LeapError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LeapError::InvalidInput("formula column name is empty".to_string()));
        }
        if name == STABLE_ID_COLUMN {
            return Err(LeapError::InvalidInput(format!(
                "formula column name {name:?} is reserved"
            )));
        }
        if self.column_index(name).is_some() {
            return Err(LeapError::InvalidInput(format!(
                "column {name:?} already exists"
            )));
        }
        let set = FormulaSet::build(&[(name.to_string(), formula.to_string())]).map_err(|e| {
            LeapError::FormulaError(format!("invalid formula: {e}"))
        })?;
        for dep in set.required_data_columns() {
            if self.column_index(dep).is_none() {
                return Err(LeapError::InvalidInput(format!(
                    "unknown column {dep:?} in formula"
                )));
            }
        }
        let mut cells = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let mut env = HashMap::new();
            for (i, col) in self.columns.iter().enumerate() {
                let v = row.get(i).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
                let value = match v {
                    Some(n) if n.is_finite() => FormulaValue::Number(n),
                    _ => FormulaValue::Missing,
                };
                env.insert(col.name.clone(), value);
            }
            let evaluated = set.evaluate(name, &env).map_err(|e| {
                LeapError::FormulaError(format!("formula evaluation failed: {e}"))
            })?;
            cells.push(match evaluated {
                FormulaValue::Number(n) => CellValue::Float(n),
                FormulaValue::Bool(b) => CellValue::Text(b.to_string()),
                FormulaValue::Missing => CellValue::Null,
            });
        }
        self.columns.push(ColumnMeta {
            name: name.to_string(),
            modeling_type: ModelingType::Continuous,
            units: Units::none(),
            nullable: true,
        });
        for (i, row) in self.rows.iter_mut().enumerate() {
            row.push(cells[i].clone());
        }
        self.formula_columns.push((name.to_string(), formula.to_string()));
        self.sidebar.columns = self.columns.clone();
        self.sync_grid();
        Ok(())
    }

    /// Run the analysis launch dialog's request and wire the result into a
    /// collapsible report tree.
    pub fn launch_analysis(&mut self) -> Result<LaunchOutcome, LeapError> {
        let request = self.launch_dialog.request().ok_or_else(|| {
            LeapError::InvalidInput("launch dialog is not valid — missing required roles".to_string())
        })?;
        self.run_launch(request)
    }

    /// Execute one role-based launch and populate the report tree.
    pub fn run_launch(&mut self, request: LaunchRequest) -> Result<LaunchOutcome, LeapError> {
        let platform = request.platform;
        let (title, lines) = self.execute_launch(&request)?;
        let tree = launch_report_tree(title.clone(), &lines);
        let outcome = LaunchOutcome {
            platform,
            title,
            summary_lines: lines,
            tree: tree.clone(),
        };
        self.report_tree = tree;
        self.report_sink = report::ReportActionSink::default();
        self.last_launch = Some(outcome.clone());
        Ok(outcome)
    }

    fn eligible_f64(&self, col: &str) -> Result<Vec<f64>, LeapError> {
        let idx = self.column_index(col).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {col:?}"))
        })?;
        let mut out = Vec::new();
        for i in self.eligible_rows().indices {
            if let Some(v) = self.rows[i].get(idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c)) {
                if v.is_finite() {
                    out.push(v);
                }
            }
        }
        Ok(out)
    }

    fn execute_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        match request.platform {
            AnalysisPlatform::Distribution => self.execute_distribution(request),
            AnalysisPlatform::FitYByX => {
                if request.by.is_empty() {
                    self.execute_ols_launch(request)
                } else {
                    self.execute_ttest_launch(request)
                }
            }
            AnalysisPlatform::FitModel => self.execute_glm_launch(request),
            AnalysisPlatform::Multivariate => self.execute_pca_launch(request),
            AnalysisPlatform::Contingency => self.execute_contingency_launch(request),
            AnalysisPlatform::GraphBuilder => Err(LeapError::InvalidInput(
                "Graph Builder is not an analysis launcher".to_string(),
            )),
            AnalysisPlatform::DoeDesigner => Err(LeapError::InvalidInput(
                "DOE Designer is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::SpcControlChart => Err(LeapError::InvalidInput(
                "SPC Control Chart is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::ProcessCapability => Err(LeapError::InvalidInput(
                "Process Capability is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::GageRr => Err(LeapError::InvalidInput(
                "Gage R&R is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::ReliabilitySurvival => Err(LeapError::InvalidInput(
                "Reliability / Survival is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::MixedModels => Err(LeapError::InvalidInput(
                "Mixed Models is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::TimeSeriesDsp => Err(LeapError::InvalidInput(
                "Time Series / DSP is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::BayesianInference => Err(LeapError::InvalidInput(
                "Bayesian Inference is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::PluginRunner => Err(LeapError::InvalidInput(
                "Plugin Runner is not an analysis launcher yet".to_string(),
            )),
        }
    }

    fn execute_distribution(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Distribution launch requires a y column".to_string())
        })?;
        let data = self.eligible_f64(y)?;
        let fit = leap_stats::distribution::fit_normal(&data)?;
        let mut lines = vec![format!("n = {}", fit.n)];
        if let leap_stats::distribution::FittedParams::Normal { mean, sd } = fit.params {
            lines.push(format!("mean = {mean:.4}"));
            lines.push(format!("sd = {sd:.4}"));
        }
        lines.push(format!("AIC = {:.2}", fit.aic));
        lines.push(format!("BIC = {:.2}", fit.bic));
        if let Ok(ad) = leap_stats::distribution::anderson_darling_normality(&data) {
            lines.push(format!(
                "Anderson-Darling A² = {:.4} (p = {:.4})",
                ad.adjusted_statistic, ad.p_value
            ));
        }
        Ok((format!("Distribution — {y}"), lines))
    }

    fn execute_ols_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let x = request.x.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires an x column".to_string())
        })?;
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires a y column".to_string())
        })?;
        // In-memory fit only: the G3-tested `fit_ols` path stays untouched here.
        let (xs, ys, _, _) = self.eligible_points(x, y);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData(format!(
                "no eligible rows with numeric ({x}, {y})"
            )));
        }
        let x_mat: Vec<Vec<f64>> = xs.iter().map(|&v| vec![v]).collect();
        let token = leap_core::CancelToken::new();
        let stats = leap_stats::ols::fit_ols(
            &leap_stats::ols::OlsSpec {
                y: &ys,
                x: &x_mat,
                selection: None,
                intercept: true,
                basis: leap_stats::ols::Basis::Linear,
                x_names: Some(&[x.clone()]),
            },
            &token,
        )?;
        let mut lines = vec![
            format!("n = {}", stats.n_used),
            format!("R² = {:.4}", stats.r_squared),
            format!("residual SD = {:.4}", stats.residual_sd),
        ];
        for c in &stats.coefficients {
            lines.push(format!("{} = {:.4} ± {:.4}", c.name, c.estimate, c.std_error));
        }
        Ok((format!("Fit Y by X — {y} vs {x}"), lines))
    }

    fn execute_ttest_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("t-test launch requires a y column".to_string())
        })?;
        let by = request.by.first().ok_or_else(|| {
            LeapError::InvalidInput("t-test launch requires a By split column".to_string())
        })?;
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let by_idx = self.column_index(by).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {by:?}"))
        })?;
        let mut groups: HashMap<String, Vec<Option<f64>>> = HashMap::new();
        for i in self.eligible_rows().indices {
            let label = self.rows[i]
                .get(by_idx)
                .map(|c| match c {
                    CellValue::Text(s) => s.clone(),
                    CellValue::Int(n) => n.to_string(),
                    CellValue::Float(n) => n.to_string(),
                    CellValue::Null => String::new(),
                })
                .unwrap_or_default();
            if label.is_empty() {
                continue;
            }
            let yval = self.rows[i].get(y_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
            groups.entry(label).or_default().push(yval);
        }
        if groups.len() != 2 {
            return Err(LeapError::InvalidInput(format!(
                "t-test requires exactly two groups over {by:?}, found {:?}",
                groups.keys().cloned().collect::<Vec<_>>()
            )));
        }
        let mut keys: Vec<String> = groups.keys().cloned().collect();
        keys.sort();
        let a = groups.remove(&keys[0]).unwrap();
        let b = groups.remove(&keys[1]).unwrap();
        let res = leap_stats::ttest::two_sample_ttest(
            &a,
            &b,
            false,
            0.05,
            leap_stats::ttest::Alternative::TwoSided,
        )?;
        let df = res.df.unwrap_or(f64::NAN);
        let lines = vec![
            format!("group {}: n = {}", keys[0], res.n),
            format!("group {}: n = {}", keys[1], b.iter().filter(|v| v.is_some()).count()),
            format!("t = {:.4}, df = {df:.1}", res.t),
            format!("p = {:.4}", res.p_value),
            format!("Cohen's d = {:.3}", res.cohens_d.unwrap_or(f64::NAN)),
        ];
        Ok((format!("t-test — {y} by {by}"), lines))
    }

    fn execute_glm_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("GLM launch requires a y column".to_string())
        })?;
        if request.x.is_empty() {
            return Err(LeapError::InvalidInput("GLM launch requires at least one x column".to_string()));
        }
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let x_idxs: Vec<usize> = request
            .x
            .iter()
            .map(|c| self.column_index(c))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                LeapError::InvalidInput(format!(
                    "unknown column among x: {:?}",
                    request.x
                ))
            })?;
        let mut ys = Vec::new();
        let mut design: Vec<Vec<f64>> = Vec::new();
        for i in self.eligible_rows().indices {
            let yval = self.rows[i].get(y_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
            let mut xrow = Vec::with_capacity(x_idxs.len());
            let mut ok = true;
            for &xi in &x_idxs {
                match self.rows[i].get(xi).map(|c| c.clone()).and_then(|c| cell_as_f64(c)) {
                    Some(v) if v.is_finite() => xrow.push(v),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                if let Some(v) = yval {
                    if v.is_finite() {
                        ys.push(v);
                        design.push(xrow);
                    }
                }
            }
        }
        if ys.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with finite (y, x)".to_string()));
        }
        let all_binary = ys.iter().all(|v| *v == 0.0 || *v == 1.0);
        let all_counts = ys.iter().all(|v| *v >= 0.0 && v.fract() == 0.0);
        let family = if all_binary {
            leap_stats::glm::Family::Binomial
        } else if all_counts {
            leap_stats::glm::Family::Poisson
        } else {
            return Err(LeapError::InvalidInput(
                "GLM launch accepts a binary (0/1) or non-negative integer y column; use Fit Y by X for OLS".to_string(),
            ));
        };
        let x_names: Vec<String> = request.x.clone();
        let token = leap_core::CancelToken::new();
        let spec = leap_stats::glm::GlmSpec {
            y: &ys,
            x: &design,
            selection: None,
            intercept: true,
            family,
            x_names: Some(&x_names),
            max_iter: 100,
            tol: 1e-6,
        };
        let res = leap_stats::glm::fit_glm(&spec, &token)?;
        let mut lines = vec![
            format!("family = {:?}", res.family),
            format!("n = {} (excluded missing = {})", res.n_used, res.n_excluded_missing),
            format!("AIC = {:.2}", res.aic),
            format!("BIC = {:.2}", res.bic),
            format!("deviance = {:.4}", res.deviance_residual),
        ];
        for c in &res.coefficients {
            lines.push(format!("{} = {:.4} (SE {:.4})", c.name, c.estimate, c.std_error));
        }
        Ok((format!("Fit Model — GLM ({y})"), lines))
    }

    fn execute_pca_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        if request.y.len() < 2 {
            return Err(LeapError::InvalidInput(
                "Multivariate (PCA) requires at least two Y columns".to_string(),
            ));
        }
        let indices = self.eligible_rows().indices;
        let mut cols: Vec<Vec<f64>> = Vec::with_capacity(request.y.len());
        for v in &request.y {
            let idx = self.column_index(v).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown column {v:?}"))
            })?;
            let mut col = Vec::with_capacity(indices.len());
            for &i in &indices {
                col.push(
                    self.rows[i]
                        .get(idx)
                        .map(|c| c.clone())
                        .and_then(|c| cell_as_f64(c))
                        .unwrap_or(f64::NAN),
                );
            }
            cols.push(col);
        }
        let res = leap_stats::multivariate::pca(&cols, leap_stats::multivariate::PcaMode::Standardized)?;
        let mut lines = vec![
            format!("n = {}", res.scores.len()),
            format!("components = {}", res.eigenvalues.len()),
        ];
        for (i, (eigenvalue, ratio)) in res
            .eigenvalues
            .iter()
            .zip(res.explained_variance_ratio.iter())
            .enumerate()
        {
            let cumulative = res.cumulative_variance.get(i).copied().unwrap_or(f64::NAN);
            lines.push(format!(
                "PC{}: λ = {:.4}, variance = {:.1}%, cumulative = {:.1}%",
                i + 1,
                eigenvalue,
                ratio * 100.0,
                cumulative * 100.0
            ));
        }
        Ok((format!("Multivariate — PCA ({})", request.y.join(", ")), lines))
    }

    fn execute_contingency_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Contingency launch requires a y column".to_string())
        })?;
        let x = request.x.first().ok_or_else(|| {
            LeapError::InvalidInput("Contingency launch requires an x column".to_string())
        })?;
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let x_idx = self.column_index(x).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {x:?}"))
        })?;
        fn label_of(cell: &CellValue) -> String {
            match cell {
                CellValue::Text(s) => s.clone(),
                CellValue::Int(n) => n.to_string(),
                CellValue::Float(n) => n.to_string(),
                CellValue::Null => String::new(),
            }
        }
        let mut counts: HashMap<(String, String), f64> = HashMap::new();
        for i in self.eligible_rows().indices {
            let xl = self.rows[i].get(x_idx).map(|c| label_of(c)).unwrap_or_default();
            let yl = self.rows[i].get(y_idx).map(|c| label_of(c)).unwrap_or_default();
            if xl.is_empty() || yl.is_empty() {
                continue;
            }
            *counts.entry((xl, yl)).or_insert(0.0) += 1.0;
        }
        if counts.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with labels for contingency table".to_string()));
        }
        let mut x_labels: Vec<String> = counts.keys().map(|(x, _)| x.clone()).collect();
        x_labels.sort();
        x_labels.dedup();
        let mut y_labels: Vec<String> = counts.keys().map(|(_, y)| y.clone()).collect();
        y_labels.sort();
        y_labels.dedup();
        let mut matrix = vec![vec![0.0; y_labels.len()]; x_labels.len()];
        for (i, x) in x_labels.iter().enumerate() {
            for (j, y) in y_labels.iter().enumerate() {
                matrix[i][j] = counts.get(&(x.clone(), y.clone())).copied().unwrap_or(0.0);
            }
        }
        let table = leap_stats::contingency::ContingencyTable::new(matrix)
            .map_err(|e| LeapError::InvalidInput(format!("contingency table invalid: {e}")))?;
        let nn: f64 = table.row_totals().iter().sum();
        let mut lines = vec![
            format!("n = {:.0}", nn),
            format!("table = {} × {}", x_labels.len(), y_labels.len()),
        ];
        if let Ok(chi) = table.chi_square() {
            lines.push(format!("χ² = {:.4}, df = {:.1}, p = {:.4}", chi.statistic, chi.df, chi.p_value));
        }
        Ok((format!("Contingency — {x} × {y}"), lines))
    }

    /// Map the active graph-builder spec to a deterministic SVG export.
    pub fn export_graph_svg(&self, path: &Path) -> Result<(), LeapError> {
        let spec = self.graph_builder.build_spec();
        let x_name = spec.x_col.clone().ok_or_else(|| {
            LeapError::InvalidInput("Graph Builder: assign an X column first".to_string())
        })?;
        let y_name = spec.y_col.clone().ok_or_else(|| {
            LeapError::InvalidInput("Graph Builder: assign a Y column first".to_string())
        })?;
        let x_idx = self.column_index(&x_name).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown X column {x_name:?}"))
        })?;
        let y_idx = self.column_index(&y_name).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown Y column {y_name:?}"))
        })?;
        let eligible = self.eligible_rows().indices;
        let mut x_vals: Vec<f64> = Vec::with_capacity(eligible.len());
        let mut y_vals: Vec<f64> = Vec::with_capacity(eligible.len());
        for &i in &eligible {
            x_vals.push(
                self.rows[i].get(x_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c)).unwrap_or(f64::NAN),
            );
            y_vals.push(
                self.rows[i].get(y_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c)).unwrap_or(f64::NAN),
            );
        }
        let mut data = leap_plot::builder::GraphData::new()
            .numeric(x_name.clone(), x_vals)
            .numeric(y_name.clone(), y_vals);
        if let Some(color) = &spec.color_col {
            let ci = self.column_index(color).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown color column {color:?}"))
            })?;
            let labels: Vec<String> = eligible
                .iter()
                .map(|&i| match self.rows[i].get(ci) {
                    Some(CellValue::Text(s)) => s.clone(),
                    Some(CellValue::Int(n)) => n.to_string(),
                    Some(CellValue::Float(n)) => n.to_string(),
                    _ => String::new(),
                })
                .collect();
            data = data.categorical(color.clone(), labels);
        }
        if let Some(wrap) = &spec.wrap_col {
            let wi = self.column_index(wrap).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown wrap column {wrap:?}"))
            })?;
            let labels: Vec<String> = eligible
                .iter()
                .map(|&i| match self.rows[i].get(wi) {
                    Some(CellValue::Text(s)) => s.clone(),
                    Some(CellValue::Int(n)) => n.to_string(),
                    Some(CellValue::Float(n)) => n.to_string(),
                    _ => String::new(),
                })
                .collect();
            data = data.categorical(wrap.clone(), labels);
        }
        let layer = match spec.layer {
            report::GraphLayer::Scatter => leap_core::GraphLayer::Scatter,
            report::GraphLayer::Line => leap_core::GraphLayer::Line,
            report::GraphLayer::Smooth => leap_core::GraphLayer::Smooth,
            report::GraphLayer::Box => leap_core::GraphLayer::Box,
            report::GraphLayer::Bar => leap_core::GraphLayer::Bar,
            report::GraphLayer::Histogram => leap_core::GraphLayer::Histogram,
        };
        let lspec = leap_plot::builder::GraphSpec {
            title: format!("{x_name} vs {y_name}"),
            x: x_name.clone(),
            y: Some(y_name.clone()),
            color: spec.color_col.clone(),
            size: None,
            wrap: spec.wrap_col.clone(),
            overlay: None,
            layers: vec![layer],
            show_legend: true,
        };
        let options = leap_plot::builder::GraphExportOptions::default();
        let svg = leap_plot::builder::render_graph_svg(&lspec, &data, &options).map_err(|e| {
            LeapError::InvalidInput(format!("graph svg render failed: {e}"))
        })?;
        std::fs::write(path, svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    // ── G5 engineering workbench ───────────────────────────────────────────

    pub fn engineering_tab(&self) -> Option<EngineeringTab> {
        self.engineering_tab
    }

    pub fn doe_panel(&self) -> &doe_panel::DoePanel {
        &self.doe_panel
    }

    pub fn quality_panel(&self) -> &quality_panel::QualityPanel {
        &self.quality_panel
    }

    pub fn reliability_panel(&self) -> &reliability_panel::ReliabilityState {
        &self.reliability_panel
    }

    pub fn quality_panel_mut(&mut self) -> &mut quality_panel::QualityPanel {
        &mut self.quality_panel
    }

    pub fn reliability_panel_mut(&mut self) -> &mut reliability_panel::ReliabilityState {
        &mut self.reliability_panel
    }

    pub fn doe_panel_mut(&mut self) -> &mut doe_panel::DoePanel {
        &mut self.doe_panel
    }

    pub fn timeseries_panel(&self) -> &timeseries_panel::TimeSeriesPanel {
        &self.timeseries_panel
    }

    pub fn timeseries_panel_mut(&mut self) -> &mut timeseries_panel::TimeSeriesPanel {
        &mut self.timeseries_panel
    }

    pub fn bayes_panel(&self) -> &bayes_panel::BayesPanel {
        &self.bayes_panel
    }

    pub fn bayes_panel_mut(&mut self) -> &mut bayes_panel::BayesPanel {
        &mut self.bayes_panel
    }

    pub fn plugin_panel(&self) -> &plugin_panel::PluginPanel {
        &self.plugin_panel
    }

    pub fn plugin_panel_mut(&mut self) -> &mut plugin_panel::PluginPanel {
        &mut self.plugin_panel
    }

    /// Err (if any) from the most recent demo-registry mount in
    /// [`open_engineering_tab`](Self::open_engineering_tab). Surfaced so the
    /// acceptance path cannot silently no-op.
    pub fn last_engineering_mount_error(&self) -> Option<&str> {
        self.last_engineering_mount_error.as_deref()
    }

    /// Open (or close with "none") an engineering tab. When opening, the
    /// Quality panel is re-fed from the live dataset's first numeric column
    /// (demo presets are retained when no numeric column exists).
    pub fn open_engineering_tab(&mut self, tab: &str) {
        let key = tab.trim().to_lowercase();
        if key == "none" || key == "off" || key == "close" || key == "closed" {
            self.engineering_tab = None;
            return;
        }
        let Some(tab) = EngineeringTab::parse(&key) else { return };
        self.engineering_tab = Some(tab);
        if tab == EngineeringTab::Quality {
            self.sync_quality_panel_from_dataset();
        }
        if tab == EngineeringTab::Plugins && self.plugin_panel.plugins.is_empty() {
            // Mount the deterministic demo registry (intentionally untrusted)
            // so the panel is renderable and inspectable out of the box.
            // Each app instance gets its own isolated registry directory so
            // parallel tests/users never race on the same files.
            let tag = format!("app-{}", self.plugins_mount_tag);
            let dir = plugin_panel::demo_registry_root_with_tag(&tag);
            if let Err(e) = self.plugin_panel.refresh_registry(&dir) {
                self.last_engineering_mount_error = Some(e.clone());
                self.plugin_panel.set_status_message(format!("Demo registry mount failed: {e}"));
            } else {
                self.last_engineering_mount_error = None;
            }
        }
    }

    /// Reset the three engineering panels to their built-in demo presets.
    pub fn load_engineering_demo_presets(&mut self) {
        self.doe_panel = doe_panel::DoePanel::new();
        self.quality_panel = quality_panel::QualityPanel::default();
        self.reliability_panel = reliability_panel::ReliabilityState::default();
        self.timeseries_panel = timeseries_panel::TimeSeriesPanel::new();
        self.bayes_panel = bayes_panel::BayesPanel::new();
        self.plugin_panel = plugin_panel::PluginPanel::new();
    }

    /// Copy the first numeric dataset column into the Quality panel's
    /// SPC / capability value lists (no-op when there is no numeric column).
    fn sync_quality_panel_from_dataset(&mut self) {
        let mut vals: Option<Vec<f64>> = None;
        for (ci, _col) in self.columns.iter().enumerate() {
            let mut col = Vec::new();
            for row in &self.rows {
                if let Some(cell) = row.get(ci) {
                    if let Some(v) = cell_as_f64(cell.clone()) {
                        col.push(v);
                    }
                }
            }
            if col.len() >= 3 {
                vals = Some(col);
                break;
            }
        }
        if let Some(v) = vals {
            self.quality_panel.spc_values = v.clone();
            self.quality_panel.capability_values = v;
        }
    }

    // ── menu dispatch ─────────────────────────────────────────────────────

    /// Apply a top menu action (opens dialogs / toggles panels). The workspace
    /// bar itself already cycles the profile / high-contrast state, so those
    /// are no-ops here.
    pub fn dispatch_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::LoadDemoData => {
                let _ = self.load_demo_dataset();
            }
            MenuAction::ImportFile => {
                self.import_open = true;
                self.import_error = None;
            }
            MenuAction::Distribution => self.open_launch_dialog(AnalysisPlatform::Distribution),
            MenuAction::FitYByX => self.open_launch_dialog(AnalysisPlatform::FitYByX),
            MenuAction::FitModel => self.open_launch_dialog(AnalysisPlatform::FitModel),
            MenuAction::Multivariate => self.open_launch_dialog(AnalysisPlatform::Multivariate),
            MenuAction::Contingency => self.open_launch_dialog(AnalysisPlatform::Contingency),
            MenuAction::GraphBuilder => self.show_graph_builder = !self.show_graph_builder,
            MenuAction::FormulaColumn => {
                self.formula_open = true;
                self.formula_name.clear();
                self.formula_src.clear();
            }
            MenuAction::SummaryTable => self.summary_open = true,
            MenuAction::SwitchProfile => {}
            MenuAction::CycleTheme => {}
            MenuAction::ToggleHighContrast => {}
            // New workbench taxonomy actions are emitted for app-level wiring
            // in WS6; the exhaustive match keeps dispatch total meanwhile.
            // Workspace visibility is already applied by the menu bar via
            // `workspace::apply_event`.
            MenuAction::ToggleSidebar
            | MenuAction::ToggleToolbar
            | MenuAction::RowsClearSelection
            | MenuAction::RowsInvertSelection
            | MenuAction::RowsExcludeSelected
            | MenuAction::RowsClearExclusions
            | MenuAction::RowsHideSelected
            | MenuAction::RowsUnhideAll
            | MenuAction::RowsLabelSelected
            | MenuAction::RowsClearLabels
            | MenuAction::ColsCycleModelingType
            | MenuAction::ExportCsv
            | MenuAction::WindowTileReports
            | MenuAction::WindowCloseAllReports
            | MenuAction::WindowFocusTable
            | MenuAction::Undo
            | MenuAction::Redo => {}
            MenuAction::DoeClassicalFactorial => {
                self.doe_panel.kind = doe_panel::DesignKind::FullFactorial;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeResponseSurface => {
                self.doe_panel.kind = doe_panel::DesignKind::CentralComposite;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeOptimalDesign => {
                self.doe_panel.kind = doe_panel::DesignKind::DOptimal;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeDesirabilityProfiler => {
                self.open_engineering_tab("doe");
            }
            MenuAction::QualitySpcControlChart => {
                self.quality_panel.tab = quality_panel::QualityTab::Spc;
                self.open_engineering_tab("quality");
            }
            MenuAction::QualityProcessCapability => {
                self.quality_panel.tab = quality_panel::QualityTab::Capability;
                self.open_engineering_tab("quality");
            }
            MenuAction::QualityGageRr => {
                self.quality_panel.tab = quality_panel::QualityTab::GageRr;
                self.open_engineering_tab("quality");
            }
            MenuAction::ReliabilityKaplanMeier => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::KmLogRank;
                self.open_engineering_tab("reliability");
            }
            MenuAction::ReliabilityLifeTest => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::LifeTest;
                self.open_engineering_tab("reliability");
            }
            MenuAction::ReliabilityCoxAlt => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::CoxAlt;
                self.open_engineering_tab("reliability");
            }
            MenuAction::MixedModels => {
                self.bayes_panel.tab = bayes_panel::BayesTab::Lmm;
                self.open_engineering_tab("bayes");
            }
            MenuAction::TimeSeriesDsp => {
                self.open_engineering_tab("timeseries");
            }
            MenuAction::BayesianInference => {
                self.bayes_panel.tab = bayes_panel::BayesTab::Conjugate;
                self.open_engineering_tab("bayes");
            }
            MenuAction::PluginsExtensions => {
                self.open_engineering_tab("plugins");
            }
        }
    }

    fn open_launch_dialog(&mut self, platform: AnalysisPlatform) {
        self.launch_dialog.set_platform(platform);
        self.launch_open = true;
    }

    // ── persistence ───────────────────────────────────────────────────────

    /// Persist the current state to a `.leap` project directory.
    pub fn save_project(&self, path: &Path) -> Result<DatasetVersion, LeapError> {
        self.save_project_with_crash_point(path, None)
    }

    /// Persist with a simulated crash point (used by crash-recovery tests).
    pub fn save_project_with_crash_point(
        &self,
        path: &Path,
        crash_point: Option<CrashPoint>,
    ) -> Result<DatasetVersion, LeapError> {
        if self.rows.is_empty() {
            return Err(LeapError::InvalidInput(
                "nothing to save — no data imported".to_string(),
            ));
        }
        let csv_tmp = temp_file("leap-save");
        write_current_csv(self, &csv_tmp)?;
        let outcome = leap_data::io::import_csv(&csv_tmp)?;
        let _ = std::fs::remove_file(&csv_tmp);

        let columns: std::collections::BTreeMap<String, ColumnMeta> = self
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.clone()))
            .collect();
        let selections: Vec<SelectionRecord> = if self.selection.is_empty() {
            Vec::new()
        } else {
            vec![SelectionRecord {
                name: "selection".to_string(),
                selection: self.selection.clone(),
            }]
        };
        let project = Project {
            dataset_id: self.dataset_id.clone(),
            version: self.version(),
            snapshot: outcome.batch,
            columns,
            selections,
            analyses: self.saved_analyses.clone(),
        };
        let store = ProjectStore::new(path);
        match store.save_with_crash_point(&project, crash_point) {
            Ok(v) => Ok(v),
            Err(e) => Err(LeapError::Storage(format!("save failed: {e}"))),
        }
    }

    /// Reopen a `.leap` project, restoring the application state.
    pub fn reopen_project(&mut self, path: &Path) -> Result<(), LeapError> {
        let store = ProjectStore::new(path);
        let project = store
            .open()
            .map_err(|e| LeapError::Storage(format!("cannot open project at {}: {e}", path.display())))?;

        // Rebuild the grid from the persisted batch via the CSV bridge.
        let csv_tmp = temp_file("leap-reopen");
        leap_data::io::export_csv(&project.snapshot, &csv_tmp)?;
        let text = std::fs::read_to_string(&csv_tmp)
            .map_err(|e| LeapError::Storage(format!("cannot read staged CSV {}: {e}", csv_tmp.display())))?;
        let _ = std::fs::remove_file(&csv_tmp);

        let raw = parse_csv_text(&text)?;

        let id_idx = raw.headers.iter().position(|h| h == STABLE_ID_COLUMN);
        let row_id_idx = raw.headers.iter().position(|h| h == leap_data::io::ROW_ID_COLUMN);
        let ids: Vec<u64> = match id_idx.or(row_id_idx) {
            Some(idx) => raw
                .rows
                .iter()
                .map(|r| parse_id_cell(&r[idx]))
                .collect::<Result<Vec<u64>, _>>()?,
            None => (0..raw.rows.len() as u64).collect(),
        };

        let grid_names: Vec<String> = raw
            .headers
            .iter()
            .enumerate()
            .filter(|(i, h)| {
                *i != id_idx.unwrap_or(usize::MAX)
                    && *i != row_id_idx.unwrap_or(usize::MAX)
                    && *h != STABLE_ID_COLUMN
            })
            .map(|(_, h)| h.clone())
            .collect();

        let mut columns: Vec<ColumnMeta> = Vec::new();
        for name in &grid_names {
            let meta = project
                .columns
                .get(name)
                .cloned()
                .unwrap_or(ColumnMeta {
                    name: name.clone(),
                    modeling_type: ModelingType::Continuous,
                    units: Units::none(),
                    nullable: true,
                });
            columns.push(meta);
        }

        let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity(raw.rows.len());
        for raw_row in &raw.rows {
            let mut cells: Vec<CellValue> = Vec::with_capacity(grid_names.len());
            for name in &grid_names {
                let idx = raw.headers.iter().position(|h| h == name).expect("grid column present");
                let text_cell = raw_row[idx].as_deref().unwrap_or("");
                cells.push(parse_cell_text(text_cell));
            }
            rows.push(cells);
        }

        let selection = project
            .selections
            .first()
            .map(|s| s.selection.clone())
            .unwrap_or_default();
        let analyses = project.analyses.clone();
        let version = project.version;

        self.dataset_id = project.dataset_id.clone();
        self.source_path = Some(path.to_path_buf());
        self.rows = rows;
        self.ids = ids;
        self.columns = columns;
        self.history = History::new(version);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.selection = selection.clone();
        self.linked = LinkedPlots::new();
        self.linked.selection = selection;
        self.analysis = AnalysisState::new(version);
        self.saved_analyses = analyses;
        self.x_col = None;
        self.y_col = None;
        self.sort_view = None;
        self.filter_view = None;
        self.formula_columns.clear();
        self.refresh_sidebar();
        self.report_tree = Vec::new();
        self.report_sink = report::ReportActionSink::default();
        self.last_launch = None;
        self.sync_grid();

        Ok(())
    }

    // ── exports ───────────────────────────────────────────────────────────

    /// Export a scatter figure of the eligible rows (selection highlighted).
    pub fn export_scatter_svg(&self, path: &Path, x_col: &str, y_col: &str) -> Result<(), LeapError> {
        let (xs, ys, ids, _) = self.eligible_points(x_col, y_col);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData("no eligible points to export".to_string()));
        }
        let points: Vec<leap_plot::svg::PlotPoint> = xs
            .iter()
            .zip(ys.iter())
            .zip(ids.iter())
            .map(|((&x, &y), &id)| leap_plot::svg::PlotPoint {
                row_id: RowId(id),
                x,
                y,
            })
            .collect();
        let spec = leap_core::PlotSpec {
            spec_version: 1,
            kind: leap_core::PlotKind::Scatter,
            x_col: x_col.to_string(),
            y_col: Some(y_col.to_string()),
            title: Some(format!("{x_col} vs {y_col}")),
            x_label: Some(x_col.to_string()),
            y_label: Some(y_col.to_string()),
            selection: Some(self.selection.clone()),
            bins: None,
            legend: true,
        };
        let options = leap_plot::svg::SvgOptions {
            title: Some(x_col),
            x_label: Some(x_col),
            y_label: Some(y_col),
            ..Default::default()
        };
        let svg = leap_plot::svg::render_svg(&spec, &points, &options)
            .map_err(|e| LeapError::InvalidInput(format!("svg render failed: {e}")))?;
        leap_plot::svg::write_svg_file(path, &svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    /// Export a histogram of the eligible rows' y values.
    pub fn export_histogram_svg(&self, path: &Path, y_col: &str) -> Result<(), LeapError> {
        let y_idx = self
            .column_index(y_col)
            .ok_or_else(|| LeapError::InvalidInput(format!("unknown column {y_col:?}")))?;
        let mut values: Vec<leap_plot::svg::HistogramValue> = Vec::new();
        for i in self.eligible_rows().indices {
            let value = self.rows[i].get(y_idx).map(|c| c.clone()).and_then(|c| cell_as_f64(c));
            if let Some(value) = value {
                if value.is_finite() {
                    values.push(leap_plot::svg::HistogramValue {
                        row_id: RowId(self.ids[i]),
                        value,
                    });
                }
            }
        }
        if values.is_empty() {
            return Err(LeapError::InsufficientData("no eligible values to export".to_string()));
        }
        let spec = leap_core::PlotSpec {
            spec_version: 1,
            kind: leap_core::PlotKind::Histogram,
            x_col: y_col.to_string(),
            y_col: None,
            title: Some(format!("Histogram of {y_col}")),
            x_label: Some(y_col.to_string()),
            y_label: Some("count".to_string()),
            selection: Some(self.selection.clone()),
            bins: Some(20),
            legend: true,
        };
        let options = leap_plot::svg::SvgOptions::default();
        let svg = leap_plot::svg::render_histogram_svg(&spec, &values, &options).map_err(|e| {
            LeapError::InvalidInput(format!("histogram svg render failed: {e}"))
        })?;
        leap_plot::svg::write_svg_file(path, &svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    /// Re-fit when stale (used by the refit button).
    pub fn refit_if_stale(&mut self) -> Result<bool, LeapError> {
        if !self.is_stale() {
            return Ok(false);
        }
        let (x_col, y_col) = match (self.x_col.clone(), self.y_col.clone()) {
            (Some(x), Some(y)) => (x, y),
            _ => {
                return Err(LeapError::InvalidInput(
                    "no x/y columns selected for refit".to_string(),
                ))
            }
        };
        self.fit_ols(&x_col, &y_col)?;
        Ok(true)
    }

    // ── app lifecycle ─────────────────────────────────────────────────────

    /// Run one headless step: apply discrete events, then render.
    pub fn headless_step(&mut self, ctx: &Context, _screen: &str, _tick: u64, events: &[egui::Event]) {
        let mut raw = egui::RawInput::default();
        raw.events = events.to_vec();
        let _ = ctx.run(raw, |ctx| self.render(ctx));
    }

    /// Render the full UI into the current egui context (headless-safe).
    pub fn render(&mut self, ctx: &Context) {
        self.workspace.apply_to_ctx(ctx);

        // Top menu bar (File / Tables / Analyze / Graph / View).
        let mut events = Vec::new();
        egui::TopBottomPanel::top("leap_top_menu_bar").show(ctx, |ui| {
            events.append(&mut workspace::render_top_menu_bar(ui, &mut self.workspace));
        });
        for action in events {
            self.dispatch_menu_action(action);
        }

        if !self.is_ready() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(120.0);
                    ui.heading("LEAP — Linked Exploratory Analysis & Plotting");
                    ui.add_space(6.0);
                    ui.weak("Free, open-source, 100% offline statistical workbench (GPL-3.0-or-later).");
                    ui.add_space(18.0);
                    if ui.button("Load Demo Engineering Dataset").clicked() {
                        let _ = self.load_demo_dataset();
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label("Import CSV / Parquet path:");
                        ui.text_edit_singleline(&mut self.import_path_input);
                        if ui.button("Open").clicked() {
                            let p = PathBuf::from(self.import_path_input.trim());
                            match self.import_file(&p) {
                                Ok(_) => self.import_error = None,
                                Err(e) => self.import_error = Some(e.to_string()),
                            }
                        }
                    });
                    if let Some(ref err) = self.import_error {
                        ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                    }
                });
            });
            self.render_import_dialog(ctx);
            return;
        }

        match self.workspace.profile {
            WorkspaceProfile::ClassicWorkbench => self.render_classic(ctx),
            WorkspaceProfile::ModernDocked => self.render_modern(ctx),
        }

        self.render_import_dialog(ctx);

        self.render_engineering_workbench(ctx);

        // ── G4 Alpha dialogs ────────────────────────────────────────────

        if self.launch_open {
            let cols: Vec<ColumnMeta> = self.columns.clone();
            egui::Window::new("Launch Analysis")
                .collapsible(false)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    let request = self.launch_dialog.render(ui, &cols);
                    if let Some(req) = request {
                        let _ = self.run_launch(req);
                        self.launch_open = false;
                    }
                });
        }

        if self.formula_open {
            egui::Window::new("Formula Column")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label("Column name");
                    ui.text_edit_singleline(&mut self.formula_name);
                    ui.label("Formula (e.g. x * 2)");
                    ui.text_edit_multiline(&mut self.formula_src);
                    ui.horizontal(|ui| {
                        if ui.button("Create").clicked() {
                            let name = self.formula_name.clone();
                            let src = self.formula_src.clone();
                            if self.add_formula_column(&name, &src).is_ok() {
                                self.formula_open = false;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.formula_open = false;
                        }
                    });
                });
        }

        if self.summary_open {
            egui::Window::new("Summary Table")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.heading("Columns — summary statistics");
                    let mut columns = Vec::new();
                    for (i, col) in self.columns.iter().enumerate() {
                        let vals: Vec<f64> = self.rows.iter().filter_map(|r| r.get(i)).filter_map(|c| {
                            let c = c.clone();
                            cell_as_f64(c)
                        }).collect();
                        let line = if vals.is_empty() {
                            format!("{}  (non-numeric)", col.name)
                        } else {
                            let n = vals.len();
                            let mean = vals.iter().sum::<f64>() / n as f64;
                            let sd = (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
                            let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
                            let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                            format!(
                                "{}  n={}  mean={:.4}  sd={:.4}  min={:.4}  max={:.4}",
                                col.name, n, mean, sd, min, max
                            )
                        };
                        columns.push(line);
                    }
                    for line in &columns {
                        ui.label(line);
                    }
                    if ui.button("Close").clicked() {
                        self.summary_open = false;
                    }
                });
        }
    }

    /// Mount the active G5 engineering workbench tab as a switchable drawer
    /// overlaid on the center panel (sidebar/right-rail widths untouched).
    fn render_engineering_workbench(&mut self, ctx: &Context) {
        let Some(tab) = self.engineering_tab else { return };
        egui::Window::new(tab.label())
            .collapsible(true)
            .resizable(true)
            .default_width(560.0)
            .default_height(620.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.weak("G7 Expansion");
                    if ui.button("Demo preset").clicked() {
                        self.load_engineering_demo_presets();
                    }
                    if ui.button("Close").clicked() {
                        self.engineering_tab = None;
                        return;
                    }
                });
                ui.separator();
                match tab {
                    EngineeringTab::Doe => {
                        doe_panel::show(ui, &mut self.doe_panel);
                    }
                    EngineeringTab::Quality => {
                        quality_panel::show(ui, &mut self.quality_panel);
                    }
                    EngineeringTab::Reliability => {
                        reliability_panel::show(ui, &mut self.reliability_panel);
                    }
                    EngineeringTab::Timeseries => {
                        timeseries_panel::show(ui, &mut self.timeseries_panel);
                    }
                    EngineeringTab::Bayes => {
                        bayes_panel::show(ui, &mut self.bayes_panel);
                    }
                    EngineeringTab::Plugins => {
                        plugin_panel::show(ui, &mut self.plugin_panel);
                    }
                }
            });
    }

    fn render_import_dialog(&mut self, ctx: &Context) {
        if !self.import_open {
            return;
        }
        egui::Window::new("Import CSV / Parquet")
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("File path (.csv or .parquet)");
                ui.text_edit_singleline(&mut self.import_path_input);
                if let Some(ref err) = self.import_error {
                    ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                }
                ui.horizontal(|ui| {
                    if ui.button("Import").clicked() {
                        let p = PathBuf::from(self.import_path_input.trim());
                        match self.import_file(&p) {
                            Ok(_) => {
                                self.import_error = None;
                                self.import_open = false;
                            }
                            Err(e) => self.import_error = Some(e.to_string()),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.import_open = false;
                    }
                });
            });
    }

    fn apply_sidebar_actions(&mut self) {
        let actions = self.sidebar.take_actions();
        for action in actions {
            match action {
                sidebar::SidebarAction::ModelingTypeCycled { column, new, .. } => {
                    if let Some(col) = self.columns.get_mut(column) {
                        col.modeling_type = new;
                        self.sync_grid();
                    }
                }
                sidebar::SidebarAction::ClearSelection => {
                    self.clear_selection();
                }
                sidebar::SidebarAction::InvertSelection
                | sidebar::SidebarAction::ExcludeSelected
                | sidebar::SidebarAction::ClearExclusions => {
                    let selected_ids: Vec<RowId> = self
                        .sidebar
                        .flags()
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| f.is_selected())
                        .filter_map(|(i, _)| self.ids.get(i).copied().map(RowId))
                        .collect();
                    let set = SelectionSet::from_ids(selected_ids);
                    self.selection = set.clone();
                    self.linked.selection = set.clone();
                    self.grid.selection = set;
                }
                sidebar::SidebarAction::HideSelected
                | sidebar::SidebarAction::UnhideAll
                | sidebar::SidebarAction::LabelSelected
                | sidebar::SidebarAction::ClearLabels => {
                    // The sidebar already applied the flag change; mirror the
                    // resulting per-row states into the grid gutter.
                    self.grid.set_row_states(self.sidebar.flags().to_vec());
                }
                // No script runtime is wired into the classic workbench yet;
                // accepting the event keeps the sidebar contract complete.
                sidebar::SidebarAction::RunScript(_) => {}
                sidebar::SidebarAction::NoteChanged(_) => {}
            }
        }
    }

    /// Classic Workbench profile: 3-pane sidebar + central grid + report
    /// tree/graph-builder/analysis right rail (G4 Alpha layout).
    fn render_classic(&mut self, ctx: &Context) {
        // Only rebuild the sidebar when dataset version/shape actually changes
        // (avoids discarding widget focus/scroll every frame).
        let sync_key = (self.version().0, self.rows.len(), self.columns.len());
        if self.sidebar_synced_key != sync_key {
            self.refresh_sidebar();
            self.sidebar_synced_key = sync_key;
        }
        self.sidebar.render_panes(ctx);
        self.apply_sidebar_actions();

        let screen_w = ctx.screen_rect().width().max(640.0);
        let right_default = (screen_w * 0.30).clamp(210.0, 360.0);
        let right_max = (screen_w * 0.38).max(230.0);
        egui::SidePanel::right("right_panel")
            .resizable(true)
            .default_width(right_default)
            .min_width(180.0)
            .max_width(right_max)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("classic_right_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading("Report");
                        let mut tree = std::mem::take(&mut self.report_tree);
                        let mut sink = std::mem::take(&mut self.report_sink);
                        report::render_report_tree(ui, &mut tree, &mut sink);
                        self.report_tree = tree;
                        self.report_sink = sink;
                        ui.separator();
                        if self.show_graph_builder {
                            let cols: Vec<String> =
                                self.columns.iter().map(|c| c.name.clone()).collect();
                            self.graph_builder.render(ui, &cols);
                            if ui.button("Export Graph SVG").clicked() {
                                if let Some(source) = self.source_path.clone() {
                                    let out = source.with_file_name("graph.svg");
                                    let _ = self.export_graph_svg(&out);
                                }
                            }
                        }
                        ui.separator();
                        self.analysis.current_version = self.version();
                        analysis::show(ui, &mut self.analysis);
                    });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Undo").clicked() {
                    self.undo();
                }
                if ui.button("Redo").clicked() {
                    self.redo();
                }
                if ui.button("Fit OLS").clicked() {
                    if let (Some(x), Some(y)) = (self.x_col.clone(), self.y_col.clone()) {
                        let _ = self.fit_ols(&x, &y);
                    }
                }
                if self.analysis.refit_requested {
                    let _ = self.refit_if_stale();
                    self.analysis.reset_refit_request();
                }
            });
            ui.separator();
            self.grid.show_in_ui(ui);
        });
    }

    /// Modern Docked profile (G3 baseline): top chrome + linked plots left +
    /// analysis right + central grid.
    fn render_modern(&mut self, ctx: &Context) {
        egui::TopBottomPanel::bottom("leap_chrome").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.weak(if self.is_ready() {
                    format!(
                        "{} rows · v{} · {} cols",
                        self.rows.len(),
                        self.version().0,
                        self.columns.len()
                    )
                } else {
                    "no data".to_string()
                });
                ui.add_space(8.0);
                if ui.button("Undo").clicked() {
                    self.undo();
                }
                if ui.button("Redo").clicked() {
                    self.redo();
                }
                if ui.button("Fit OLS").clicked() {
                    if let (Some(x), Some(y)) = (self.x_col.clone(), self.y_col.clone()) {
                        let _ = self.fit_ols(&x, &y);
                    }
                }
                if self.analysis.refit_requested {
                    let _ = self.refit_if_stale();
                    self.analysis.reset_refit_request();
                }
            });
        });

        let left_screen_w = ctx.screen_rect().width().max(640.0);
        let left_default = (left_screen_w * 0.28).clamp(200.0, 340.0);
        let left_max = (left_screen_w * 0.36).max(220.0);
        egui::SidePanel::left("left_panel")
            .resizable(true)
            .default_width(left_default)
            .min_width(170.0)
            .max_width(left_max)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("modern_left_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading("Linked plots");
                        let points = self.plot_points();
                        let linked = &mut self.linked;
                        linked.render(ui, &points, 12);
                    });
            });

        let screen_w = ctx.screen_rect().width().max(640.0);
        let right_default = (screen_w * 0.30).clamp(210.0, 360.0);
        let right_max = (screen_w * 0.38).max(230.0);
        egui::SidePanel::right("right_panel")
            .resizable(true)
            .default_width(right_default)
            .min_width(180.0)
            .max_width(right_max)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("modern_right_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading("Analysis");
                        self.analysis.current_version = self.version();
                        analysis::show(ui, &mut self.analysis);
                    });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.grid.show_in_ui(ui);
        });
    }

}

impl Default for LeapApp {
    fn default() -> Self {
        Self::new()
    }
}

impl eframe::App for LeapApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }
}

// ── file helpers ─────────────────────────────────────────────────────────

fn random_hex() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let seed = nanos ^ (pid << 64);
    format!("{seed:032x}")
}

fn temp_file(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("leap-{tag}-{}-{nanos}.csv", std::process::id()))
}

struct CsvParseOutcome {
    headers: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
}

/// Minimal, self-contained CSV parser over the engine's canonical CSV export.
/// Handles quoted fields with embedded commas, quotes and newlines.
fn parse_csv_text(text: &str) -> Result<CsvParseOutcome, LeapError> {
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut cur_row: Vec<Option<String>> = Vec::new();
    let mut cur_field = String::new();
    let mut in_quotes = false;
    let mut field_has_content = false;
    let mut chars = text.chars().peekable();

    fn flush_field(
        row: &mut Vec<Option<String>>,
        field: &mut String,
        has_content: bool,
    ) {
        if has_content {
            row.push(Some(field.clone()));
        } else {
            row.push(None);
        }
        field.clear();
    }
    fn flush_row(rows: &mut Vec<Vec<Option<String>>>, row: &mut Vec<Option<String>>) {
        if row.len() == 1 && row[0].is_none() {
            // trailing newline artifact — never a real row
            return;
        }
        if !row.is_empty() {
            rows.push(row.clone());
        }
        row.clear();
    }

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        cur_field.push('"');
                    } else {
                        in_quotes = false;
                    }
                }
                _ => cur_field.push(c),
            }
            field_has_content = true;
            continue;
        }
        match c {
            '"' => {
                if cur_field.is_empty() && !field_has_content {
                    in_quotes = true;
                    field_has_content = true;
                } else {
                    cur_field.push('"');
                    field_has_content = true;
                }
            }
            ',' => {
                flush_field(&mut cur_row, &mut cur_field, field_has_content);
                field_has_content = false;
            }
            '\n' => {
                flush_field(&mut cur_row, &mut cur_field, field_has_content);
                field_has_content = false;
                flush_row(&mut rows, &mut cur_row);
            }
            '\r' => {
                // skip CR (RFC-4180 uses CRLF; ; treat \r\n as a single newline above)
                continue;
            }
            _ => {
                cur_field.push(c);
                field_has_content = true;
            }
        }
    }
    // Final field/row flush (no trailing newline).
    if field_has_content || !cur_row.is_empty() {
        flush_field(&mut cur_row, &mut cur_field, field_has_content);
        flush_row(&mut rows, &mut cur_row);
    }

    if rows.is_empty() {
        return Err(LeapError::Parse("CSV text is empty".to_string()));
    }
    let headers: Vec<String> = rows
        .remove(0)
        .into_iter()
        .map(|h| h.unwrap_or_default())
        .collect();
    if headers.is_empty() || headers.iter().all(|h| h.is_empty()) {
        return Err(LeapError::Parse("CSV text has no headers".to_string()));
    }
    let n_cols = headers.len();
    for (i, row) in rows.iter_mut().enumerate() {
        // Pad/truncate ragged rows defensively (engine output is never ragged,
        // but the writer is part of this crate's save path).
        while row.len() < n_cols {
            row.push(None);
        }
        if row.len() > n_cols {
            return Err(LeapError::Parse(format!(
                "CSV row {} has {} cells, expected {}",
                i + 2,
                row.len(),
                n_cols
            )));
        }
    }
    Ok(CsvParseOutcome { headers, rows })
}

/// Write the current application state as a CSV file (stable `id` column LAST).
fn write_current_csv(app: &LeapApp, path: &Path) -> Result<(), LeapError> {
    let mut text = String::new();
    let headers: Vec<String> = app
        .columns
        .iter()
        .map(|c| c.name.clone())
        .chain(std::iter::once(STABLE_ID_COLUMN.to_string()))
        .map(|h| quote_csv_field(&h))
        .collect();
    text.push_str(&headers.join(","));
    text.push('\n');
    for (i, row) in app.rows.iter().enumerate() {
        let mut cells: Vec<String> = Vec::with_capacity(row.len() + 1);
        for cell in row {
            cells.push(quote_csv_field(&cell_to_text(cell)));
        }
        let id_text = app.ids.get(i).copied().unwrap_or(i as u64).to_string();
        cells.push(quote_csv_field(&id_text));
        text.push_str(&cells.join(","));
        text.push('\n');
    }
    std::fs::write(path, text)
        .map_err(|e| LeapError::Storage(format!("cannot write {}: {e}", path.display())))?;
    Ok(())
}

/// Render one cell as the string form the CSV export writes.
fn cell_to_text(cell: &CellValue) -> String {
    match cell {
        CellValue::Null => String::new(),
        CellValue::Float(v) => format!("{v}"),
        CellValue::Int(v) => format!("{v}"),
        CellValue::Text(s) => s.clone(),
    }
}

fn quote_csv_field(field: &str) -> String {
    if field.contains('"') || field.contains(',') || field.contains('\n') || field.contains('\r') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn parse_id_cell(cell: &Option<String>) -> Result<u64, LeapError> {
    match cell {
        Some(s) => s.trim().parse::<u64>().map_err(|e| {
            LeapError::Parse(format!("invalid stable id cell {s:?}: {e}"))
        }),
        None => Err(LeapError::Parse("missing stable id cell".to_string())),
    }
}

fn parse_cell_text(raw: &str) -> CellValue {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return CellValue::Null;
    }
    let is_int_shape = if let Some(rest) = trimmed.strip_prefix('-') {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
    } else {
        trimmed.chars().all(|c| c.is_ascii_digit())
    };
    if is_int_shape {
        if let Ok(v) = trimmed.parse::<i64>() {
            return CellValue::Int(v);
        }
    }
    if let Ok(v) = trimmed.parse::<f64>() {
        if v.is_finite() {
            return CellValue::Float(v);
        }
    }
    CellValue::Text(trimmed.to_string())
}

fn cell_as_f64(cell: CellValue) -> Option<f64> {
    match cell {
        CellValue::Float(v) => v.is_finite().then_some(v),
        CellValue::Int(v) => Some(v as f64),
        CellValue::Text(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            let v: f64 = t.parse().ok()?;
            v.is_finite().then_some(v)
        }
        CellValue::Null => None,
    }
}

fn compare_cells(a: Option<&CellValue>, b: Option<&CellValue>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let a = a.cloned();
    let b = b.cloned();
    match (a, b) {
        (Some(CellValue::Null), Some(CellValue::Null)) | (None, None) => Ordering::Equal,
        (Some(CellValue::Null), _) => Ordering::Less,
        (_, Some(CellValue::Null)) => Ordering::Greater,
        (Some(CellValue::Float(a)), Some(CellValue::Float(b))) => {
            a.partial_cmp(&b).unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Int(a)), Some(CellValue::Int(b))) => a.cmp(&b),
        (Some(CellValue::Float(a)), Some(CellValue::Int(b))) => {
            a.partial_cmp(&(b as f64)).unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Int(a)), Some(CellValue::Float(b))) => {
            (a as f64).partial_cmp(&b).unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Text(a)), Some(CellValue::Text(b))) => a.cmp(&b),
        (Some(CellValue::Float(a)), Some(CellValue::Text(b))) => {
            a.partial_cmp(&cell_as_f64(CellValue::Text(b.clone())).unwrap_or(f64::NAN))
                .unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Text(a)), Some(CellValue::Float(b))) => {
            b.partial_cmp(&cell_as_f64(CellValue::Text(a.clone())).unwrap_or(f64::NAN))
                .unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Int(a)), Some(CellValue::Text(b))) => {
            (a as f64)
                .partial_cmp(&cell_as_f64(CellValue::Text(b.clone())).unwrap_or(f64::NAN))
                .unwrap_or(Ordering::Equal)
        }
        (Some(CellValue::Text(a)), Some(CellValue::Int(b))) => {
            (b as f64)
                .partial_cmp(&cell_as_f64(CellValue::Text(a.clone())).unwrap_or(f64::NAN))
                .unwrap_or(Ordering::Equal)
        }
        _ => Ordering::Equal,
    }
}

fn diagnostics_from_residual(d: &leap_stats::diagnostics::ResidualDiagnostics) -> leap_core::DiagnosticsResult {
    let mut residuals: Vec<f64> = d.rows.iter().map(|r| r.raw_residual).collect();
    let n = residuals.len().max(1);
    let mean = residuals.iter().copied().sum::<f64>() / residuals.len().max(1) as f64;
    for r in residuals.iter_mut() {
        *r -= mean;
    }
    let var = residuals.iter().map(|r| r * r).sum::<f64>() / n as f64;
    let sd = var.sqrt();
    let mean_abs = residuals.iter().map(|r| r.abs()).sum::<f64>() / n as f64;
    let skew = if var > 0.0 {
        let m3 = residuals.iter().map(|r| r * r * r).sum::<f64>() / n as f64;
        m3 / (var.powf(1.5))
    } else {
        0.0
    };
    let kurtosis = if var > 0.0 {
        let m4 = residuals.iter().map(|r| r * r * r * r).sum::<f64>() / n as f64;
        m4 / (var * var)
    } else {
        0.0
    };
    leap_core::DiagnosticsResult {
        n_used: d.n_used,
        mean_residual: mean,
        residual_sd: sd,
        skewness: skew,
        kurtosis,
        mean_abs_residual: mean_abs,
    }
}

fn build_profiler_grid(
    xs: &[f64],
    ys: &[f64],
    x_col: &str,
    bin_count: usize,
) -> leap_core::ProfilerGrid {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &x in xs {
        if x < lo {
            lo = x;
        }
        if x > hi {
            hi = x;
        }
    }
    if !lo.is_finite() || !hi.is_finite() || lo >= hi {
        return leap_core::ProfilerGrid::default();
    }
    let step = (hi - lo) / bin_count as f64;
    let mut slices = Vec::new();
    let mut factor_order = Vec::new();
    for i in 0..bin_count {
        let bin_lo = lo + i as f64 * step;
        let bin_hi = if i + 1 == bin_count { hi } else { lo + (i + 1) as f64 * step };
        let pairs: Vec<(f64, f64)> = xs
            .iter()
            .zip(ys.iter())
            .map(|(&x, &y)| (x, y))
            .filter(|&(x, _)| x >= bin_lo && (i + 1 == bin_count || x < bin_hi))
            .collect();
        if pairs.is_empty() {
            continue;
        }
        let mean_y = pairs.iter().map(|&(_, y)| y).sum::<f64>() / pairs.len() as f64;
        let var = pairs.iter().map(|&(_, y)| (y - mean_y).powi(2)).sum::<f64>() / pairs.len() as f64;
        let sd = var.sqrt();
        factor_order.push(x_col.to_string());
        slices.push(leap_core::ProfilerSlice {
            factor: x_col.to_string(),
            level: format!("{x_col}\u{2265}{bin_lo:.2},{bin_hi:.2})"),
            mean: mean_y,
            sd,
            n: pairs.len(),
        });
    }
    leap_core::ProfilerGrid { slices, factor_order }
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn write_sample_csv(dir: &Path) -> PathBuf {
        let path = dir.join("data.csv");
        std::fs::write(&path, "x,y\n1.0,2.0\n2.0,4.0\n3.0,6.0\n").unwrap();
        path
    }

    #[test]
    fn import_csv_populates_grid_and_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert_eq!(app.rows().len(), 3);
        assert_eq!(app.columns().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["x", "y"]);
        assert_eq!(app.ids(), &[0u64, 1, 2]);
        assert!(app.is_ready());
    }

    #[test]
    fn edit_cell_round_trips_through_undo_and_redo() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert!(app.edit_cell(0, "x", "3.5").unwrap());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 3.5).abs() < 1e-12));
        assert!(app.undo());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 1.0).abs() < 1e-12));
        assert!(app.redo());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 3.5).abs() < 1e-12));
    }

    #[test]
    fn fit_ols_populates_analysis_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        let report = app.fit_ols("x", "y").unwrap();
        assert_eq!(report.n_used, 3);
        assert!(report.coefficients.len() >= 2);
        assert!(app.analysis().result.is_some());
    }

    #[test]
    fn csv_parser_handles_quotes_and_empty_cells() {
        let text = "a,b\n\"1,5\",y\n,\n";
        let out = parse_csv_text(text).unwrap();
        assert_eq!(out.headers, vec!["a", "b"]);
        assert_eq!(out.rows[0][0].as_deref(), Some("1,5"));
        assert_eq!(out.rows[0][1].as_deref(), Some("y"));
        assert_eq!(out.rows[1][0], None);
        assert_eq!(out.rows[1][1], None);
    }

    #[test]
    fn g5_launch_platforms_report_not_wired() {
        let mut app = LeapApp::new();
        for platform in [
            AnalysisPlatform::DoeDesigner,
            AnalysisPlatform::SpcControlChart,
            AnalysisPlatform::ProcessCapability,
            AnalysisPlatform::GageRr,
            AnalysisPlatform::ReliabilitySurvival,
            AnalysisPlatform::MixedModels,
            AnalysisPlatform::TimeSeriesDsp,
            AnalysisPlatform::BayesianInference,
            AnalysisPlatform::PluginRunner,
        ] {
            let request = LaunchRequest {
                platform,
                y: Vec::new(),
                x: Vec::new(),
                by: Vec::new(),
                weight: None,
                freq: None,
            };
            let err = app.run_launch(request).unwrap_err();
            assert!(matches!(err, LeapError::InvalidInput(_)));
        }
    }
}
