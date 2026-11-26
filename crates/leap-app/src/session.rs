//! LEAP single-file workspace session format (`.leapw`, GPL-3.0-or-later).
//!
//! Clean-room contract (ADR-0006): versioned, deterministic, Git-friendly JSON
//! referencing an external dataset via portable relative paths while capturing
//! analysis reports, Graph Builder state, row states, formulas, sidebar
//! scripts, engineering panel selections, and workspace UI preferences.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::sidebar::TableScript;
use crate::workspace::WorkspaceConfig;

/// Format identifier written to the `"format"` field of every `.leapw` file.
pub const WORKSPACE_FORMAT: &str = "leap-workspace";

/// Current schema version for `.leapw` workspace files.
pub const WORKSPACE_SCHEMA_VERSION: u32 = 1;

/// Canonical file extension for LEAP workspace files (without leading dot).
pub const WORKSPACE_EXTENSION: &str = "leapw";

/// Default layout mode for floating report windows.
const DEFAULT_REPORT_LAYOUT: &str = "cascade";

/// Default layer identifier for the Graph Builder panel.
const DEFAULT_GRAPH_LAYER: &str = "scatter";

/// Maximum prefix bytes inspected when sniffing a non-`.leapw` file header.
const PEEK_HEADER_BYTES: usize = 1024;

/// Per-process monotonic counter to prevent temp-file collisions across threads.
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

fn default_true() -> bool {
    true
}

fn default_report_layout() -> String {
    DEFAULT_REPORT_LAYOUT.to_string()
}

fn default_graph_layer() -> String {
    DEFAULT_GRAPH_LAYER.to_string()
}

/// Returns `true` if `path` has the `.leapw` extension (case-insensitive).
///
/// Does not require the path to exist on disk.
#[must_use]
pub fn has_workspace_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(WORKSPACE_EXTENSION))
}

/// Returns `true` if `path` points to an existing file that is a LEAP workspace.
///
/// Matches any existing regular file with a `.leapw` extension (case-insensitive),
/// or any existing JSON file whose opening bytes declare the `"leap-workspace"`
/// format identifier.
#[must_use]
pub fn is_workspace_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if has_workspace_extension(path) {
        return true;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; PEEK_HEADER_BYTES];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    if n == 0 {
        return false;
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let trimmed = head.trim_start_matches('\u{feff}').trim_start();
    trimmed.starts_with('{') && trimmed.contains(WORKSPACE_FORMAT)
}

/// Complete serialized LEAP workspace document (`.leapw`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceFile {
    pub format: String,
    pub schema_version: u32,
    pub dataset: DatasetRef,
    #[serde(default)]
    pub columns: Vec<ColumnOverride>,
    #[serde(default)]
    pub formulas: Vec<FormulaSpec>,
    #[serde(default)]
    pub sort_view: Option<SortViewSpec>,
    #[serde(default)]
    pub filter_view: Option<FilterViewSpec>,
    #[serde(default)]
    pub row_states: RowStatesSpec,
    #[serde(default)]
    pub sidebar: SidebarSpec,
    #[serde(default)]
    pub reports: Vec<ReportWindowSpec>,
    #[serde(default = "default_report_layout")]
    pub report_layout: String,
    #[serde(default)]
    pub focused_report_index: Option<usize>,
    #[serde(default)]
    pub graph_builder: GraphBuilderSpec,
    #[serde(default)]
    pub engineering: EngineeringSpec,
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    #[serde(default)]
    pub modern_x_col: Option<String>,
    #[serde(default)]
    pub modern_y_col: Option<String>,
    #[serde(default)]
    pub fullscreen: Option<crate::FullscreenTarget>,
}

impl WorkspaceFile {
    /// Create a new version-1 workspace document referencing `dataset`.
    #[must_use]
    pub fn new(dataset: DatasetRef) -> Self {
        Self {
            format: WORKSPACE_FORMAT.to_string(),
            schema_version: WORKSPACE_SCHEMA_VERSION,
            dataset,
            columns: Vec::new(),
            formulas: Vec::new(),
            sort_view: None,
            filter_view: None,
            row_states: RowStatesSpec::default(),
            sidebar: SidebarSpec::default(),
            reports: Vec::new(),
            report_layout: default_report_layout(),
            focused_report_index: None,
            graph_builder: GraphBuilderSpec::default(),
            engineering: EngineeringSpec::default(),
            workspace: WorkspaceConfig::default(),
            modern_x_col: None,
            modern_y_col: None,
            fullscreen: None,
        }
    }

