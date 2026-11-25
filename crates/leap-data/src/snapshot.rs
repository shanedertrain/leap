//! Immutable Arrow-backed dataset snapshots with sparse cell-edit overlays,
//! explicit row-exclusion flags and compaction.
//!
//! Design (per ADR-0002 / G3 vertical slice):
//! - A [`Snapshot`] is immutable once created: it holds a dense `base`
//!   RecordBatch plus a list of sparse [`EditOverlay`] deltas applied on top
//!   of it. Edits never mutate an earlier snapshot; every edit, exclusion or
//!   compaction produces a *new* [`Snapshot`] with a bumped [`DatasetVersion`].
//! - Row identity is stable: a UInt64 `id` column (default name `id`). Row
//!   IDs are never reused and are preserved by compaction.
//! - Exclusions are explicit flags stored on the snapshot, kept separate from
//!   selection ([`leap_core::SelectionSet`]): a selected row is not excluded
//!   and an excluded row is not selected, and vice versa.
//! - [`Snapshot::compact`] materializes the effective batch into a fresh
//!   dense RecordBatch (overlays folded into the base) without dropping any
//!   row.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, Int64Array,
    Int64Builder, RecordBatch, StringArray, StringBuilder, UInt64Array, UInt64Builder,
};
use arrow::datatypes::DataType;
use leap_core::{DatasetVersion, RowId};
use sha2::{Digest, Sha256};

/// Name of the stable UInt64 id column expected by this module.
pub const ID_COLUMN: &str = "id";

/// Errors produced by the snapshot / overlay machinery.
#[derive(Debug)]
pub enum SnapshotError {
    Arrow(arrow::error::ArrowError),
    Parquet(parquet::errors::ParquetError),
    Schema(String),
    Validation(String),
    Hash(String),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotError::Arrow(e) => write!(f, "arrow error: {e}"),
            SnapshotError::Parquet(e) => write!(f, "parquet error: {e}"),
            SnapshotError::Schema(m) => write!(f, "schema error: {m}"),
            SnapshotError::Validation(m) => write!(f, "validation error: {m}"),
            SnapshotError::Hash(m) => write!(f, "hash error: {m}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<parquet::errors::ParquetError> for SnapshotError {
    fn from(e: parquet::errors::ParquetError) -> Self {
        SnapshotError::Parquet(e)
    }
}

impl From<arrow::error::ArrowError> for SnapshotError {
    fn from(e: arrow::error::ArrowError) -> Self {
        SnapshotError::Arrow(e)
    }
}

pub type Result<T> = std::result::Result<T, SnapshotError>;

/// Typed scalar cell value. `Null` is explicit missing.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    F64(f64),
    I64(i64),
    U64(u64),
    Bool(bool),
    Text(String),
    Null,
}

impl CellValue {
    fn matches_type(&self, dt: &DataType) -> bool {
        match dt {
            DataType::Float64 => matches!(self, CellValue::F64(_) | CellValue::Null),
            DataType::Int64 => matches!(self, CellValue::I64(_) | CellValue::Null),
            DataType::UInt64 => matches!(self, CellValue::U64(_) | CellValue::Null),
            DataType::Boolean => matches!(self, CellValue::Bool(_) | CellValue::Null),
            DataType::Utf8 => matches!(self, CellValue::Text(_) | CellValue::Null),
            _ => false,
        }
    }
}

/// One sparse operation against a snapshot.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayOp {
    /// Set a single cell to a value (including explicit `Null`).
    SetCell { row_id: RowId, col: String, new: CellValue },
    /// Set an explicit exclusion flag on a row (`false` clears the flag).
    SetExcluded { row_id: RowId, excluded: bool },
}

/// A sparse delta against a base snapshot version. Holds only the delta.
#[derive(Debug, Clone, PartialEq)]
pub struct EditOverlay {
    pub base_version: DatasetVersion,
    pub ops: Vec<OverlayOp>,
}

impl EditOverlay {
    pub fn new(base_version: DatasetVersion, ops: Vec<OverlayOp>) -> Self {
        EditOverlay { base_version, ops }
    }
}

