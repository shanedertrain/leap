//! Leap canonical shared domain types (GPL-3.0-or-later).
//!
//! These types are the shared contract between leap-data, leap-stats, leap-plot,
//! leap-cli and leap-app. They are data-only: no IO, no global state, no GUI
//! coupling. All data structs derive `Debug, Clone, PartialEq, Serialize, Deserialize`.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub mod ipc;
pub mod row_bitmap;

pub use row_bitmap::CompactRowStates;

// ---------------------------------------------------------------------------
// Identity newtypes
// ---------------------------------------------------------------------------

/// Stable logical row identity within a dataset. Never reused after deletion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RowId(pub u64);

impl fmt::Display for RowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Immutable snapshot identity for a dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DatasetVersion(pub u64);

impl fmt::Display for DatasetVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

// ---------------------------------------------------------------------------
// Column descriptors
// ---------------------------------------------------------------------------

/// Modeling type of a logical column (per DATA_MODEL.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelingType {
    Continuous,
    Nominal,
    Ordinal,
}

/// Physical unit annotation. `None` means "no unit declared" (not an error).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Units(pub Option<String>);

impl Units {
    pub fn new(unit: impl Into<String>) -> Self {
        Self(Some(unit.into()))
    }

    pub fn none() -> Self {
        Self(None)
    }

    pub fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl From<&str> for Units {
    fn from(s: &str) -> Self {
        Self(Some(s.to_string()))
    }
}

/// Logical column metadata. Values remain at original precision; formatting is not stored here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnMeta {
    pub name: String,
    pub modeling_type: ModelingType,
    pub units: Units,
    pub nullable: bool,
}

// ---------------------------------------------------------------------------
// Cell values
// ---------------------------------------------------------------------------

/// Typed scalar cell value. Null is explicit; NaN never appears in `Float` values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CellValue {
    Float(f64),
    Int(i64),
    Text(String),
    Null,
}

// ---------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------

/// Explicit set of selected row IDs. Never encodes "implicit exclusion": an
/// empty selection means "no rows selected", not "all other rows excluded".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionSet {
    /// Explicit membership; sorted, deduplicated by construction.
    ids: BTreeSet<RowId>,
}

impl SelectionSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_ids<I: IntoIterator<Item = RowId>>(ids: I) -> Self {
        Self { ids: ids.into_iter().collect() }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, id: RowId) -> bool {
        self.ids.contains(&id)
    }

    /// Toggle membership; returns the new membership state (true = now selected).
    pub fn toggle(&mut self, id: RowId) -> bool {
        if self.ids.remove(&id) {
            false
        } else {
            self.ids.insert(id);
            true
        }
    }

    /// Replace the whole selection with the given IDs (deduplicated, sorted).
    pub fn replace<I: IntoIterator<Item = RowId>>(&mut self, ids: I) {
        self.ids = ids.into_iter().collect();
    }

    /// Iterate over the selected IDs in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = RowId> + '_ {
        self.ids.iter().copied()
    }

    pub fn contains_all<I: IntoIterator<Item = RowId>>(&self, ids: I) -> bool {
        ids.into_iter().all(|id| self.ids.contains(&id))
    }
}

// ---------------------------------------------------------------------------
// Edit operations
// ---------------------------------------------------------------------------

/// A versioned edit with its before/after payloads (for undo/redo and audit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EditOp {
    /// Set a single cell value. `col` is the column name.
    SetCell {
        row_id: RowId,
        col: String,
        old: Option<CellValue>,
        new: CellValue,
    },
    /// Change exclusion state (row excluded from analysis). `old`/`new` are the
    /// previous/next exclusion status.
    SetExcluded {
        row_id: RowId,
        old: bool,
        new: bool,
    },
    /// Change column metadata. `col` is the column name.
    SetColumnMeta {
        col: String,
        old: ColumnMeta,
        new: ColumnMeta,
    },
}

// ---------------------------------------------------------------------------
// Cancellation
// ---------------------------------------------------------------------------

/// Shared cancellation flag for long-running jobs. Clone-cheap (Arc), atomic.
#[derive(Debug, Clone)]
pub struct CancelToken(Arc<AtomicBool>);

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// Signal cancellation to all clones of this token.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Return `Err(LeapError::Cancelled)` if cancellation was requested.
    pub fn check(&self) -> Result<(), LeapError> {
        if self.is_cancelled() {
            Err(LeapError::Cancelled)
        } else {
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Canonical error type shared by all Leap crates.
#[derive(Debug, thiserror::Error)]
pub enum LeapError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("schema error: {0}")]
    Schema(String),
    #[error("numerical error: {0}")]
    Numerical(String),
    #[error("insufficient data: {0}")]
    InsufficientData(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("formula error: {0}")]
    FormulaError(String),
    #[error("convergence failure: {0}")]
    ConvergenceFailure(String),
}