    /// Validate format identifier and schema version compatibility.
    ///
    /// # Errors
    /// Returns a descriptive error string when `format` does not equal
    /// [`WORKSPACE_FORMAT`] or `schema_version` does not equal
    /// [`WORKSPACE_SCHEMA_VERSION`].
    pub fn validate(&self) -> Result<(), String> {
        if self.format != WORKSPACE_FORMAT {
            return Err(format!(
                "invalid workspace format {:?} (expected {:?})",
                self.format, WORKSPACE_FORMAT
            ));
        }
        if self.schema_version != WORKSPACE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported workspace schema version {} (supported: {})",
                self.schema_version, WORKSPACE_SCHEMA_VERSION
            ));
        }
        Ok(())
    }
}

impl Default for WorkspaceFile {
    fn default() -> Self {
        Self::new(DatasetRef::demo(None))
    }
}

/// Origin kind for the dataset attached to a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetSourceKind {
    #[default]
    File,
    Demo,
}

/// Portable reference to the dataset backing a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DatasetRef {
    pub kind: DatasetSourceKind,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub fallback_absolute: Option<String>,
    #[serde(default)]
    pub dataset_label: Option<String>,
    #[serde(default)]
    pub expected_rows: Option<usize>,
    #[serde(default)]
    pub expected_columns: Option<usize>,
}

impl DatasetRef {
    /// Construct a reference to the built-in demonstration dataset.
    #[must_use]
    pub fn demo(dataset_label: Option<String>) -> Self {
        Self {
            kind: DatasetSourceKind::Demo,
            path: None,
            fallback_absolute: None,
            dataset_label,
            expected_rows: None,
            expected_columns: None,
        }
    }

    /// Construct a file-backed dataset reference relative to `workspace_file_path`.
    #[must_use]
    pub fn from_paths(workspace_file_path: &Path, dataset_path: &Path) -> Self {
        let base_dir = workspace_file_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let rel = compute_relative_path(base_dir, dataset_path);
        let fallback = canonicalize_best_effort(dataset_path);
        let label = dataset_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string);
        Self {
            kind: DatasetSourceKind::File,
            path: Some(path_to_portable_string(&rel)),
            fallback_absolute: Some(path_to_portable_string(&fallback)),
            dataset_label: label,
            expected_rows: None,
            expected_columns: None,
        }
    }
}

/// Column modeling-type and unit override persisted in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnOverride {
    pub name: String,
    pub modeling_type: String,
    #[serde(default)]
    pub units: Option<String>,
}

/// Derived formula column definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaSpec {
    pub name: String,
    pub expression: String,
}

/// Active sort view applied to the data table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortViewSpec {
    pub column: String,
    pub ascending: bool,
}

/// Active numeric predicate filter applied to the data table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterViewSpec {
    pub column: String,
    pub op: String,
    pub value: f64,
}

/// Compact sparse per-row state flags indexed by stable row ID (`u64`).
///
/// Colors store RGB triples `[u8; 3]` matching `leap_core::RowStateFlags::color`,
/// and markers store glyph indices `u8` matching `leap_core::RowStateFlags::marker`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RowStatesSpec {
    #[serde(default)]
    pub selected: Vec<u64>,
    #[serde(default)]
    pub excluded: Vec<u64>,
    #[serde(default)]
    pub hidden: Vec<u64>,
    #[serde(default)]
    pub labeled: Vec<u64>,
    #[serde(default)]
    pub colors: Vec<(u64, [u8; 3])>,
    #[serde(default)]
    pub markers: Vec<(u64, u8)>,
}

impl RowStatesSpec {
    /// Returns `true` when no row carries any non-default state flag or annotation.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
            && self.excluded.is_empty()
            && self.hidden.is_empty()
            && self.labeled.is_empty()
            && self.colors.is_empty()
            && self.markers.is_empty()
    }
}

/// Serialized representation of a saved sidebar table script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableScriptSpec {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub payload_json: String,
}

impl From<TableScript> for TableScriptSpec {
    fn from(script: TableScript) -> Self {
        Self {
            id: script.id,
            label: script.label,
            kind: script.kind,
            payload_json: script.payload_json,
        }
    }
}

impl From<&TableScript> for TableScriptSpec {
    fn from(script: &TableScript) -> Self {
        Self {
            id: script.id.clone(),
            label: script.label.clone(),
            kind: script.kind.clone(),
            payload_json: script.payload_json.clone(),
        }
    }
}

