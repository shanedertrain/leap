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
use std::time::{SystemTime, UNIX_EPOCH};

use egui::Context;
use leap_core::{
    CellValue, ColumnMeta, DatasetVersion, EditOp, LeapError, ModelingType, RowId, SelectionSet,
    Units,
};
use leap_data::history::History;
use leap_data::project::{AnalysisRecord, CrashPoint, Project, ProjectStore, SelectionRecord};
use leap_data::query::SortOrder;

pub mod analysis;
pub mod grid;
pub mod launch;
pub mod plots;
pub mod report;
pub mod sidebar;
pub mod workspace;

pub use analysis::AnalysisState;
pub use grid::Grid;
pub use plots::{LinkedPlots, ScatterPoint};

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
        }
    }

    // ── accessors ─────────────────────────────────────────────────────────

    pub fn title(&self) -> &'static str {
        "Leap"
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
        self.linked.selection = sel;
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
        egui::TopBottomPanel::top("leap_chrome").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Leap");
                ui.separator();
                ui.weak(if self.is_ready() {
                    format!(
                        "{} rows · v{} · {} cols",
                        self.rows.len(),
                        self.version().0,
                        self.columns.len()
                    )
                } else {
                    "no data — import a CSV or Parquet file".to_string()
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

        if !self.is_ready() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(140.0);
                    ui.heading("Leap — no data imported");
                    ui.weak("Import a CSV or Parquet file to start the vertical slice.");
                });
            });
            return;
        }

        egui::SidePanel::left("left_panel")
            .resizable(true)
            .default_width(340.0)
            .show(ctx, |ui| {
                ui.heading("Linked plots");
                let data_cols: Vec<&str> = self.x_col.as_deref().into_iter().collect();
                let _ = data_cols;
                let points = self.plot_points();
                let linked = &mut self.linked;
                linked.render(ui, &points, 12);
            });

        egui::SidePanel::right("right_panel")
            .resizable(true)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.heading("Analysis");
                self.analysis.current_version = self.version();
                analysis::show(ui, &mut self.analysis);
            });

        egui::CentralPanel::default().show(ctx, |_ui| {
            self.grid.ui(ctx);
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
}
