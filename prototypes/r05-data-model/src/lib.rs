//! Isolated G2 research prototype: r05-data-model.
//!
//! Immutable Arrow RecordBatch snapshots with monotonic uint64 row ids,
//! sparse edit overlays (cell edits + row exclusion flags) with undo/redo
//! and compaction, and content-addressed Parquet objects + transactional
//! SQLite manifest with atomic commit / reopen and crash-recovery.
//!
//! Research prototype, not production code; the provisional contract it
//! follows is not frozen.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow::array::{
    Array,
    ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, Int64Array, Int64Builder,
    RecordBatch, StringArray, StringBuilder, UInt64Array, UInt32Array,
};
use arrow::datatypes::{DataType, Field, Schema};
use sha2::{Digest, Sha256};

/// Column name constants for the shared synthetic dataset (r05-synthetic-v1).
pub const COL_ID: &str = "id";
pub const COL_X: &str = "x_f64";
pub const COL_Y: &str = "y_f64";
pub const COL_GROUP: &str = "group";
pub const COL_TS: &str = "ts_ns";
pub const COL_FLAG: &str = "flag";

pub const SCHEMA_NAME: &str = "r05-synthetic-v1";
pub const GENERATOR_VERSION: u32 = 1;
pub const GENERATOR_SEED: u64 = 20261123;