impl From<TableScriptSpec> for TableScript {
    fn from(spec: TableScriptSpec) -> Self {
        Self {
            id: spec.id,
            label: spec.label,
            kind: spec.kind,
            payload_json: spec.payload_json,
        }
    }
}

impl From<&TableScriptSpec> for TableScript {
    fn from(spec: &TableScriptSpec) -> Self {
        Self {
            id: spec.id.clone(),
            label: spec.label.clone(),
            kind: spec.kind.clone(),
            payload_json: spec.payload_json.clone(),
        }
    }
}

/// Sidebar note and saved table scripts persisted in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SidebarSpec {
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub scripts: Vec<TableScriptSpec>,
}

/// Specification of one open floating analysis report window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportWindowSpec {
    pub platform: String,
    #[serde(default)]
    pub y: Vec<String>,
    #[serde(default)]
    pub x: Vec<String>,
    #[serde(default)]
    pub by: Vec<String>,
    #[serde(default)]
    pub weight: Option<String>,
    #[serde(default)]
    pub freq: Option<String>,
    #[serde(default = "default_true")]
    pub show_ci_pi: bool,
    #[serde(default)]
    pub section_open: BTreeMap<String, bool>,
}

/// Graph Builder window visibility, zone assignments, and display options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphBuilderSpec {
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub x_col: Option<String>,
    #[serde(default)]
    pub y_col: Option<String>,
    #[serde(default)]
    pub color_col: Option<String>,
    #[serde(default)]
    pub wrap_col: Option<String>,
    #[serde(default = "default_graph_layer")]
    pub layer: String,
    #[serde(default)]
    pub show_smoother: bool,
}

impl Default for GraphBuilderSpec {
    fn default() -> Self {
        Self {
            open: false,
            x_col: None,
            y_col: None,
            color_col: None,
            wrap_col: None,
            layer: default_graph_layer(),
            show_smoother: false,
        }
    }
}

/// Engineering workbench active tab and per-panel column bindings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EngineeringSpec {
    #[serde(default)]
    pub active_tab: Option<String>,
    #[serde(default)]
    pub quality_col: Option<String>,
    #[serde(default)]
    pub quality_part_col: Option<String>,
    #[serde(default)]
    pub quality_op_col: Option<String>,
    #[serde(default)]
    pub reliability_time_col: Option<String>,
    #[serde(default)]
    pub reliability_event_col: Option<String>,
    #[serde(default)]
    pub reliability_group_col: Option<String>,
    #[serde(default)]
    pub timeseries_col: Option<String>,
    #[serde(default)]
    pub bayes_y_col: Option<String>,
    #[serde(default)]
    pub bayes_x_col: Option<String>,
}

// ── pure-std relative path & atomic I/O helpers ──────────────────────────────

/// Lexically collapse `.` and `..` components without touching the filesystem.
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => stack.push(comp),
            },
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        PathBuf::from(".")
    } else {
        stack.iter().collect()
    }
}

/// Canonicalize `path` if it exists, or canonicalize its deepest existing
/// ancestor and append the remaining suffix components.
fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let normalized = lexical_normalize(path);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = normalized.as_path();
    while let Some(name) = cursor.file_name() {
        let Some(parent) = cursor.parent() else {
            break;
        };
        tail.push(name.to_os_string());
        if !parent.as_os_str().is_empty()
            && let Ok(mut canon_parent) = fs::canonicalize(parent)
        {
            for seg in tail.into_iter().rev() {
                canon_parent.push(seg);
            }
            return lexical_normalize(&canon_parent);
        }
        cursor = parent;
    }
    normalized
}

/// Normalize a pair of paths onto a shared coordinate basis before diffing.
fn normalize_pair(base_dir: &Path, target: &Path) -> (PathBuf, PathBuf) {
    if let (Ok(b), Ok(t)) = (fs::canonicalize(base_dir), fs::canonicalize(target)) {
        return (b, t);
    }
    if base_dir.is_absolute() && target.is_absolute() {
        return (
            canonicalize_best_effort(base_dir),
            canonicalize_best_effort(target),
        );
    }
    if !base_dir.is_absolute() && !target.is_absolute() {
        return (lexical_normalize(base_dir), lexical_normalize(target));
    }
    // One path is absolute and one is relative: anchor the relative side to cwd
    // if available so both can be compared cleanly.
    if let Ok(cwd) = std::env::current_dir() {
        let abs_base = if base_dir.is_absolute() {
            base_dir.to_path_buf()
        } else {
            cwd.join(base_dir)
        };
        let abs_target = if target.is_absolute() {
            target.to_path_buf()
        } else {
            cwd.join(target)
        };
        return (
            canonicalize_best_effort(&abs_base),
            canonicalize_best_effort(&abs_target),
        );
    }
    (lexical_normalize(base_dir), lexical_normalize(target))
}