// ---------------------------------------------------------------------------
// OLS regression
// ---------------------------------------------------------------------------

/// Request to fit an OLS model. Scope is recorded explicitly: either all
/// eligible rows or an explicit selected subset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OlsRequest {
    pub dataset_version: DatasetVersion,
    pub x_col: String,
    pub y_col: String,
    pub selected_only: bool,
    #[serde(default)]
    pub selection: Option<SelectionSet>,
    #[serde(default = "default_true")]
    pub intercept: bool,
}

fn default_true() -> bool {
    true
}

/// One fitted coefficient line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoefficientRow {
    pub name: String,
    pub estimate: f64,
    pub std_error: f64,
    pub t_stat: f64,
    pub p_value: f64,
}

/// OLS result, carrying the identity of the data it was fitted on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OlsResult {
    pub dataset_version: DatasetVersion,
    pub n_used: usize,
    pub selected_only: bool,
    pub coefficients: Vec<CoefficientRow>,
    pub r_squared: f64,
    pub residual_sd: f64,
    pub rss: f64,
    pub tss: f64,
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Residual diagnostics for an OLS-like fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticsResult {
    pub n_used: usize,
    pub mean_residual: f64,
    pub residual_sd: f64,
    pub skewness: f64,
    pub kurtosis: f64,
    pub mean_abs_residual: f64,
}

// ---------------------------------------------------------------------------
// Profiler
// ---------------------------------------------------------------------------

/// One profiler slice: a factor level and the response summary at that level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfilerSlice {
    pub factor: String,
    pub level: String,
    pub mean: f64,
    pub sd: f64,
    pub n: usize,
}

/// An ordered set of profiler slices, one per factor (grouped in column order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ProfilerGrid {
    pub slices: Vec<ProfilerSlice>,
    pub factor_order: Vec<String>,
}

// ---------------------------------------------------------------------------
// Descriptives / histogram
// ---------------------------------------------------------------------------

/// Descriptive statistics over a single numeric column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DescriptivesResult {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub min: f64,
    pub max: f64,
    pub median: f64,
    pub q1: f64,
    pub q3: f64,
    pub skewness: f64,
    pub kurtosis: f64,
}

/// A histogram bin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistogramBin {
    pub x_start: f64,
    pub x_end: f64,
    pub count: u64,
}

// ---------------------------------------------------------------------------
// ANOVA
// ---------------------------------------------------------------------------

/// Result of a one-way ANOVA over groups.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnovaResult {
    pub k: usize,
    pub groups: Vec<Vec<f64>>,
    pub df_between: i64,
    pub df_within: i64,
    pub ss_between: f64,
    pub ss_within: f64,
    pub ms_between: f64,
    pub ms_within: f64,
    pub f_stat: f64,
    pub p_value: f64,
    pub r_squared: f64,
    pub residual_sd: f64,
}

impl AnovaResult {
    pub fn total_n(&self) -> usize {
        self.groups.iter().map(|g| g.len()).sum()
    }
}

// ---------------------------------------------------------------------------
// Plotting
// ---------------------------------------------------------------------------

/// Supported plot families (P0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlotKind {
    Scatter,
    Line,
    Bar,
    Histogram,
    Box,
    Qq,
}

/// Declarative, backend-neutral plot specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlotSpec {
    pub spec_version: u32,
    pub kind: PlotKind,
    pub x_col: String,
    #[serde(default)]
    pub y_col: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub x_label: Option<String>,
    #[serde(default)]
    pub y_label: Option<String>,
    /// Explicit selection scope; `None` means the full (eligible) dataset.
    #[serde(default)]
    pub selection: Option<SelectionSet>,
    /// Histogram bin count; ignored for other plot kinds.
    #[serde(default)]
    pub bins: Option<u32>,
    #[serde(default = "default_true")]
    pub legend: bool,
}

/// Axis-aligned rectangle used for brushing. Normalized on construction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BrushRect {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

impl BrushRect {
    pub fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        Self {
            x_min: x_min.min(x_max),
            x_max: x_min.max(x_max),
            y_min: y_min.min(y_max),
            y_max: y_min.max(y_max),
        }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x_min && x <= self.x_max && y >= self.y_min && y <= self.y_max
    }
}


// ---------------------------------------------------------------------------
// G4 Alpha & ADR-0006: row states, workspace profile, analysis roles, graphs
// ---------------------------------------------------------------------------