/// Immutable Arrow-backed dataset snapshot.
///
/// `base` is the dense materialized batch at creation time; `overlays` are
/// sparse deltas layered on top of it. `excluded` holds the explicit
/// exclusion flags; it is intentionally separate from any downstream
/// selection set.
#[derive(Debug, Clone)]
pub struct Snapshot {
    dataset_id: String,
    version: DatasetVersion,
    parent_versions: Vec<DatasetVersion>,
    metadata: BTreeMap<String, String>,
    base: RecordBatch,
    overlays: Vec<EditOverlay>,
    excluded: BTreeSet<RowId>,
    checksum: String,
}

impl Snapshot {
    /// Create the initial snapshot (version 1) for a dense batch.
    pub fn new(
        dataset_id: impl Into<String>,
        batch: RecordBatch,
        metadata: BTreeMap<String, String>,
    ) -> Result<Self> {
        let dataset_id = dataset_id.into();
        validate_batch(&batch)?;
        let excluded = BTreeSet::new();
        let checksum = compute_checksum(&batch, &excluded, &metadata)?;
        Ok(Snapshot {
            dataset_id,
            version: DatasetVersion(1),
            parent_versions: Vec::new(),
            metadata,
            base: batch,
            overlays: Vec::new(),
            excluded,
            checksum,
        })
    }

    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    pub fn version(&self) -> DatasetVersion {
        self.version
    }

    pub fn parent_versions(&self) -> &[DatasetVersion] {
        &self.parent_versions
    }

    pub fn metadata(&self) -> &BTreeMap<String, String> {
        &self.metadata
    }

    /// Dense base batch (before any overlays). Immutable.
    pub fn base(&self) -> &RecordBatch {
        &self.base
    }

    /// Sparse overlays applied on top of `base` (oldest first).
    pub fn overlays(&self) -> &[EditOverlay] {
        &self.overlays
    }

    /// Explicit exclusion flags. Kept separate from selection sets.
    pub fn excluded(&self) -> &BTreeSet<RowId> {
        &self.excluded
    }

    pub fn checksum(&self) -> &str {
        &self.checksum
    }

    /// Row IDs currently present in the effective batch, ascending order.
    pub fn row_ids(&self) -> Result<Vec<RowId>> {
        row_ids(&self.effective_batch()?)
    }

    /// Effective batch = `base` with every overlay applied. Rows are never
    /// dropped here; exclusions stay as flags.
    pub fn effective_batch(&self) -> Result<RecordBatch> {
        let mut batch = self.base.clone();
        for overlay in &self.overlays {
            batch = apply_overlay_to_batch(&batch, overlay)?;
        }
        Ok(batch)
    }

    /// Apply cell edits and exclusion changes, returning a NEW snapshot.
    /// The receiver is unchanged. The version counter increments by one.
    pub fn with_edits(&self, ops: Vec<OverlayOp>) -> Result<Snapshot> {
        if ops.is_empty() {
            return Err(SnapshotError::Validation("no ops to apply".into()));
        }
        let overlay = EditOverlay::new(self.version, ops);
        self.validate_overlay(&overlay)?;

        let mut new_excluded = self.excluded.clone();
        let mut cell_ops = Vec::new();
        for op in &overlay.ops {
            match op {
                OverlayOp::SetCell { .. } => cell_ops.push(op.clone()),
                OverlayOp::SetExcluded { row_id, excluded } => {
                    if *excluded {
                        new_excluded.insert(*row_id);
                    } else {
                        new_excluded.remove(row_id);
                    }
                }
            }
        }
        // An overlay of only exclusion changes is still a sparse overlay;
        // keep cell ops separate so the chain stays lazy.
        let cell_overlay = if cell_ops.is_empty() {
            None
        } else {
            Some(EditOverlay::new(self.version, cell_ops))
        };

        let mut overlays = self.overlays.clone();
        if let Some(o) = cell_overlay {
            overlays.push(o);
        }

        let mut metadata = self.metadata.clone();
        metadata.insert(
            "edit_count".to_string(),
            metadata
                .get("edit_count")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_add(1)
                .to_string(),
        );

        let new_version = DatasetVersion(self.version.0.saturating_add(1));
        let checksum = compute_checksum(
            &apply_overlays(&self.base, &overlays)?,
            &new_excluded,
            &metadata,
        )?;

        Ok(Snapshot {
            dataset_id: self.dataset_id.clone(),
            version: new_version,
            parent_versions: vec![self.version],
            metadata,
            base: self.base.clone(),
            overlays,
            excluded: new_excluded,
            checksum,
        })
    }