/// Extract leading `Prefix` and `RootDir` components from a component slice.
fn root_prefix<'a>(comps: &[Component<'a>]) -> Vec<Component<'a>> {
    comps
        .iter()
        .copied()
        .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        .collect()
}

/// Compute a relative path from `base_dir` to `target` using only `std::path`.
///
/// Canonicalizes paths when they exist on disk (or lexically normalizes `.` and
/// `..` when they do not). Returns `target.to_path_buf()` if the paths have
/// incompatible roots or prefixes (for example, different drive letters).
#[must_use]
pub fn compute_relative_path(base_dir: &Path, target: &Path) -> PathBuf {
    let (norm_base, norm_target) = normalize_pair(base_dir, target);

    let base_comps: Vec<Component<'_>> = norm_base
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let target_comps: Vec<Component<'_>> = norm_target
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();

    if root_prefix(&base_comps) != root_prefix(&target_comps) {
        return target.to_path_buf();
    }

    let common = base_comps
        .iter()
        .zip(target_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let base_rest = &base_comps[common..];
    let target_rest = &target_comps[common..];

    // Cannot ascend past an unresolved leading `..` in `base_dir`.
    if base_rest.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return target.to_path_buf();
    }

    let mut rel = PathBuf::new();
    for _ in base_rest {
        rel.push(Component::ParentDir);
    }
    for comp in target_rest {
        rel.push(comp.as_os_str());
    }

    if rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        rel
    }
}

/// Convert `path` into a forward-slash portable string suitable for `.leapw`.
#[must_use]
pub fn path_to_portable_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Resolve the primary candidate path for a file-backed dataset without
/// checking whether it exists on disk.
///
/// Useful for pre-filling a "Locate Dataset" dialog when the dataset has moved.
/// Returns `None` for [`DatasetSourceKind::Demo`] or when neither `path` nor
/// `fallback_absolute` is populated.
#[must_use]
pub fn primary_dataset_path(workspace_file_path: &Path, dataset: &DatasetRef) -> Option<PathBuf> {
    if dataset.kind == DatasetSourceKind::Demo {
        return None;
    }
    if let Some(raw) = dataset.path.as_deref().filter(|s| !s.trim().is_empty()) {
        let candidate = Path::new(raw);
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else if let Some(parent) = workspace_file_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
        {
            parent.join(candidate)
        } else {
            candidate.to_path_buf()
        };
        return Some(lexical_normalize(&joined));
    }
    dataset
        .fallback_absolute
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|fb| lexical_normalize(Path::new(fb)))
}

/// Resolve the on-disk dataset path referenced by `dataset`.
///
/// - For [`DatasetSourceKind::Demo`], returns `Ok(None)`.
/// - For [`DatasetSourceKind::File`], first resolves `dataset.path` relative to
///   `workspace_file_path.parent()` (or directly if absolute). If that target
///   does not exist, falls back to `dataset.fallback_absolute` when present.
///
/// # Errors
/// Returns an error naming the expected primary path when neither the primary
/// path nor the fallback exists.
pub fn resolve_dataset_path(
    workspace_file_path: &Path,
    dataset: &DatasetRef,
) -> Result<Option<PathBuf>, String> {
    if dataset.kind == DatasetSourceKind::Demo {
        return Ok(None);
    }

    let primary = dataset
        .path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|raw| {
            let candidate = Path::new(raw);
            let joined = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else if let Some(parent) = workspace_file_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            {
                parent.join(candidate)
            } else {
                candidate.to_path_buf()
            };
            lexical_normalize(&joined)
        });

    if let Some(ref resolved) = primary
        && resolved.exists()
    {
        return Ok(Some(resolved.clone()));
    }

    if let Some(fallback_raw) = dataset
        .fallback_absolute
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let fallback = lexical_normalize(Path::new(fallback_raw));
        if fallback.exists() {
            return Ok(Some(fallback));
        }
        if primary.is_none() {
            return Err(format!("referenced dataset not found: {}", fallback.display()));
        }
    }

    match primary {
        Some(p) => Err(format!("referenced dataset not found: {}", p.display())),
        None => Err("workspace dataset reference has no path".to_string()),
    }
}