/// Per-row state flags (ADR-0006). Flags are non-coupled by default, with one
/// strict invariant: `selected` never implies `excluded`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowStateFlags {
    selected: bool,
    excluded: bool,
    hidden: bool,
    labeled: bool,
    /// Optional RGB color annotation.
    color: Option<[u8; 3]>,
    /// Optional marker glyph index.
    marker: Option<u8>,
}

#[derive(Serialize, Deserialize)]
struct RowStateFlagsRepr {
    selected: bool,
    excluded: bool,
    hidden: bool,
    labeled: bool,
    #[serde(default)]
    color: Option<[u8; 3]>,
    #[serde(default)]
    marker: Option<u8>,
}

impl RowStateFlags {
    /// Construct flags, enforcing the selected/excluded invariant.
    pub fn new(
        selected: bool,
        excluded: bool,
        hidden: bool,
        labeled: bool,
        color: Option<[u8; 3]>,
        marker: Option<u8>,
    ) -> Result<Self, LeapError> {
        let flags = Self { selected, excluded, hidden, labeled, color, marker };
        flags.validate()?;
        Ok(flags)
    }

    /// Check the strict invariant (selection never implies exclusion).
    pub fn validate(&self) -> Result<(), LeapError> {
        if self.selected && self.excluded {
            return Err(LeapError::InvalidInput(
                "selected rows cannot be excluded".to_string(),
            ));
        }
        Ok(())
    }

    pub fn is_selected(&self) -> bool {
        self.selected
    }

    pub fn is_excluded(&self) -> bool {
        self.excluded
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn is_labeled(&self) -> bool {
        self.labeled
    }

    pub fn color(&self) -> Option<[u8; 3]> {
        self.color
    }

    pub fn marker(&self) -> Option<u8> {
        self.marker
    }
}

impl Serialize for RowStateFlags {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        let repr = RowStateFlagsRepr {
            selected: self.selected,
            excluded: self.excluded,
            hidden: self.hidden,
            labeled: self.labeled,
            color: self.color,
            marker: self.marker,
        };
        repr.serialize(ser)
    }
}

impl<'de> Deserialize<'de> for RowStateFlags {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let repr = RowStateFlagsRepr::deserialize(de)?;
        Self::new(
            repr.selected,
            repr.excluded,
            repr.hidden,
            repr.labeled,
            repr.color,
            repr.marker,
        )
        .map_err(serde::de::Error::custom)
    }
}

/// Dual workspace profile (ADR-0006). Defaults to the Classic Workbench.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceProfile {
    #[default]
    ClassicWorkbench,
    ModernDocked,
}

/// Analysis platform (G4 Alpha).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisPlatform {
    Distribution,
    FitYByX,
    FitModel,
    Multivariate,
    Contingency,
    GraphBuilder,
    /// Design of Experiments (G5 Engineering Beta).
    DoeDesigner,
    /// Statistical Process Control: control charts (G5 Engineering Beta).
    SpcControlChart,
    /// Process capability analysis (G5 Engineering Beta).
    ProcessCapability,
    /// Gage R&R (repeatability & reproducibility) (G5 Engineering Beta).
    GageRr,
    /// Reliability / survival analysis (G5 Engineering Beta).
    ReliabilitySurvival,
    /// Mixed-effects models (G7).
    MixedModels,
    /// Time-series / DSP (G7).
    TimeSeriesDsp,
    /// Bayesian inference (G7).
    BayesianInference,
    /// Plugin runner (G7, ADR-0005).
    PluginRunner,
}

/// Role of a column in a role-based launch dialog (ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisRole {
    YResponse,
    XFactor,
    By,
    Weight,
    Freq,
    Color,
    Size,
    Wrap,
    Overlay,
}

/// Clean-room graph layer kind for the declarative Graph Builder (ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphLayer {
    Scatter,
    Line,
    Smooth,
    Box,
    Bar,
    Histogram,
    Violin,
}

// ---------------------------------------------------------------------------
// G5 Engineering Beta: DOE, desirability, reliability censoring
// ---------------------------------------------------------------------------

/// DOE factor type (continuous range or categorical levels).
///
/// Wire format matches the other contract enums in this crate (`snake_case`
/// variant names).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactorType {
    Continuous { low: f64, high: f64 },
    Categorical { levels: Vec<String> },
}

/// A DOE factor specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignFactor {
    pub name: String,
    pub units: Units,
    pub factor_type: FactorType,
}

/// One run of a DOE design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignRun {
    pub run_order: usize,
    pub std_order: usize,
    pub block: usize,
    pub is_center_point: bool,
    pub coded: Vec<f64>,
    pub natural: Vec<CellValue>,
}