/// Error type for the prototype.
#[derive(Debug)]
pub enum Error {
    Arrow(arrow::error::ArrowError),
    Parquet(parquet::errors::ParquetError),
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Validation(String),
    CrashInjected,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Arrow(e) => write!(f, "arrow error: {e}"),
            Error::Parquet(e) => write!(f, "parquet error: {e}"),
            Error::Sqlite(e) => write!(f, "sqlite error: {e}"),
            Error::Io(e) => write!(f, "io error: {e}"),
            Error::Validation(m) => write!(f, "validation error: {m}"),
            Error::CrashInjected => {
                write!(f, "crash injected at crash point (simulated mid-commit crash)")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<arrow::error::ArrowError> for Error {
    fn from(e: arrow::error::ArrowError) -> Self { Error::Arrow(e) }
}
impl From<parquet::errors::ParquetError> for Error {
    fn from(e: parquet::errors::ParquetError) -> Self { Error::Parquet(e) }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self { Error::Sqlite(e) }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self { Error::Io(e) }
}

pub type Result<T> = std::result::Result<T, Error>;

// ---------------------------------------------------------------------------
// Schema and synthetic data
// ---------------------------------------------------------------------------

/// Schema for the shared synthetic dataset (r05-synthetic-v1).
pub fn synthetic_schema() -> Schema {
    Schema::new(vec![
        Field::new(COL_ID, DataType::UInt64, false),
        Field::new(COL_X, DataType::Float64, true),
        Field::new(COL_Y, DataType::Float64, true),
        Field::new(COL_GROUP, DataType::Utf8, true),
        Field::new(COL_TS, DataType::Int64, true),
        Field::new(COL_FLAG, DataType::Boolean, true),
    ])
}

/// Deterministic xorshift64 PRNG (no external deps).
pub struct XorShift64(u64);

impl XorShift64 {
    pub fn new(seed: u64) -> Self { XorShift64(seed.max(1)) }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Generate a deterministic N-row synthetic dataset (seed 20261123).
pub fn generate_synthetic_batch(row_count: usize) -> Result<RecordBatch> {
    let mut rng = XorShift64::new(GENERATOR_SEED);
    let mut id = Vec::<u64>::with_capacity(row_count);
    let mut x = Vec::<f64>::with_capacity(row_count);
    let mut y = Vec::<f64>::with_capacity(row_count);
    let mut groups = Vec::<String>::with_capacity(row_count);
    let mut ts = Vec::<i64>::with_capacity(row_count);
    let mut flag = Vec::<bool>::with_capacity(row_count);
    for i in 0..row_count {
        id.push(i as u64 + 1); // stable monotonic row ids, never reused
        x.push(rng.next_f64() * 100.0);
        y.push(rng.next_f64() * 100.0);
        groups.push(["A", "B", "C"][(rng.next_u64() % 3) as usize].to_string());
        ts.push(1_700_000_000_000_000_000i64 + i as i64 * 1_000_000);
        flag.push(i % 2 == 0);
    }
    let batch = RecordBatch::try_new(
        Arc::new(synthetic_schema()),
        vec![
        Arc::new(UInt64Array::from(id)),
        Arc::new(Float64Array::from(x)),
        Arc::new(Float64Array::from(y)),
        Arc::new(StringArray::from(groups)),
        Arc::new(Int64Array::from(ts)),
        Arc::new(BooleanArray::from(flag)),
        ],
    )?;
    Ok(batch)
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

#[derive(Clone)]
/// An immutable snapshot pinning a DatasetVersion. The wrapped RecordBatch
/// is never mutated in place; edits create overlays.
pub struct Snapshot {
    pub dataset_id: String,
    pub version_id: u64,
    pub parent_versions: Vec<u64>,
    pub metadata: BTreeMap<String, String>,
    pub batch: RecordBatch,
    pub checksum: String,
}

impl Snapshot {
    pub fn new(
        dataset_id: impl Into<String>,
        version_id: u64,
        parent_versions: Vec<u64>,
        metadata: BTreeMap<String, String>,
        batch: RecordBatch,
    ) -> Result<Self> {
        let checksum = batch_checksum(&batch, &metadata)?;
        Ok(Snapshot {
            dataset_id: dataset_id.into(),
            version_id,
            parent_versions,
            metadata,
            batch,
            checksum,
        })
    }

    pub fn row_count(&self) -> usize {
        self.batch.num_rows()
    }
}

/// SHA-256 over the canonical parquet serialization of the batch plus the
/// JSON metadata map.
fn batch_checksum(batch: &RecordBatch, metadata: &BTreeMap<String, String>) -> Result<String> {
    let mut buf: Vec<u8> = Vec::new();
    {
        let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, batch.schema(), None)?;
        writer.write(batch)?;
        writer.close()?;
    }
    let meta_json = serde_json::to_string(metadata).map_err(|e| Error::Validation(e.to_string()))?;
    let mut h = Sha256::new();
    h.update(&buf);
    h.update(meta_json.as_bytes());
    Ok(format!("{:x}", h.finalize()))
}

// ---------------------------------------------------------------------------
// Edit overlays
// ---------------------------------------------------------------------------

/// A typed cell value (Null = explicit missing).
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    UInt64(u64),
    Float64(f64),
    String(String),
    Int64(i64),
    Boolean(bool),
    Null,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditOp {
    CellSet { row_id: u64, column: String, value: CellValue },
    CellDelete { row_id: u64, column: String },
    RowExclude { row_id: u64 },
}

/// A sparse overlay against a base snapshot version. Holds only the delta.
#[derive(Debug, Clone)]
pub struct Overlay {
    pub base_version_id: u64,
    pub ops: Vec<EditOp>,
}

impl Overlay {
    pub fn new(base_version_id: u64, ops: Vec<EditOp>) -> Self {
        Overlay { base_version_id, ops }
    }

    /// Validate against the base snapshot (version must match, row/column must exist).
    pub fn validate(&self, base: &Snapshot) -> Result<()> {
        if base.version_id != self.base_version_id {
            return Err(Error::Validation(format!(
                "stale base: overlay targets version {} but current snapshot is version {}",
                self.base_version_id, base.version_id
            )));
        }
        let rows: BTreeSet<u64> = base
            .batch
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or_else(|| Error::Validation("id column is not UInt64".into()))?
            .values()
            .iter()
            .copied()
            .collect();
        for op in &self.ops {
            match op {
                EditOp::CellSet { row_id, column, .. } | EditOp::CellDelete { row_id, column } => {
                    if !rows.contains(row_id) {
                        return Err(Error::Validation(format!("row_id {row_id} not in snapshot")));
                    }
                    if column == COL_ID {
                        return Err(Error::Validation("cannot edit the stable id column".into()));
                    }
                    if base.batch.schema().index_of(column).is_err() {
                        return Err(Error::Validation(format!("unknown column {column}")));
                    }
                }
                EditOp::RowExclude { row_id } => {
                    if !rows.contains(row_id) {
                        return Err(Error::Validation(format!("row_id {row_id} not in snapshot")));
                    }
                }
            }
        }
        Ok(())
    }

    /// Apply to the base snapshot (version-checked). The base batch is not mutated.
    pub fn apply(&self, base: &Snapshot) -> Result<RecordBatch> {
        self.validate(base)?;
        self.apply_to_batch(&base.batch)
    }

    /// Apply to a batch already derived from another overlay (chained).
    /// The caller is responsible for validating the base chain.
    pub fn apply_to_batch(&self, batch: &RecordBatch) -> Result<RecordBatch> {
        let schema = batch.schema();
        let id_arr = batch
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or_else(|| Error::Validation("id column is not UInt64".into()))?;
        let mut row_ids: Vec<u64> = Vec::with_capacity(batch.num_rows());
        let mut id_to_idx: HashMap<u64, usize> = HashMap::new();
        for i in 0..batch.num_rows() {
            row_ids.push(id_arr.value(i));
        }
        for (i, &r) in row_ids.iter().enumerate() {
            id_to_idx.insert(r, i);
        }

        let mut excluded: BTreeSet<u64> = BTreeSet::new();
        let mut col_edits: HashMap<(usize, usize), CellValue> = HashMap::new();
        for op in &self.ops {
            match op {
                EditOp::RowExclude { row_id } => {
                    if !id_to_idx.contains_key(row_id) {
                        return Err(Error::Validation(format!("row_id {row_id} not present in derived batch")));
                    }
                    excluded.insert(*row_id);
                }
                EditOp::CellSet { row_id, column, value } => {
                    let Some(&idx) = id_to_idx.get(row_id) else {
                        return Err(Error::Validation(format!("row_id {row_id} not present in derived batch")));
                    };
                    let col_idx = schema.index_of(column).map_err(|e| Error::Validation(format!("unknown column {column}: {e}")))?;
                    col_edits.insert((col_idx, idx), value.clone());
                }
                EditOp::CellDelete { row_id, column } => {
                    let Some(&idx) = id_to_idx.get(row_id) else {
                        return Err(Error::Validation(format!("row_id {row_id} not present in derived batch")));
                    };
                    let col_idx = schema.index_of(column).map_err(|e| Error::Validation(format!("unknown column {column}: {e}")))?;
                    col_edits.insert((col_idx, idx), CellValue::Null);
                }
            }
        }

        let keep: Vec<bool> = row_ids.iter().map(|r| !excluded.contains(r)).collect();
        let mut new_cols: Vec<ArrayRef> = Vec::new();
        for (col_idx, field) in schema.fields().iter().enumerate() {
            let col_edit_map: BTreeMap<usize, CellValue> = col_edits
                .iter()
                .filter(|((c, _), _)| *c == col_idx)
                .map(|((_, i), v)| (*i, v.clone()))
                .collect();
            let new_arr = build_column(field.data_type(), batch.column(col_idx), &keep, &col_edit_map)?;
            new_cols.push(new_arr);
        }
        let new_batch = RecordBatch::try_new(schema.clone(), new_cols)?;
        Ok(new_batch)
    }
}

/// Build a new column applying row exclusions (`keep`) and cell edits.
fn build_column(
    data_type: &DataType,
    arr: &ArrayRef,
    keep: &[bool],
    edits: &BTreeMap<usize, CellValue>,
) -> Result<ArrayRef> {
    let kept: Vec<usize> = (0..keep.len()).filter(|&i| keep[i]).collect();
    match data_type {
        DataType::UInt64 => {
            let src = arr.as_any().downcast_ref::<UInt64Array>().unwrap();
            let mut out = Vec::with_capacity(kept.len());
            for i in kept {
                match edits.get(&i) {
                    Some(CellValue::UInt64(v)) => out.push(*v),
                    Some(_) => return Err(Error::Validation("id column cannot be deleted or nulled".into())),
                    None => out.push(src.value(i)),
                }
            }
            Ok(Arc::new(UInt64Array::from(out)))
        }
        DataType::Float64 => {
            let src = arr.as_any().downcast_ref::<Float64Array>().unwrap();
            let mut builder = Float64Builder::new();
            for i in kept {
                match edits.get(&i) {
                    Some(CellValue::Float64(v)) => builder.append_value(*v),
                    Some(CellValue::Null) => builder.append_null(),
                    Some(_) => return Err(Error::Validation("type mismatch for Float64 column".into())),
                    None if src.is_null(i) => builder.append_null(),
                    None => builder.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Utf8 => {
            let src = arr.as_any().downcast_ref::<StringArray>().unwrap();
            let mut builder = StringBuilder::new();
            for i in kept {
                match edits.get(&i) {
                    Some(CellValue::String(s)) => builder.append_value(s),
                    Some(CellValue::Null) => builder.append_null(),
                    Some(_) => return Err(Error::Validation("type mismatch for Utf8 column".into())),
                    None if src.is_null(i) => builder.append_null(),
                    None => builder.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Int64 => {
            let src = arr.as_any().downcast_ref::<Int64Array>().unwrap();
            let mut builder = Int64Builder::new();
            for i in kept {
                match edits.get(&i) {
                    Some(CellValue::Int64(v)) => builder.append_value(*v),
                    Some(CellValue::Null) => builder.append_null(),
                    Some(_) => return Err(Error::Validation("type mismatch for Int64 column".into())),
                    None if src.is_null(i) => builder.append_null(),
                    None => builder.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Boolean => {
            let src = arr.as_any().downcast_ref::<BooleanArray>().unwrap();
            let mut builder = BooleanBuilder::new();
            for i in kept {
                match edits.get(&i) {
                    Some(CellValue::Boolean(b)) => builder.append_value(*b),
                    Some(CellValue::Null) => builder.append_null(),
                    Some(_) => return Err(Error::Validation("type mismatch for Boolean column".into())),
                    None if src.is_null(i) => builder.append_null(),
                    None => builder.append_value(src.value(i)),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        _ => Err(Error::Validation(format!("unsupported column type {data_type:?}"))),
    }
}

// ---------------------------------------------------------------------------
// Session: undo/redo over chained overlays
// ---------------------------------------------------------------------------

pub const MAX_HISTORY: usize = 100;

pub struct EditSession {
    pub base: Snapshot,
    undo_stack: Vec<Overlay>,
    redo_stack: Vec<Overlay>,
}

impl EditSession {
    pub fn new(base: Snapshot) -> Self {
        EditSession { base, undo_stack: Vec::new(), redo_stack: Vec::new() }
    }

    /// Current effective batch (base + all active overlays, applied in order).
    pub fn effective_batch(&self) -> Result<RecordBatch> {
        let mut batch = self.base.batch.clone();
        for (i, overlay) in self.undo_stack.iter().enumerate() {
            if i == 0 {
                // first overlay carries the base version check
                overlay.validate(&self.base)?;
            }
            batch = overlay.apply_to_batch(&batch)?;
        }
        Ok(batch)
    }

    /// Commit a new overlay. Invalidates the redo branch. History is bounded.
    pub fn commit_edit(&mut self, ops: Vec<EditOp>) -> Result<()> {
        let overlay = Overlay::new(self.base.version_id, ops);
        overlay.validate(&self.base)?;
        // verify the overlay composes on top of the current chain
        let mut batch = self.base.batch.clone();
        for o in &self.undo_stack {
            batch = o.apply_to_batch(&batch)?;
        }
        let _ = overlay.apply_to_batch(&batch)?;
        self.undo_stack.push(overlay);
        if self.undo_stack.len() > MAX_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        Ok(())
    }

    /// Undo the most recent committed overlay. Returns false when empty.
    pub fn undo(&mut self) -> bool {
        if let Some(overlay) = self.undo_stack.pop() {
            self.redo_stack.push(overlay);
            true
        } else {
            false
        }
    }

    /// Redo the most recently undone overlay. Returns false when empty.
    pub fn redo(&mut self) -> bool {
        if let Some(overlay) = self.redo_stack.pop() {
            self.undo_stack.push(overlay);
            true
        } else {
            false
        }
    }

    pub fn undo_depth(&self) -> usize { self.undo_stack.len() }
    pub fn redo_depth(&self) -> usize { self.redo_stack.len() }

    /// Materialize the current effective batch as a new immutable snapshot.
    pub fn compact(&self) -> Result<Snapshot> {
        let batch = self.effective_batch()?;
        let mut parent = vec![self.base.version_id];
        parent.sort_unstable();
        parent.dedup();
        let new_version = self.base.version_id + 1;
        let mut metadata = self.base.metadata.clone();
        metadata.insert("compaction".to_string(), "true".to_string());
        Snapshot::new(self.base.dataset_id.clone(), new_version, parent, metadata, batch)
    }
}

// ---------------------------------------------------------------------------
// Sorting helper (stable)
// ---------------------------------------------------------------------------

/// Return row indices that sort `batch` by `column` ascending.
/// Stable: rows with equal keys keep their original relative order.
pub fn stable_sort_indices(batch: &RecordBatch, column: &str) -> Result<Vec<usize>> {
    let idx = batch
        .schema()
        .index_of(column)
        .map_err(|e| Error::Validation(format!("unknown column {column}: {e}")))?;
    let arr = batch.column(idx);
    let mut keys: Vec<f64> = Vec::with_capacity(batch.num_rows());
    match arr.data_type() {
        DataType::Float64 => {
            let s = arr.as_any().downcast_ref::<Float64Array>().unwrap();
            for i in 0..batch.num_rows() {
                keys.push(if s.is_null(i) { f64::NAN } else { s.value(i) });
            }
        }
        DataType::UInt64 => {
            let s = arr.as_any().downcast_ref::<UInt64Array>().unwrap();
            for i in 0..batch.num_rows() {
                keys.push(s.value(i) as f64);
            }
        }
        DataType::Int64 => {
            let s = arr.as_any().downcast_ref::<Int64Array>().unwrap();
            for i in 0..batch.num_rows() {
                keys.push(s.value(i) as f64);
            }
        }
        _ => return Err(Error::Validation(format!("unsupported sort column type {:?}", arr.data_type()))),
    }
    let mut idx: Vec<usize> = (0..batch.num_rows()).collect();
    idx.sort_by(|&a, &b| keys[a].partial_cmp(&keys[b]).unwrap_or(std::cmp::Ordering::Equal));
    Ok(idx)
}

/// Materialize a sorted view of a batch by stable sort. Returns a new batch.
pub fn sorted_view(batch: &RecordBatch, column: &str) -> Result<RecordBatch> {
    let indices = stable_sort_indices(batch, column)?;
    let idx_arr = UInt32Array::from(indices.iter().map(|&i| i as u32).collect::<Vec<u32>>());
    let mut cols: Vec<ArrayRef> = Vec::new();
    for col in batch.columns() {
        cols.push(arrow::compute::take(col, &idx_arr, None)?);
    }
    RecordBatch::try_new(batch.schema(), cols).map_err(Into::into)
}

// ---------------------------------------------------------------------------
// Persistence: content-addressed objects + SQLite manifest
// ---------------------------------------------------------------------------

pub struct ProjectDir {
    pub root: PathBuf,
}

/// Simulated crash points for mid-commit recovery tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    /// Crash after object bytes are durable, before the manifest transaction starts.
    AfterObjectsBeforeCommit,
    /// Crash after the manifest transaction begins and a staged insert exists,
    /// before commit (simulated by rollback).
    InsideTransaction,
}

impl ProjectDir {
    pub fn new(root: impl AsRef<Path>) -> Self {
        ProjectDir { root: root.as_ref().to_path_buf() }
    }

    fn ensure_layout(&self) -> Result<()> {
        fs::create_dir_all(self.root.join("objects"))?;
        fs::create_dir_all(self.root.join("tmp"))?;
        Ok(())
    }

    fn sqlite_path(&self) -> PathBuf {
        self.root.join("metadata.sqlite")
    }

    /// Write a snapshot's parquet bytes to tmp/, fsync, hash, rename into
    /// objects/<hash>.parquet. Returns the object path and the hash.
    fn write_object(&self, snapshot: &Snapshot) -> Result<(PathBuf, String)> {
        self.ensure_layout()?;
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, snapshot.batch.schema(), None)?;
            writer.write(&snapshot.batch)?;
            writer.close()?;
        }
        let hash = format!("{:x}", Sha256::digest(&buf));
        let tmp_path = self.root.join("tmp").join(format!("snapshot-{}.parquet.tmp", snapshot.version_id));
        {
            let mut f = File::create(&tmp_path)?;
            f.write_all(&buf)?;
            f.sync_all()?;
        }
        let obj_path = self.root.join("objects").join(format!("{hash}.parquet"));
        // atomic rename into place (same filesystem)
        fs::rename(&tmp_path, &obj_path)?;
        if let Ok(dir) = File::open(self.root.join("objects")) {
            let _ = dir.sync_all();
        }
        Ok((obj_path, hash))
    }

    /// Save a snapshot: objects durable, then manifest commit in one transaction.
    /// `crash_point` simulates a crash at a given point (for recovery tests).
    pub fn save(&self, snapshot: &Snapshot, crash_point: Option<CrashPoint>) -> Result<u64> {
        self.ensure_layout()?;
        let (_obj_path, obj_hash) = self.write_object(snapshot)?;

        if matches!(crash_point, Some(CrashPoint::AfterObjectsBeforeCommit)) {
            // simulated crash: object durable, no manifest commit
            return Err(Error::CrashInjected);
        }

        let mut conn = rusqlite::Connection::open(self.sqlite_path())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS snapshots (
                version_id INTEGER PRIMARY KEY,
                dataset_id TEXT NOT NULL,
                parquet_hash TEXT NOT NULL,
                checksum TEXT NOT NULL,
                row_count INTEGER NOT NULL,
                metadata TEXT NOT NULL,
                parent_versions TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;

        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO snapshots (version_id, dataset_id, parquet_hash, checksum, row_count, metadata, parent_versions)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(version_id) DO UPDATE SET
                parquet_hash=excluded.parquet_hash, checksum=excluded.checksum,
                row_count=excluded.row_count, metadata=excluded.metadata,
                parent_versions=excluded.parent_versions",
            rusqlite::params![
                snapshot.version_id as i64,
                snapshot.dataset_id,
                obj_hash,
                snapshot.checksum,
                snapshot.batch.num_rows() as i64,
                serde_json::to_string(&snapshot.metadata).map_err(|e| Error::Validation(e.to_string()))?,
                serde_json::to_string(&snapshot.parent_versions).map_err(|e| Error::Validation(e.to_string()))?,
            ],
        )?;

        if matches!(crash_point, Some(CrashPoint::InsideTransaction)) {
            // simulated crash mid-transaction: drop the transaction (rollback)
            drop(tx);
            return Err(Error::CrashInjected);
        }

        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('current_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![snapshot.version_id.to_string()],
        )?;
        tx.commit()?;

        self.cleanup_orphans(&conn)?;
        Ok(snapshot.version_id)
    }

    /// Remove orphan staged files and unreferenced objects. Never deletes an
    /// object reachable from a committed snapshot.
    fn cleanup_orphans(&self, conn: &rusqlite::Connection) -> Result<()> {
        for entry in fs::read_dir(self.root.join("tmp"))? {
            let entry = entry?;
            let _ = fs::remove_file(entry.path());
        }
        let mut referenced: BTreeSet<String> = BTreeSet::new();
        {
            let mut stmt = conn.prepare("SELECT parquet_hash FROM snapshots")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                referenced.insert(r?);
            }
        }
        for entry in fs::read_dir(self.root.join("objects"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(stem) = name.strip_suffix(".parquet")
                && !referenced.contains(stem)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// Reopen the project: read current version from the manifest, validate
    /// and load the parquet object. Cleans orphan staged files and
    /// unreferenced objects.
    pub fn open(&self) -> Result<(u64, RecordBatch)> {
        self.ensure_layout()?;
        let conn = rusqlite::Connection::open(self.sqlite_path())?;
        let current: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='current_version'", [], |r| r.get::<_, String>(0))
            .ok();
        let version: u64 = match current {
            Some(v) => v.parse().map_err(|_| Error::Validation("bad current_version".into()))?,
            None => return Err(Error::Validation("no snapshots committed yet".into())),
        };
        let row_hash: String = conn.query_row(
            "SELECT parquet_hash FROM snapshots WHERE version_id=?1",
            rusqlite::params![version as i64],
            |r| r.get(0),
        )?;
        let obj_path = self.root.join("objects").join(format!("{row_hash}.parquet"));
        if !obj_path.exists() {
            return Err(Error::Validation(format!("referenced object missing: {}", obj_path.display())));
        }
        let mut bytes = Vec::new();
        File::open(&obj_path)?.read_to_end(&mut bytes)?;
        let actual = format!("{:x}", Sha256::digest(&bytes));
        if actual != row_hash {
            return Err(Error::Validation(format!("checksum mismatch for object {}", obj_path.display())));
        }
        let file = File::open(&obj_path)?;
        let builder = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(file)?;
        let mut reader = builder.build()?;
        let mut batches: Vec<RecordBatch> = Vec::new();
        for b in reader.by_ref() {
            batches.push(b?);
        }
        let merged = if batches.len() == 1 {
            batches.into_iter().next().unwrap()
        } else {
            arrow::compute::concat_batches(&Arc::new(synthetic_schema()), &batches)?
        };
        self.cleanup_orphans(&conn)?;
        Ok((version, merged))
    }
}

#[cfg(test)]
mod tests;