/// Atomically serialize and write `doc` to `path` as pretty-printed JSON.
///
/// Validates `format` and `schema_version`, creates parent directories if
/// needed, writes to a sibling temporary file, syncs to disk, and renames into
/// place.
///
/// # Errors
/// Returns an error if validation, serialization, directory creation, writing,
/// syncing, or atomic rename fails.
pub fn write_workspace_file(path: &Path, doc: &WorkspaceFile) -> Result<(), String> {
    doc.validate()?;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create workspace directory {}: {e}", parent.display()))?;

    let mut json = serde_json::to_string_pretty(doc)
        .map_err(|e| format!("failed to serialize workspace: {e}"))?;
    json.push('\n');

    let pid = std::process::id();
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{WORKSPACE_EXTENSION}.tmp.{pid}.{seq}");
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temporary workspace file {}: {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to commit workspace file {}: {err}",
            path.display()
        ));
    }

    Ok(())
}

/// Read, parse, and validate a `.leapw` workspace file from `path`.
///
/// # Errors
/// Returns an error if the file cannot be read as UTF-8, is invalid JSON, has
/// an unrecognized `format`, or declares an unsupported `schema_version`.
pub fn read_workspace_file(path: &Path) -> Result<WorkspaceFile, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("failed to read workspace file {}: {e}", path.display()))?;
    let doc: WorkspaceFile = serde_json::from_str(&text)
        .map_err(|e| format!("failed to parse workspace file {}: {e}", path.display()))?;
    doc.validate()?;
    Ok(doc)
}