/// A complete DOE design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignTable {
    pub design_name: String,
    pub factors: Vec<DesignFactor>,
    pub runs: Vec<DesignRun>,
    pub seed: u64,
}

/// Desirability optimization goal.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesirabilityGoal {
    Maximize,
    Minimize,
    Target { target: f64 },
}

/// Desirability specification for a single response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesirabilitySpec {
    pub response_name: String,
    pub goal: DesirabilityGoal,
    pub low: f64,
    pub high: f64,
    pub weight: f64,
    /// Lower indifference point (raw units).
    pub s: f64,
    /// Upper indifference point (raw units).
    pub t: f64,
}

/// Censoring kind for a single reliability observation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CensorKind {
    Uncensored,
    RightCensored,
    LeftCensored,
    IntervalCensored { lower: f64, upper: f64 },
}

/// One reliability observation with censoring information.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CensoredObs {
    pub time: f64,
    pub censor: CensorKind,
    pub weight: f64,
    pub group: Option<String>,
}

// ---------------------------------------------------------------------------
// G7 contracts: ADR-0005 Plugin types and Bayesian priors
// ---------------------------------------------------------------------------

/// Capability a plugin may request (ADR-0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    ReadTable,
    EmitTable,
    EmitMetrics,
}

/// Trust state of a plugin (ADR-0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrustState {
    Untrusted,
    TrustedPinned,
}

/// Plugin manifest (ADR-0005). `sha256` is the expected content hash of the
/// plugin command payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub command: String,
    pub args: Vec<String>,
    pub capabilities: Vec<PluginCapability>,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub sha256: String,
}

/// Plugin request (ADR-0005). Wire format is plain JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginRequest {
    pub protocol_version: u32,
    pub plugin_id: String,
    pub method: String,
    pub params: serde_json::Value,
    pub rows: Vec<Vec<CellValue>>,
    pub columns: Vec<String>,
}