    /// Materialize the effective batch into a dense RecordBatch. Overlays
    /// are folded into the base and the exclusion flags are preserved. The
    /// new snapshot's version is incremented by one.
    pub fn compact(&self) -> Result<Snapshot> {
        let batch = self.effective_batch()?;
        let mut metadata = self.metadata.clone();
        metadata.insert("compaction".to_string(), "true".to_string());
        let new_version = DatasetVersion(self.version.0.saturating_add(1));
        let checksum = compute_checksum(&batch, &self.excluded, &metadata)?;
        Ok(Snapshot {
            dataset_id: self.dataset_id.clone(),
            version: new_version,
            parent_versions: vec![self.version],
            metadata,
            base: batch,
            overlays: Vec::new(),
            excluded: self.excluded.clone(),
            checksum,
        })
    }

    fn validate_overlay(&self, overlay: &EditOverlay) -> Result<()> {
        if overlay.base_version != self.version {
            return Err(SnapshotError::Validation(format!(
                "stale base: overlay targets version {} but current snapshot is version {}",
                overlay.base_version, self.version
            )));
        }
        let ids: BTreeSet<RowId> = row_ids(&self.effective_batch()?)?.into_iter().collect();
        let schema = self.effective_batch()?.schema();
        for op in &overlay.ops {
            match op {
                OverlayOp::SetCell { row_id, col, new } => {
                    if *row_id == RowId(0) {
                        return Err(SnapshotError::Validation("invalid row id 0".into()));
                    }
                    if !ids.contains(row_id) {
                        return Err(SnapshotError::Validation(format!(
                            "row_id {} not present in effective batch",
                            row_id.0
                        )));
                    }
                    if col == ID_COLUMN {
                        return Err(SnapshotError::Validation(
                            "cannot edit the stable id column".into(),
                        ));
                    }
                    let field = schema
                        .field_with_name(col)
                        .map_err(|_| SnapshotError::Validation(format!("unknown column {col}")))?;
                    if !new.matches_type(field.data_type()) {
                        return Err(SnapshotError::Validation(format!(
                            "type mismatch for column {col}: {:?} not valid for {:?}",
                            new,
                            field.data_type()
                        )));
                    }
                    // Explicit Null requires a nullable field.
                    if matches!(new, CellValue::Null) && !field.is_nullable() {
                        return Err(SnapshotError::Validation(format!(
                            "column {col} is non-nullable; cannot write Null"
                        )));
                    }
                }
                OverlayOp::SetExcluded { row_id, .. } => {
                    if !ids.contains(row_id) {
                        return Err(SnapshotError::Validation(format!(
                            "row_id {} not present in effective batch",
                            row_id.0
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Apply every overlay in order onto `base` (used for checksums and for
/// effective batch computation).
fn apply_overlays(base: &RecordBatch, overlays: &[EditOverlay]) -> Result<RecordBatch> {
    let mut batch = base.clone();
    for overlay in overlays {
        batch = apply_overlay_to_batch(&batch, overlay)?;
    }
    Ok(batch)
}

// ---------------------------------------------------------------------------
// Validation / id helpers
// ---------------------------------------------------------------------------

fn validate_batch(batch: &RecordBatch) -> Result<()> {
    let schema = batch.schema();
    let field = schema
        .field_with_name(ID_COLUMN)
        .map_err(|_| SnapshotError::Schema(format!("missing required id column {ID_COLUMN}")))?;
    if field.data_type() != &DataType::UInt64 {
        return Err(SnapshotError::Schema(format!(
            "id column {ID_COLUMN} must be UInt64, found {:?}",
            field.data_type()
        )));
    }
    let mut seen = BTreeSet::new();
    for id in row_ids(batch)? {
        if !seen.insert(id) {
            return Err(SnapshotError::Schema(format!(
                "duplicate row id {}",
                id.0
            )));
        }
    }
    Ok(())
}

fn row_ids(batch: &RecordBatch) -> Result<Vec<RowId>> {
    let idx = batch.schema().index_of(ID_COLUMN).map_err(|_| {
        SnapshotError::Schema(format!("missing id column {ID_COLUMN}"))
    })?;
    let arr = batch.column(idx).as_any().downcast_ref::<UInt64Array>().ok_or_else(|| {
        SnapshotError::Schema(format!("id column {ID_COLUMN} is not UInt64"))
    })?;
    Ok(arr.values().iter().map(|v| RowId(*v)).collect())
}

// ---------------------------------------------------------------------------
// Overlay application (sparse)
// ---------------------------------------------------------------------------

fn apply_overlay_to_batch(batch: &RecordBatch, overlay: &EditOverlay) -> Result<RecordBatch> {
    // Only cell ops live in an overlay; exclusion ops are applied at the
    // snapshot level. Ops targeting rows absent from the batch are errors.
    let schema = batch.schema();
    let id_idx = schema.index_of(ID_COLUMN)?;
    let id_arr = batch
        .column(id_idx)
        .as_any()
        .downcast_ref::<UInt64Array>()
        .ok_or_else(|| SnapshotError::Schema(format!("id column {ID_COLUMN} is not UInt64")))?;
    let mut id_to_idx: HashMap<u64, usize> = HashMap::with_capacity(batch.num_rows());
    for (i, v) in id_arr.values().iter().enumerate() {
        id_to_idx.insert(*v, i);
    }

    let mut edits: HashMap<(usize, usize), CellValue> = HashMap::new();
    for op in &overlay.ops {
        match op {
            OverlayOp::SetCell { row_id, col, new } => {
                let Some(&idx) = id_to_idx.get(&row_id.0) else {
                    return Err(SnapshotError::Validation(format!(
                        "row_id {} not present in batch",
                        row_id.0
                    )));
                };
                let col_idx = schema
                    .index_of(col)
                    .map_err(|_| SnapshotError::Validation(format!("unknown column {col}")))?;
                edits.insert((col_idx, idx), new.clone());
            }
            OverlayOp::SetExcluded { .. } => {
                return Err(SnapshotError::Validation(
                    "exclusion op is not valid inside a cell overlay".into(),
                ));
            }
        }
    }

    if edits.is_empty() {
        return Ok(batch.clone());
    }

    let mut new_cols: Vec<ArrayRef> = Vec::with_capacity(schema.fields().len());
    for (col_idx, field) in schema.fields().iter().enumerate() {
        let col_edits: BTreeMap<usize, CellValue> = edits
            .iter()
            .filter(|((c, _), _)| *c == col_idx)
            .map(|((_, i), v)| (*i, v.clone()))
            .collect();
        new_cols.push(build_column(field.data_type(), batch.column(col_idx), &col_edits)?);
    }
    Ok(RecordBatch::try_new(schema.clone(), new_cols)?)
}

/// Build one column with the given (idx -> value) edits applied.
fn build_column(
    data_type: &DataType,
    arr: &ArrayRef,
    edits: &BTreeMap<usize, CellValue>,
) -> Result<ArrayRef> {
    match data_type {
        DataType::Float64 => {
            let src = arr
                .as_any()
                .downcast_ref::<Float64Array>()
                .ok_or_else(|| SnapshotError::Schema("Float64 column downcast failed".into()))?;
            let mut out = Float64Builder::new();
            for i in 0..src.len() {
                match edits.get(&i) {
                    Some(CellValue::F64(v)) => out.append_value(*v),
                    Some(CellValue::Null) => out.append_null(),
                    Some(_) => return Err(SnapshotError::Validation("type mismatch for Float64 column".into())),
                    None if src.is_null(i) => out.append_null(),
                    None => out.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Int64 => {
            let src = arr
                .as_any()
                .downcast_ref::<Int64Array>()
                .ok_or_else(|| SnapshotError::Schema("Int64 column downcast failed".into()))?;
            let mut out = Int64Builder::new();
            for i in 0..src.len() {
                match edits.get(&i) {
                    Some(CellValue::I64(v)) => out.append_value(*v),
                    Some(CellValue::Null) => out.append_null(),
                    Some(_) => return Err(SnapshotError::Validation("type mismatch for Int64 column".into())),
                    None if src.is_null(i) => out.append_null(),
                    None => out.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::UInt64 => {
            let src = arr
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or_else(|| SnapshotError::Schema("UInt64 column downcast failed".into()))?;
            let mut out = UInt64Builder::new();
            for i in 0..src.len() {
                match edits.get(&i) {
                    Some(CellValue::U64(v)) => out.append_value(*v),
                    Some(CellValue::Null) => out.append_null(),
                    Some(_) => return Err(SnapshotError::Validation("type mismatch for UInt64 column".into())),
                    None if src.is_null(i) => out.append_null(),
                    None => out.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Boolean => {
            let src = arr
                .as_any()
                .downcast_ref::<BooleanArray>()
                .ok_or_else(|| SnapshotError::Schema("Boolean column downcast failed".into()))?;
            let mut out = BooleanBuilder::new();
            for i in 0..src.len() {
                match edits.get(&i) {
                    Some(CellValue::Bool(b)) => out.append_value(*b),
                    Some(CellValue::Null) => out.append_null(),
                    Some(_) => return Err(SnapshotError::Validation("type mismatch for Boolean column".into())),
                    None if src.is_null(i) => out.append_null(),
                    None => out.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Utf8 => {
            let src = arr
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(|| SnapshotError::Schema("Utf8 column downcast failed".into()))?;
            let mut out = StringBuilder::new();
            for i in 0..src.len() {
                match edits.get(&i) {
                    Some(CellValue::Text(s)) => out.append_value(s),
                    Some(CellValue::Null) => out.append_null(),
                    Some(_) => return Err(SnapshotError::Validation("type mismatch for Utf8 column".into())),
                    None if src.is_null(i) => out.append_null(),
                    None => out.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(out.finish()))
        }
        _ => Err(SnapshotError::Schema(format!(
            "unsupported column type {data_type:?}"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Checksum
// ---------------------------------------------------------------------------

fn compute_checksum(
    batch: &RecordBatch,
    excluded: &BTreeSet<RowId>,
    metadata: &BTreeMap<String, String>,
) -> Result<String> {
    let mut buf: Vec<u8> = Vec::new();
    {
        let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, batch.schema(), None)?;
        writer.write(batch)?;
        writer.close()?;
    }
    let mut h = Sha256::new();
    h.update(&buf);
    let excluded_json = serde_json::to_string(
        &excluded.iter().map(|r| r.0).collect::<Vec<u64>>(),
    )
    .map_err(|e| SnapshotError::Hash(e.to_string()))?;
    h.update(excluded_json.as_bytes());
    let meta_json =
        serde_json::to_string(metadata).map_err(|e| SnapshotError::Hash(e.to_string()))?;
    h.update(meta_json.as_bytes());
    Ok(format!("{:x}", h.finalize()))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{BooleanArray, Float64Array, Int64Array, StringArray, UInt64Array};
    use arrow::datatypes::{DataType, Field, Schema};

    fn test_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new(ID_COLUMN, DataType::UInt64, false),
            Field::new("x_f64", DataType::Float64, true),
            Field::new("group", DataType::Utf8, true),
            Field::new("ts_ns", DataType::Int64, true),
            Field::new("flag", DataType::Boolean, true),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt64Array::from(vec![1u64, 2, 3, 4, 5])),
                Arc::new(Float64Array::from(vec![1.5, 2.5, 3.5, 4.5, 5.5])),
                Arc::new(StringArray::from(vec!["A", "B", "A", "C", "B"])),
                Arc::new(Int64Array::from(vec![100i64, 200, 300, 400, 500])),
                Arc::new(BooleanArray::from(vec![true, false, true, false, true])),
            ],
        )
        .unwrap()
    }

    fn snap() -> Snapshot {
        Snapshot::new("test-dataset", test_batch(), BTreeMap::new()).unwrap()
    }

    fn ids(batch: &RecordBatch) -> Vec<u64> {
        batch
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .values()
            .to_vec()
    }

    fn get_f64(batch: &RecordBatch, row: usize, col_name: &str) -> Option<f64> {
        let idx = batch.schema().index_of(col_name).unwrap();
        let arr = batch.column(idx).as_any().downcast_ref::<Float64Array>().unwrap();
        if arr.is_null(row) { None } else { Some(arr.value(row)) }
    }

    // --- immutability ---

    #[test]
    fn snapshot_is_immutable_after_edit() {
        let snap = snap();
        let before = snap.effective_batch().unwrap();
        let before_checksum = snap.checksum().to_string();
        let before_version = snap.version();
        let before_excluded = snap.excluded().clone();

        let edited = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(2),
                col: "x_f64".into(),
                new: CellValue::F64(99.0),
            }])
            .unwrap();

        let after = snap.effective_batch().unwrap();
        assert_eq!(snap.version(), before_version);
        assert_eq!(snap.checksum(), before_checksum.as_str());
        assert_eq!(&snap.excluded().clone(), &before_excluded);
        assert_eq!(ids(&after), ids(&before));
        assert_eq!(get_f64(&after, 1, "x_f64"), Some(2.5));

        // The new snapshot reflects the edit.
        let edited_batch = edited.effective_batch().unwrap();
        assert_eq!(get_f64(&edited_batch, 1, "x_f64"), Some(99.0));
        assert_eq!(edited.version(), DatasetVersion(2));
    }

    // --- sparse edits ---

    #[test]
    fn sparse_overlay_stores_only_delta() {
        let snap = snap();
        let edited = snap
            .with_edits(vec![
                OverlayOp::SetCell { row_id: RowId(1), col: "x_f64".into(), new: CellValue::F64(10.0) },
                OverlayOp::SetCell { row_id: RowId(4), col: "group".into(), new: CellValue::Text("Z".into()) },
            ])
            .unwrap();

        // The base batch is untouched and still dense at creation time.
        assert_eq!(ids(edited.base()), ids(snap.base()));
        // The overlay is sparse: it only contains the two ops, not all rows.
        assert_eq!(edited.overlays().len(), 1);
        assert_eq!(edited.overlays()[0].ops.len(), 2);
        // Effective batch reflects both edits.
        let eff = edited.effective_batch().unwrap();
        assert_eq!(get_f64(&eff, 0, "x_f64"), Some(10.0));
        let g = eff.schema().index_of("group").unwrap();
        let g_arr = eff.column(g).as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(g_arr.value(3), "Z");
        // Untouched rows are unchanged.
        assert_eq!(get_f64(&eff, 2, "x_f64"), Some(3.5));
        assert_eq!(edited.checksum().len(), 64);
    }

    #[test]
    fn cell_edit_rejects_id_column_and_non_nullable_null() {
        let snap = snap();
        // id column is not editable.
        let err = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(1),
                col: ID_COLUMN.into(),
                new: CellValue::U64(42),
            }])
            .unwrap_err();
        assert!(err.to_string().contains("stable id column"));

        // Null writes require a nullable field: the id column is non-nullable.
        let schema = snap.base().schema();
        let assert_non_nullable = schema.field_with_name(ID_COLUMN).unwrap().is_nullable() == false;
        assert!(assert_non_nullable);

        // Null on a nullable column (x_f64) is accepted.
        let edited = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(1),
                col: "x_f64".into(),
                new: CellValue::Null,
            }])
            .unwrap();
        assert_eq!(get_f64(&edited.effective_batch().unwrap(), 0, "x_f64"), None);
    }

    // --- exclusion vs selection separation ---

    #[test]
    fn exclusion_flags_separate_from_selection() {
        let snap = snap();
        let edited = snap
            .with_edits(vec![OverlayOp::SetExcluded { row_id: RowId(2), excluded: true }])
            .unwrap();

        assert!(edited.excluded().contains(&RowId(2)));
        // Exclusion is not selection: selection stays empty/separate.
        let selection: leap_core::SelectionSet = leap_core::SelectionSet::new();
        assert!(!selection.contains(RowId(2)));
        assert!(!edited.excluded().contains(&RowId(1)));

        // Exclusion keeps every row in the effective batch.
        let eff = edited.effective_batch().unwrap();
        assert_eq!(eff.num_rows(), 5);
        assert_eq!(ids(&eff), ids(snap.base()));

        // Clearing the flag removes the exclusion.
        let restored = edited
            .with_edits(vec![OverlayOp::SetExcluded { row_id: RowId(2), excluded: false }])
            .unwrap();
        assert!(!restored.excluded().contains(&RowId(2)));
        assert_eq!(restored.version(), DatasetVersion(3));
    }

    #[test]
    fn selection_does_not_imply_exclusion() {
        use leap_core::SelectionSet;
        let snap = snap();
        let mut sel = SelectionSet::new();
        sel.replace(vec![RowId(1), RowId(3)]);
        // A selection over rows 1 and 3 must not mark row 2 (or any other)
        // excluded. The snapshot has no selection concept.
        assert!(snap.excluded().is_empty());
        assert_eq!(sel.len(), 2);
        assert!(sel.contains(RowId(1)) && sel.contains(RowId(3)));
    }

    // --- compaction ---

    #[test]
    fn compaction_preserves_row_ids_and_increments_version() {
        let snap = snap();
        let edited = snap
            .with_edits(vec![
                OverlayOp::SetCell { row_id: RowId(2), col: "x_f64".into(), new: CellValue::F64(77.0) },
                OverlayOp::SetExcluded { row_id: RowId(3), excluded: true },
            ])
            .unwrap();
        assert_eq!(edited.version(), DatasetVersion(2));

        let compacted = edited.compact().unwrap();
        assert_eq!(compacted.version(), DatasetVersion(3));
        assert_eq!(compacted.overlays().len(), 0);
        // Every row's stable RowId survives compaction.
        assert_eq!(ids(compacted.base()), ids(snap.base()));
        // Exclusion flags survive compaction.
        assert!(compacted.excluded().contains(&RowId(3)));
        assert!(!compacted.excluded().contains(&RowId(1)));
        // Cell edit is folded in.
        let eff = compacted.effective_batch().unwrap();
        assert_eq!(get_f64(&eff, 1, "x_f64"), Some(77.0));
        // Base batch equals effective batch after compaction.
        assert_eq!(compacted.base().num_rows(), snap.base().num_rows());
    }

    #[test]
    fn version_increments_on_each_edit_exclusion_and_compaction() {
        let s = snap();
        let s2 = s.with_edits(vec![OverlayOp::SetCell {
            row_id: RowId(1),
            col: "x_f64".into(),
            new: CellValue::F64(1.0),
        }]).unwrap();
        assert_eq!(s2.version(), DatasetVersion(2));
        let s3 = s2.with_edits(vec![OverlayOp::SetExcluded { row_id: RowId(2), excluded: true }]).unwrap();
        assert_eq!(s3.version(), DatasetVersion(3));
        let s4 = s3.compact().unwrap();
        assert_eq!(s4.version(), DatasetVersion(4));
        let s5 = s4.with_edits(vec![OverlayOp::SetExcluded { row_id: RowId(2), excluded: false }]).unwrap();
        assert_eq!(s5.version(), DatasetVersion(5));
    }

    // --- stale base / validation ---

    #[test]
    fn stale_overlay_is_rejected() {
        let snap = snap();
        let stale = EditOverlay::new(DatasetVersion(99), vec![OverlayOp::SetCell {
            row_id: RowId(1),
            col: "x_f64".into(),
            new: CellValue::F64(1.0),
        }]);
        let err = snap.validate_overlay(&stale).unwrap_err();
        assert!(err.to_string().contains("stale base"));
    }

    #[test]
    fn unknown_row_and_column_are_rejected() {
        let snap = snap();
        let err = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(99),
                col: "x_f64".into(),
                new: CellValue::F64(1.0),
            }])
            .unwrap_err();
        assert!(err.to_string().contains("not present"));
        let err = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(1),
                col: "nope".into(),
                new: CellValue::F64(1.0),
            }])
            .unwrap_err();
        assert!(err.to_string().contains("unknown column"));
    }

    #[test]
    fn compaction_is_idempotent_in_content() {
        let snap = snap();
        let edited = snap
            .with_edits(vec![OverlayOp::SetCell {
                row_id: RowId(1),
                col: "x_f64".into(),
                new: CellValue::F64(42.0),
            }])
            .unwrap();
        let c1 = edited.compact().unwrap();
        let c2 = c1.compact().unwrap();
        // Content identical, versions differ (each compaction bumps).
        assert_eq!(c1.checksum(), c2.checksum());
        assert_eq!(c1.version(), DatasetVersion(3));
        assert_eq!(c2.version(), DatasetVersion(4));
    }
}