/// Compare expected dataset dimensions against the actual loaded table.
///
/// Returns `Some(warning)` when `expected_rows` or `expected_columns` is set
/// and differs from `(actual_rows, actual_cols)`, or `None` when dimensions
/// match or no expectations were recorded.
#[must_use]
pub fn check_dataset_drift(
    dataset: &DatasetRef,
    actual_rows: usize,
    actual_cols: usize,
) -> Option<String> {
    let row_mismatch = dataset.expected_rows.filter(|&r| r != actual_rows);
    let col_mismatch = dataset.expected_columns.filter(|&c| c != actual_cols);

    match (row_mismatch, col_mismatch) {
        (Some(exp_r), Some(exp_c)) => Some(format!(
            "dataset dimensions changed: expected {exp_r} rows x {exp_c} columns, loaded {actual_rows} rows x {actual_cols} columns"
        )),
        (Some(exp_r), None) => Some(format!(
            "dataset row count changed: expected {exp_r} rows, loaded {actual_rows} rows"
        )),
        (None, Some(exp_c)) => Some(format!(
            "dataset column count changed: expected {exp_c} columns, loaded {actual_cols} columns"
        )),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{ThemeMode, WorkspaceProfile};
    use tempfile::TempDir;

    fn full_sample_workspace() -> WorkspaceFile {
        let mut section_open = BTreeMap::new();
        section_open.insert("anova".to_string(), false);
        section_open.insert("summary_of_fit".to_string(), true);

        let mut ws_cfg = WorkspaceConfig::new(WorkspaceProfile::ModernDocked);
        ws_cfg.set_theme(ThemeMode::Dark);
        ws_cfg.set_font_scale(1.25);
        ws_cfg.set_show_sidebar(false);
        ws_cfg.set_show_toolbar(true);

        WorkspaceFile {
            format: WORKSPACE_FORMAT.to_string(),
            schema_version: WORKSPACE_SCHEMA_VERSION,
            dataset: DatasetRef {
                kind: DatasetSourceKind::File,
                path: Some("../data/yield.csv".to_string()),
                fallback_absolute: Some("/archive/study/data/yield.csv".to_string()),
                dataset_label: Some("yield.csv".to_string()),
                expected_rows: Some(120),
                expected_columns: Some(6),
            },
            columns: vec![
                ColumnOverride {
                    name: "temperature".to_string(),
                    modeling_type: "continuous".to_string(),
                    units: Some("C".to_string()),
                },
                ColumnOverride {
                    name: "lot".to_string(),
                    modeling_type: "nominal".to_string(),
                    units: None,
                },
            ],
            formulas: vec![FormulaSpec {
                name: "yield_centered".to_string(),
                expression: "yield - 50.0".to_string(),
            }],
            sort_view: Some(SortViewSpec {
                column: "temperature".to_string(),
                ascending: false,
            }),
            filter_view: Some(FilterViewSpec {
                column: "yield".to_string(),
                op: "ge".to_string(),
                value: 82.5,
            }),
            row_states: RowStatesSpec {
                selected: vec![1, 4, 9],
                excluded: vec![2, 7],
                hidden: vec![7],
                labeled: vec![1, 9],
                colors: vec![(1, [38, 150, 140]), (4, [214, 158, 46])],
                markers: vec![(1, 2), (9, 5)],
            },
            sidebar: SidebarSpec {
                note: "Wafer lot comparison study.".to_string(),
                scripts: vec![TableScriptSpec {
                    id: "script-1".to_string(),
                    label: "Fit yield model".to_string(),
                    kind: "analysis".to_string(),
                    payload_json: r#"{"platform":"fit_model","y":["yield"]}"#.to_string(),
                }],
            },
            reports: vec![
                ReportWindowSpec {
                    platform: "fit_y_by_x".to_string(),
                    y: vec!["yield".to_string()],
                    x: vec!["temperature".to_string()],
                    by: vec!["lot".to_string()],
                    weight: Some("wt".to_string()),
                    freq: None,
                    show_ci_pi: false,
                    section_open,
                },
                ReportWindowSpec {
                    platform: "distribution".to_string(),
                    y: vec!["yield".to_string()],
                    x: Vec::new(),
                    by: Vec::new(),
                    weight: None,
                    freq: Some("count".to_string()),
                    show_ci_pi: true,
                    section_open: BTreeMap::new(),
                },
            ],
            report_layout: "tiled".to_string(),
            focused_report_index: Some(1),
            graph_builder: GraphBuilderSpec {
                open: true,
                x_col: Some("temperature".to_string()),
                y_col: Some("yield".to_string()),
                color_col: Some("lot".to_string()),
                wrap_col: Some("shift".to_string()),
                layer: "smooth".to_string(),
                show_smoother: true,
            },
            engineering: EngineeringSpec {
                active_tab: Some("quality".to_string()),
                quality_col: Some("yield".to_string()),
                quality_part_col: Some("part".to_string()),
                quality_op_col: Some("operator".to_string()),
                reliability_time_col: Some("hours".to_string()),
                reliability_event_col: Some("failed".to_string()),
                reliability_group_col: Some("lot".to_string()),
                timeseries_col: Some("yield".to_string()),
                bayes_y_col: Some("yield".to_string()),
                bayes_x_col: Some("temperature".to_string()),
            },
            workspace: ws_cfg,
            modern_x_col: Some("temperature".to_string()),
            modern_y_col: Some("yield".to_string()),
            fullscreen: None,
        }
    }

    #[test]
    fn relative_path_same_child_parent_and_sibling_dirs() {
        // Same directory
        let rel_same = compute_relative_path(
            Path::new("/project/work"),
            Path::new("/project/work/data.csv"),
        );
        assert_eq!(path_to_portable_string(&rel_same), "data.csv");

        // Child directory
        let rel_child = compute_relative_path(
            Path::new("/project/work"),
            Path::new("/project/work/data/yield.csv"),
        );
        assert_eq!(path_to_portable_string(&rel_child), "data/yield.csv");

        // Parent directory
        let rel_parent = compute_relative_path(
            Path::new("/project/work/analysis"),
            Path::new("/project/work/yield.csv"),
        );
        assert_eq!(path_to_portable_string(&rel_parent), "../yield.csv");

        // Sibling directory
        let rel_sibling = compute_relative_path(
            Path::new("/project/work/analysis"),
            Path::new("/project/work/raw/yield.csv"),
        );
        assert_eq!(path_to_portable_string(&rel_sibling), "../raw/yield.csv");

        // Lexical dot segments normalized cleanly
        let rel_lexical = compute_relative_path(
            Path::new("/project/./work/sub/.."),
            Path::new("/project/work/data/../raw/yield.csv"),
        );
        assert_eq!(path_to_portable_string(&rel_lexical), "raw/yield.csv");
    }

    #[test]
    fn write_and_read_round_trip_preserves_every_field() {
        let dir = TempDir::new().expect("create temp dir");
        let path = dir.path().join("nested/session.leapw");
        let original = full_sample_workspace();

        write_workspace_file(&path, &original).expect("write workspace file");
        assert!(has_workspace_extension(&path));
        assert!(is_workspace_file(&path));

        // Verify no leftover temp files remain alongside the committed file.
        let entries: Vec<String> = fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["session.leapw".to_string()]);

        let loaded = read_workspace_file(&path).expect("read workspace file");
        assert_eq!(loaded, original);
    }

    #[test]
    fn moved_folder_portability_resolves_relative_dataset() {
        let root = TempDir::new().expect("create temp root");
        let dir_a = root.path().join("dir_a");
        let dir_b = root.path().join("dir_b");

        let ws_a = dir_a.join("sub/work.leapw");
        let csv_a = dir_a.join("data/sample.csv");
        fs::create_dir_all(csv_a.parent().expect("csv parent")).expect("mkdir data a");
        fs::write(&csv_a, "x,y\n1,2\n").expect("write csv a");

        let dataset_ref = DatasetRef::from_paths(&ws_a, &csv_a);
        assert_eq!(dataset_ref.path.as_deref(), Some("../data/sample.csv"));
        let doc = WorkspaceFile::new(dataset_ref);
        write_workspace_file(&ws_a, &doc).expect("write ws a");

        // Copy folder structure to dir_b and delete dir_a to simulate moving the
        // project to another directory or machine.
        let ws_b = dir_b.join("sub/work.leapw");
        let csv_b = dir_b.join("data/sample.csv");
        fs::create_dir_all(ws_b.parent().expect("ws b parent")).expect("mkdir sub b");
        fs::create_dir_all(csv_b.parent().expect("csv b parent")).expect("mkdir data b");
        fs::copy(&ws_a, &ws_b).expect("copy ws");
        fs::copy(&csv_a, &csv_b).expect("copy csv");
        fs::remove_dir_all(&dir_a).expect("remove original dir_a");

        let loaded = read_workspace_file(&ws_b).expect("read moved ws");
        let resolved = resolve_dataset_path(&ws_b, &loaded.dataset)
            .expect("resolve dataset in moved folder")
            .expect("file dataset should resolve to Some(PathBuf)");
        assert_eq!(
            fs::canonicalize(&resolved).expect("canon resolved"),
            fs::canonicalize(&csv_b).expect("canon csv_b"),
            "moved workspace must resolve relative path inside dir_b"
        );
    }

    #[test]
    fn missing_dataset_errors_and_fallback_absolute_recovers() {
        let root = TempDir::new().expect("create temp root");
        let ws_path = root.path().join("notes/study.leapw");
        let fallback_csv = root.path().join("archive/original.csv");
        fs::create_dir_all(fallback_csv.parent().expect("archive parent")).expect("mkdir archive");
        fs::write(&fallback_csv, "a,b\n10,20\n").expect("write fallback csv");

        let dataset_with_fallback = DatasetRef {
            kind: DatasetSourceKind::File,
            path: Some("../missing/sample.csv".to_string()),
            fallback_absolute: Some(path_to_portable_string(&fallback_csv)),
            dataset_label: Some("sample.csv".to_string()),
            expected_rows: None,
            expected_columns: None,
        };

        // Primary prefill still points to the missing relative path for Locate-Dataset UX.
        let primary = primary_dataset_path(&ws_path, &dataset_with_fallback)
            .expect("primary candidate path");
        assert!(primary.ends_with("missing/sample.csv"));

        // Fallback recovers cleanly when the primary relative path is gone.
        let resolved = resolve_dataset_path(&ws_path, &dataset_with_fallback)
            .expect("fallback should resolve")
            .expect("Some path");
        assert_eq!(resolved, lexical_normalize(&fallback_csv));

        // When both primary and fallback are missing, return a clear error.
        fs::remove_file(&fallback_csv).expect("remove fallback");
        let err = resolve_dataset_path(&ws_path, &dataset_with_fallback)
            .expect_err("missing dataset must error");
        assert!(
            err.contains("referenced dataset not found"),
            "unexpected error message: {err}"
        );

        // Demo datasets always resolve to Ok(None).
        let demo_ref = DatasetRef::demo(Some("demo".to_string()));
        assert_eq!(resolve_dataset_path(&ws_path, &demo_ref), Ok(None));
        assert_eq!(primary_dataset_path(&ws_path, &demo_ref), None);
    }

    #[test]
    fn dataset_drift_warnings_cover_rows_cols_and_clean_match() {
        let mut ds = DatasetRef::default();
        assert_eq!(check_dataset_drift(&ds, 10, 3), None);

        ds.expected_rows = Some(10);
        ds.expected_columns = Some(3);
        assert_eq!(check_dataset_drift(&ds, 10, 3), None);

        let rows_warn = check_dataset_drift(&ds, 12, 3).expect("row drift warning");
        assert!(rows_warn.contains("10") && rows_warn.contains("12"));

        let cols_warn = check_dataset_drift(&ds, 10, 4).expect("col drift warning");
        assert!(cols_warn.contains("3") && cols_warn.contains("4"));

        let both_warn = check_dataset_drift(&ds, 12, 4).expect("both drift warning");
        assert!(both_warn.contains("10") && both_warn.contains("12"));
        assert!(both_warn.contains("3") && both_warn.contains("4"));
    }

    #[test]
    fn invalid_format_and_unsupported_schema_version_rejected() {
        let dir = TempDir::new().expect("create temp dir");

        let bad_format_path = dir.path().join("bad_format.leapw");
        let bad_format = WorkspaceFile {
            format: "other-format".to_string(),
            ..WorkspaceFile::default()
        };
        let err = write_workspace_file(&bad_format_path, &bad_format)
            .expect_err("write must reject wrong format");
        assert!(err.contains("invalid workspace format"));

        fs::write(
            &bad_format_path,
            serde_json::to_string_pretty(&bad_format).expect("serialize bad format"),
        )
        .expect("write raw bad format");
        let err = read_workspace_file(&bad_format_path)
            .expect_err("read must reject wrong format");
        assert!(err.contains("invalid workspace format"));

        let future_ver_path = dir.path().join("future.leapw");
        let future_ver = WorkspaceFile {
            schema_version: WORKSPACE_SCHEMA_VERSION + 1,
            ..WorkspaceFile::default()
        };
        let err = write_workspace_file(&future_ver_path, &future_ver)
            .expect_err("write must reject unsupported schema version");
        assert!(err.contains("unsupported workspace schema version"));

        fs::write(
            &future_ver_path,
            serde_json::to_string_pretty(&future_ver).expect("serialize future version"),
        )
        .expect("write raw future version");
        let err = read_workspace_file(&future_ver_path)
            .expect_err("read must reject unsupported schema version");
        assert!(err.contains("unsupported workspace schema version"));
    }

    #[test]
    fn workspace_detection_handles_extensions_sniffing_and_missing_paths() {
        let dir = TempDir::new().expect("create temp dir");

        let nonexistent = dir.path().join("not_yet_created.LEAPW");
        assert!(has_workspace_extension(&nonexistent));
        assert!(!is_workspace_file(&nonexistent));

        let json_ws = dir.path().join("exported.json");
        write_workspace_file(&json_ws, &WorkspaceFile::default()).expect("write json ws");
        assert!(!has_workspace_extension(&json_ws));
        assert!(is_workspace_file(&json_ws));

        let plain_json = dir.path().join("other.json");
        fs::write(&plain_json, r#"{"hello":"world"}"#).expect("write plain json");
        assert!(!is_workspace_file(&plain_json));

        let csv_file = dir.path().join("data.csv");
        fs::write(&csv_file, "x,y\n1,2\n").expect("write csv");
        assert!(!is_workspace_file(&csv_file));
    }

    #[test]
    fn serialized_output_is_clean_room_and_deterministic() {
        let dir = TempDir::new().expect("create temp dir");
        let p1 = dir.path().join("a.leapw");
        let p2 = dir.path().join("b.leapw");
        let doc = full_sample_workspace();

        write_workspace_file(&p1, &doc).expect("write p1");
        write_workspace_file(&p2, &doc).expect("write p2");

        let text1 = fs::read_to_string(&p1).expect("read p1");
        let text2 = fs::read_to_string(&p2).expect("read p2");
        assert_eq!(text1, text2, "workspace JSON serialization must be deterministic");
        assert!(text1.ends_with('\n'), "Git-friendly JSON should end with a newline");
        assert!(text1.lines().count() > 10, "workspace JSON should be pretty-printed");
        assert!(text1.contains("\"format\": \"leap-workspace\""));
        assert!(text1.contains("\"schema_version\": 1"));

        // Minimal JSON with omitted optional fields must deserialize using clean defaults.
        let minimal = r#"{"format":"leap-workspace","schema_version":1,"dataset":{"kind":"demo"}}"#;
        let parsed: WorkspaceFile = serde_json::from_str(minimal).expect("parse minimal");
        assert_eq!(parsed.report_layout, "cascade");
        assert_eq!(parsed.graph_builder.layer, "scatter");
        assert!(parsed.row_states.is_empty());

        // TableScript conversions stay lossless.
        let ts = TableScript {
            id: "s1".to_string(),
            label: "Run dist".to_string(),
            kind: "analysis".to_string(),
            payload_json: "{}".to_string(),
        };
        let spec: TableScriptSpec = (&ts).into();
        let back: TableScript = spec.into();
        assert_eq!(back, ts);
    }
}