/// Plugin response (ADR-0005). `table` carries optional emitted rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginResponse {
    pub ok: bool,
    pub metrics: serde_json::Value,
    pub table: Option<Vec<Vec<CellValue>>>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Bayesian prior over a model parameter (G7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BayesPrior {
    Normal { mean: f64, sd: f64 },
    HalfCauchy { scale: f64 },
    Beta { alpha: f64, beta: f64 },
    Gamma { shape: f64, rate: f64 },
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_str, to_string};

    fn roundtrip<T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(v: &T) {
        let json = to_string(v).unwrap();
        let back: T = from_str(&json).unwrap();
        assert_eq!(&back, v, "serde round-trip mismatch (json={json})");
        // Serialization must also be stable (idempotent key order etc.).
        let json2 = to_string(&back).unwrap();
        assert_eq!(json, json2);
    }

    fn sample_column_meta() -> ColumnMeta {
        ColumnMeta {
            name: "temperature".to_string(),
            modeling_type: ModelingType::Continuous,
            units: Units::new("°C"),
            nullable: true,
        }
    }

    #[test]
    fn newtypes_serde_roundtrip() {
        roundtrip(&RowId(42));
        roundtrip(&DatasetVersion(7));
    }

    #[test]
    fn modeling_type_serde_roundtrip() {
        for t in [ModelingType::Continuous, ModelingType::Nominal, ModelingType::Ordinal] {
            roundtrip(&t);
        }
        // Wire format is lowercase.
        assert_eq!(to_string(&ModelingType::Ordinal).unwrap(), "\"ordinal\"");
    }

    #[test]
    fn units_serde_roundtrip() {
        roundtrip(&Units(None));
        roundtrip(&Units(Some("kg".to_string())));
        assert_eq!(Units::new("m"), Units::from("m"));
        assert_eq!(Units::none().as_deref(), None);
        assert_eq!(Units::new("m").as_deref(), Some("m"));
    }

    #[test]
    fn column_meta_serde_roundtrip() {
        roundtrip(&sample_column_meta());
        let mut m = sample_column_meta();
        m.units = Units::none();
        m.nullable = false;
        m.modeling_type = ModelingType::Nominal;
        roundtrip(&m);
    }

    #[test]
    fn cell_value_serde_roundtrip() {
        for v in [
            CellValue::Float(1.5),
            CellValue::Int(-7),
            CellValue::Text("hi".to_string()),
            CellValue::Null,
        ] {
            roundtrip(&v);
        }
    }

    #[test]
    fn selection_set_serde_roundtrip() {
        let s = SelectionSet::from_ids([RowId(3), RowId(1), RowId(2), RowId(2)]);
        roundtrip(&s);
        let json = to_string(&s).unwrap();
        assert!(json.contains("\"ids\""));
    }

    #[test]
    fn selection_set_ops() {
        let mut s = SelectionSet::new();
        assert!(s.is_empty());
        assert_eq!(s.len(), 0);

        s.toggle(RowId(5));
        assert!(s.contains(RowId(5)));
        assert_eq!(s.len(), 1);
        assert!(!s.toggle(RowId(5)));
        assert!(!s.contains(RowId(5)));

        s.replace([RowId(2), RowId(8), RowId(3)]);
        assert_eq!(s.len(), 3);
        // Sorted ascending.
        let ids: Vec<RowId> = s.iter().collect();
        assert_eq!(ids, vec![RowId(2), RowId(3), RowId(8)]);
        assert!(s.contains_all([RowId(2), RowId(3)]));
        assert!(!s.contains_all([RowId(2), RowId(99)]));

        // Replace is additive-safe: deduplicates.
        s.replace([RowId(2), RowId(2), RowId(4)]);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn edit_op_serde_roundtrip() {
        let ops = vec![
            EditOp::SetCell {
                row_id: RowId(1),
                col: "x".to_string(),
                old: Some(CellValue::Float(1.0)),
                new: CellValue::Float(2.0),
            },
            EditOp::SetCell {
                row_id: RowId(2),
                col: "y".to_string(),
                old: None,
                new: CellValue::Null,
            },
            EditOp::SetExcluded { row_id: RowId(3), old: false, new: true },
            EditOp::SetColumnMeta {
                col: "x".to_string(),
                old: sample_column_meta(),
                new: ColumnMeta {
                    name: "x".to_string(),
                    modeling_type: ModelingType::Ordinal,
                    units: Units::none(),
                    nullable: false,
                },
            },
        ];
        roundtrip(&ops);
    }

    #[test]
    fn cancel_token_semantics() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        assert!(token.check().is_ok());
        let clone = token.clone();
        clone.cancel();
        assert!(token.is_cancelled());
        assert!(token.check().is_err());
        match token.check().unwrap_err() {
            LeapError::Cancelled => {}
            other => panic!("expected Cancelled, got {other:?}"),
        }
        // Clones share state.
        let other = CancelToken::new();
        assert!(!other.is_cancelled());
    }

    #[test]
    fn leap_error_display() {
        assert!(LeapError::Cancelled.to_string().contains("cancelled"));
        assert!(LeapError::Schema("bad".to_string()).to_string().contains("schema"));
        assert!(LeapError::InsufficientData("n/a".to_string()).to_string().contains("insufficient"));
        let io = LeapError::from(std::io::Error::new(std::io::ErrorKind::NotFound, "x"));
        assert!(io.to_string().contains("I/O"));
    }

    #[test]
    fn ols_types_serde_roundtrip() {
        let req = OlsRequest {
            dataset_version: DatasetVersion(3),
            x_col: "x".to_string(),
            y_col: "y".to_string(),
            selected_only: true,
            selection: Some(SelectionSet::from_ids([RowId(1), RowId(2)])),
            intercept: true,
        };
        roundtrip(&req);
        let req2 = OlsRequest { selection: None, intercept: true, selected_only: false, dataset_version: DatasetVersion(1), x_col: "a".into(), y_col: "b".into() };
        roundtrip(&req2);

        let coef = CoefficientRow {
            name: "intercept".to_string(),
            estimate: 1.5,
            std_error: 0.4,
            t_stat: 3.75,
            p_value: 0.001,
        };
        roundtrip(&coef);

        let res = OlsResult {
            dataset_version: DatasetVersion(3),
            n_used: 12,
            selected_only: true,
            coefficients: vec![coef],
            r_squared: 0.95,
            residual_sd: 0.1,
            rss: 1.2,
            tss: 24.0,
        };
        roundtrip(&res);
    }

    #[test]
    fn diagnostics_profiler_descriptive_histogram_serde_roundtrip() {
        roundtrip(&DiagnosticsResult {
            n_used: 10,
            mean_residual: 0.01,
            residual_sd: 0.2,
            skewness: 0.3,
            kurtosis: 1.1,
            mean_abs_residual: 0.15,
        });
        roundtrip(&ProfilerSlice {
            factor: "temp".to_string(),
            level: "low".to_string(),
            mean: 2.5,
            sd: 0.2,
            n: 8,
        });
        roundtrip(&ProfilerGrid {
            slices: vec![ProfilerSlice {
                factor: "temp".to_string(),
                level: "low".to_string(),
                mean: 2.5,
                sd: 0.2,
                n: 8,
            }],
            factor_order: vec!["temp".to_string()],
        });
        roundtrip(&DescriptivesResult {
            n: 5,
            mean: 1.0,
            sd: 2.0,
            min: -1.0,
            max: 3.0,
            median: 1.0,
            q1: 0.0,
            q3: 2.0,
            skewness: 0.1,
            kurtosis: 2.9,
        });
        roundtrip(&HistogramBin { x_start: 0.0, x_end: 1.0, count: 7 });
    }

    #[test]
    fn anova_result_serde_roundtrip() {
        let a = AnovaResult {
            k: 2,
            groups: vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0]],
            df_between: 1,
            df_within: 3,
            ss_between: 6.25,
            ss_within: 1.25,
            ms_between: 6.25,
            ms_within: 0.4166666667,
            f_stat: 15.0,
            p_value: 0.017,
            r_squared: 0.833,
            residual_sd: 0.6455,
        };
        roundtrip(&a);
        assert_eq!(a.total_n(), 5);
    }

    #[test]
    fn plot_types_serde_roundtrip() {
        for kind in [
            PlotKind::Scatter,
            PlotKind::Line,
            PlotKind::Bar,
            PlotKind::Histogram,
            PlotKind::Box,
            PlotKind::Qq,
        ] {
            roundtrip(&kind);
        }
        let spec = PlotSpec {
            spec_version: 1,
            kind: PlotKind::Histogram,
            x_col: "x".to_string(),
            y_col: None,
            title: Some("dist".to_string()),
            x_label: Some("x".to_string()),
            y_label: None,
            selection: Some(SelectionSet::from_ids([RowId(1)])),
            bins: Some(20),
            legend: true,
        };
        roundtrip(&spec);
        // Minimal spec: defaults apply.
        let minimal: PlotSpec =
            from_str("{\"spec_version\":1,\"kind\":\"scatter\",\"x_col\":\"x\"}").unwrap();
        assert_eq!(minimal.kind, PlotKind::Scatter);
        assert_eq!(minimal.bins, None);
        assert!(minimal.legend);

        let rect = BrushRect::new(10.0, 2.0, 5.0, -1.0);
        assert_eq!(rect, BrushRect { x_min: 2.0, x_max: 10.0, y_min: -1.0, y_max: 5.0 });
        assert!(rect.contains(5.0, 0.0));
        assert!(!rect.contains(1.0, 0.0));
        roundtrip(&rect);
    }

    #[test]
    fn row_state_flags_invariant_and_serde() {
        // Default is inert.
        let def = RowStateFlags::default();
        assert!(!def.is_selected() && !def.is_excluded() && !def.is_hidden() && !def.is_labeled());
        assert_eq!(def.color(), None);
        assert_eq!(def.marker(), None);
        roundtrip(&def);

        // Valid flags round-trip.
        let flags = RowStateFlags::new(true, false, true, false, Some([10, 20, 30]), Some(2)).unwrap();
        roundtrip(&flags);

        // Selected implies not excluded.
        assert!(RowStateFlags::new(true, true, false, false, None, None).is_err());
        assert!(!RowStateFlags::default().is_selected());

        // Invalid JSON must be rejected at deserialize time.
        let bad = r#"{"selected":true,"excluded":true,"hidden":false,"labeled":false}"#;
        let parsed: Result<RowStateFlags, _> = from_str(bad);
        assert!(parsed.is_err());

        // Explicitly-invalid value cannot round-trip.
        let json = to_string(&flags).unwrap();
        assert!(json.contains("\"selected\":true"));
    }

    #[test]
    fn workspace_profile_default_and_serde() {
        assert_eq!(WorkspaceProfile::default(), WorkspaceProfile::ClassicWorkbench);
        roundtrip(&WorkspaceProfile::ClassicWorkbench);
        roundtrip(&WorkspaceProfile::ModernDocked);
        assert_eq!(to_string(&WorkspaceProfile::ModernDocked).unwrap(), "\"modern_docked\"");
    }

    #[test]
    fn analysis_platform_and_roles_serde() {
        for p in [
            AnalysisPlatform::Distribution,
            AnalysisPlatform::FitYByX,
            AnalysisPlatform::FitModel,
            AnalysisPlatform::Multivariate,
            AnalysisPlatform::Contingency,
            AnalysisPlatform::GraphBuilder,
        ] {
            roundtrip(&p);
        }
        assert_eq!(to_string(&AnalysisPlatform::FitYByX).unwrap(), "\"fit_y_by_x\"");
        for r in [
            AnalysisRole::YResponse,
            AnalysisRole::XFactor,
            AnalysisRole::By,
            AnalysisRole::Weight,
            AnalysisRole::Freq,
            AnalysisRole::Color,
            AnalysisRole::Size,
            AnalysisRole::Wrap,
            AnalysisRole::Overlay,
        ] {
            roundtrip(&r);
        }
        assert_eq!(to_string(&AnalysisRole::YResponse).unwrap(), "\"y_response\"");
    }

    #[test]
    fn graph_layer_serde() {
        for l in [
            GraphLayer::Scatter,
            GraphLayer::Line,
            GraphLayer::Smooth,
            GraphLayer::Box,
            GraphLayer::Bar,
            GraphLayer::Histogram,
            GraphLayer::Violin,
        ] {
            roundtrip(&l);
        }
        assert_eq!(to_string(&GraphLayer::Violin).unwrap(), "\"violin\"");
    }

    #[test]
    fn leap_error_g4_variants_display() {
        assert!(LeapError::FormulaError("bad formula".to_string()).to_string().contains("formula"));
        assert!(LeapError::ConvergenceFailure("did not converge".to_string()).to_string().contains("convergence"));
    }

    #[test]
    fn g5_doe_types_serde_roundtrip() {
        let factors = vec![
            DesignFactor {
                name: "temperature".to_string(),
                units: Units::new("°C"),
                factor_type: FactorType::Continuous { low: 20.0, high: 80.0 },
            },
            DesignFactor {
                name: "agitation".to_string(),
                units: Units::none(),
                factor_type: FactorType::Categorical { levels: vec!["low".to_string(), "high".to_string()] },
            },
        ];
        let runs = vec![
            DesignRun {
                run_order: 1,
                std_order: 1,
                block: 1,
                is_center_point: false,
                coded: vec![-1.0, 1.0],
                natural: vec![CellValue::Float(20.0), CellValue::Text("low".to_string())],
            },
            DesignRun {
                run_order: 5,
                std_order: 2,
                block: 1,
                is_center_point: true,
                coded: vec![0.0, 0.0],
                natural: vec![CellValue::Float(50.0), CellValue::Text("high".to_string())],
            },
        ];
        let table = DesignTable {
            design_name: "2^2 factorial".to_string(),
            factors,
            runs,
            seed: 42,
        };
        roundtrip(&table);
        // Wire format checks.
        assert_eq!(to_string(&FactorType::Continuous { low: 1.0, high: 2.0 }).unwrap(), "{\"continuous\":{\"low\":1.0,\"high\":2.0}}");
        assert_eq!(to_string(&FactorType::Categorical { levels: vec!["a".to_string()] }).unwrap(), "{\"categorical\":{\"levels\":[\"a\"]}}");
    }

    #[test]
    fn g5_desirability_types_serde_roundtrip() {
        for goal in [
            DesirabilityGoal::Maximize,
            DesirabilityGoal::Minimize,
            DesirabilityGoal::Target { target: 5.0 },
        ] {
            roundtrip(&goal);
        }
        assert_eq!(to_string(&DesirabilityGoal::Maximize).unwrap(), "\"maximize\"");
        assert_eq!(to_string(&DesirabilityGoal::Target { target: 5.0 }).unwrap(), "{\"target\":{\"target\":5.0}}");
        let spec = DesirabilitySpec {
            response_name: "yield".to_string(),
            goal: DesirabilityGoal::Target { target: 95.0 },
            low: 80.0,
            high: 110.0,
            weight: 2.0,
            s: 85.0,
            t: 105.0,
        };
        roundtrip(&spec);
    }

    #[test]
    fn g5_censoring_types_serde_roundtrip() {
        for censor in [
            CensorKind::Uncensored,
            CensorKind::RightCensored,
            CensorKind::LeftCensored,
            CensorKind::IntervalCensored { lower: 10.0, upper: 20.0 },
        ] {
            roundtrip(&censor);
        }
        assert_eq!(to_string(&CensorKind::RightCensored).unwrap(), "\"right_censored\"");
        assert_eq!(to_string(&CensorKind::IntervalCensored { lower: 1.0, upper: 2.0 }).unwrap(), "{\"interval_censored\":{\"lower\":1.0,\"upper\":2.0}}");
        let obs = CensoredObs {
            time: 12.5,
            censor: CensorKind::RightCensored,
            weight: 1.0,
            group: Some("batch-A".to_string()),
        };
        roundtrip(&obs);
        let obs2 = CensoredObs { time: 3.0, censor: CensorKind::Uncensored, weight: 2.5, group: None };
        roundtrip(&obs2);
    }

    #[test]
    fn analysis_platform_g5_variants_exhaustive() {
        let all = [
            AnalysisPlatform::Distribution,
            AnalysisPlatform::FitYByX,
            AnalysisPlatform::FitModel,
            AnalysisPlatform::Multivariate,
            AnalysisPlatform::Contingency,
            AnalysisPlatform::GraphBuilder,
            AnalysisPlatform::DoeDesigner,
            AnalysisPlatform::SpcControlChart,
            AnalysisPlatform::ProcessCapability,
            AnalysisPlatform::GageRr,
            AnalysisPlatform::ReliabilitySurvival,
            AnalysisPlatform::MixedModels,
            AnalysisPlatform::TimeSeriesDsp,
            AnalysisPlatform::BayesianInference,
            AnalysisPlatform::PluginRunner,
        ];
        // Exhaustive match: any new variant must be handled here.
        let names: Vec<&'static str> = all.iter().map(|p| match p {
            AnalysisPlatform::Distribution => "distribution",
            AnalysisPlatform::FitYByX => "fit_y_by_x",
            AnalysisPlatform::FitModel => "fit_model",
            AnalysisPlatform::Multivariate => "multivariate",
            AnalysisPlatform::Contingency => "contingency",
            AnalysisPlatform::GraphBuilder => "graph_builder",
            AnalysisPlatform::DoeDesigner => "doe_designer",
            AnalysisPlatform::SpcControlChart => "spc_control_chart",
            AnalysisPlatform::ProcessCapability => "process_capability",
            AnalysisPlatform::GageRr => "gage_rr",
            AnalysisPlatform::ReliabilitySurvival => "reliability_survival",
            AnalysisPlatform::MixedModels => "mixed_models",
            AnalysisPlatform::TimeSeriesDsp => "time_series_dsp",
            AnalysisPlatform::BayesianInference => "bayesian_inference",
            AnalysisPlatform::PluginRunner => "plugin_runner",
        }).collect();
        for (p, n) in all.iter().zip(names.iter()) {
            roundtrip(p);
            assert_eq!(to_string(p).unwrap(), format!("\"{n}\""));
        }
    }

    #[test]
    fn g7_plugin_types_serde_roundtrip() {
        for c in [PluginCapability::ReadTable, PluginCapability::EmitTable, PluginCapability::EmitMetrics] {
            roundtrip(&c);
        }
        for t in [PluginTrustState::Untrusted, PluginTrustState::TrustedPinned] {
            roundtrip(&t);
        }
        assert_eq!(to_string(&PluginCapability::ReadTable).unwrap(), "\"read_table\"");
        assert_eq!(to_string(&PluginTrustState::TrustedPinned).unwrap(), "\"trusted_pinned\"");

        let manifest = PluginManifest {
            id: "plugin.example.echo".to_string(),
            name: "Example Echo".to_string(),
            version: "1.0.0".to_string(),
            command: "/usr/bin/echo-plugin".to_string(),
            args: vec!["--mode".to_string(), "batch".to_string()],
            capabilities: vec![PluginCapability::ReadTable, PluginCapability::EmitTable],
            timeout_ms: 5000,
            max_output_bytes: 1_048_576,
            sha256: "0".repeat(64),
        };
        roundtrip(&manifest);

        let request = PluginRequest {
            protocol_version: 1,
            plugin_id: "plugin.example.echo".to_string(),
            method: "run".to_string(),
            params: serde_json::json!({"flag": true, "n": 3}),
            rows: vec![
                vec![CellValue::Float(1.5), CellValue::Text("a".to_string())],
                vec![CellValue::Int(2), CellValue::Null],
            ],
            columns: vec!["x".to_string(), "y".to_string()],
        };
        roundtrip(&request);

        let response = PluginResponse {
            ok: true,
            metrics: serde_json::json!({"elapsed_ms": 12}),
            table: Some(vec![vec![CellValue::Float(3.5)]]),
            warnings: vec!["degraded".to_string()],
            error: None,
        };
        roundtrip(&response);
        let failed = PluginResponse {
            ok: false,
            metrics: serde_json::json!({}),
            table: None,
            warnings: Vec::new(),
            error: Some("boom".to_string()),
        };
        roundtrip(&failed);
    }

    #[test]
    fn g7_bayes_prior_serde_roundtrip() {
        for prior in [
            BayesPrior::Normal { mean: 0.0, sd: 1.0 },
            BayesPrior::HalfCauchy { scale: 2.5 },
            BayesPrior::Beta { alpha: 2.0, beta: 5.0 },
            BayesPrior::Gamma { shape: 3.0, rate: 1.5 },
        ] {
            roundtrip(&prior);
        }
        assert_eq!(to_string(&BayesPrior::HalfCauchy { scale: 1.0 }).unwrap(), "{\"half_cauchy\":{\"scale\":1.0}}");
        assert_eq!(to_string(&BayesPrior::Beta { alpha: 1.0, beta: 2.0 }).unwrap(), "{\"beta\":{\"alpha\":1.0,\"beta\":2.0}}");
    }
}
