//! Project persistence: `.leap` project directories.
//!
//! A project is stored as a directory containing:
//! * `objects/<sha256>.parquet` — immutable, content-addressed snapshot objects
//! * `metadata.sqlite` — a transactional SQLite manifest (snapshots, column
//!   metadata, named selection sets, saved analysis specs/results, current
//!   dataset version)
//! * `tmp/` — staging area for atomic rename
//!
//! Save order is crash-safe: Parquet bytes are written to `tmp/`, fsynced and
//! renamed into `objects/` *before* the manifest transaction begins. The
//! manifest commit happens in a single SQLite transaction; an interrupted
//! commit rolls back, leaving the previously committed project state intact.
//! Orphaned staged/object files are removed on reopen, never the objects
//! referenced by a committed snapshot.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use arrow::array::RecordBatch;
use leap_core::{ColumnMeta, DatasetVersion, SelectionSet};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Manifest schema version written by this build and accepted on reopen.
const SCHEMA_VERSION: &str = "1";

/// Errors produced by project save/reopen.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("serialization error: {0}")]
    Serde(String),
    /// Simulated mid-commit crash injected for recovery tests.
    #[error("crash injected at simulated crash point")]
    CrashInjected,
}

impl From<serde_json::Error> for ProjectError {
    fn from(e: serde_json::Error) -> Self {
        ProjectError::Serde(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ProjectError>;

/// A named selection set persisted with a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectionRecord {
    pub name: String,
    pub selection: SelectionSet,
}

/// A saved analysis: the request spec plus the result produced from it.
/// Both are opaque JSON payloads (typed by the caller) so this module stays
/// independent of any specific statistics method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisRecord {
    pub id: String,
    pub kind: String,
    pub dataset_version: DatasetVersion,
    pub spec: serde_json::Value,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
}

/// In-memory project state: dataset snapshot plus metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub dataset_id: String,
    pub version: DatasetVersion,
    pub snapshot: RecordBatch,
    /// Column metadata keyed by column name.
    pub columns: BTreeMap<String, ColumnMeta>,
    /// Named selection sets.
    pub selections: Vec<SelectionRecord>,
    /// Saved analysis specs/results.
    pub analyses: Vec<AnalysisRecord>,
}

/// Simulated crash points for mid-commit crash-recovery tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    /// After the object is durable, before the manifest transaction starts.
    AfterObjectsBeforeCommit,
    /// After the manifest transaction begins (a staged insert exists), before commit.
    InsideTransaction,
}

pub struct ProjectStore {
    root: PathBuf,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn modeling_type_str(mt: leap_core::ModelingType) -> &'static str {
    match mt {
        leap_core::ModelingType::Continuous => "continuous",
        leap_core::ModelingType::Nominal => "nominal",
        leap_core::ModelingType::Ordinal => "ordinal",
    }
}

impl ProjectStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        ProjectStore { root: root.as_ref().to_path_buf() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ensure_layout(&self) -> Result<()> {
        fs::create_dir_all(self.root.join("objects"))?;
        fs::create_dir_all(self.root.join("tmp"))?;
        Ok(())
    }

    fn sqlite_path(&self) -> PathBuf {
        self.root.join("metadata.sqlite")
    }

    fn parquet_bytes(batch: &RecordBatch) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        {
            let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, batch.schema(), None)?;
            writer.write(batch)?;
            writer.close()?;
        }
        Ok(buf)
    }

    /// Write the snapshot to tmp/, fsync, then atomically rename into
    /// objects/<sha256>.parquet. Returns the hash.
    fn write_object(&self, project: &Project) -> Result<String> {
        let bytes = Self::parquet_bytes(&project.snapshot)?;
        let hash = sha256_hex(&bytes);
        let tmp_path = self.root.join("tmp").join(format!("snapshot-{}.{}.tmp", project.version.0, hash));
        {
            let mut f = File::create(&tmp_path)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        let obj_path = self.root.join("objects").join(format!("{hash}.parquet"));
        if !obj_path.exists() {
            fs::rename(&tmp_path, &obj_path)?;
        } else {
            // Content-addressed: identical bytes already present. Discard the duplicate temp file.
            let _ = fs::remove_file(&tmp_path);
        }
        if let Ok(dir) = File::open(self.root.join("objects")) {
            let _ = dir.sync_all();
        }
        Ok(hash)
    }

    fn init_schema(conn: &rusqlite::Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS snapshots (
                version_id INTEGER PRIMARY KEY,
                dataset_id TEXT NOT NULL,
                parquet_hash TEXT NOT NULL,
                row_count INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS columns (
                name TEXT PRIMARY KEY,
                modeling_type TEXT NOT NULL,
                units TEXT,
                nullable INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS selections (
                name TEXT PRIMARY KEY,
                ids TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS analyses (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                dataset_version INTEGER NOT NULL,
                spec TEXT NOT NULL,
                result TEXT
            );",
        )?;
        Ok(())
    }

    /// Save `project`, overwriting any existing state for its dataset.
    pub fn save(&self, project: &Project) -> Result<DatasetVersion> {
        self.save_with_crash_point(project, None)
    }

    /// Save with a simulated crash point (used by crash-recovery tests).
    pub fn save_with_crash_point(
        &self,
        project: &Project,
        crash_point: Option<CrashPoint>,
    ) -> Result<DatasetVersion> {
        self.ensure_layout()?;
        if project.snapshot.num_rows() == 0 && project.snapshot.num_columns() == 0 {
            return Err(ProjectError::Validation("snapshot is empty".into()));
        }
        let hash = self.write_object(project)?;

        if matches!(crash_point, Some(CrashPoint::AfterObjectsBeforeCommit)) {
            return Err(ProjectError::CrashInjected);
        }

        let mut conn = rusqlite::Connection::open(self.sqlite_path())?;
        Self::init_schema(&conn)?;

        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO snapshots (version_id, dataset_id, parquet_hash, row_count)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(version_id) DO UPDATE SET
                dataset_id=excluded.dataset_id, parquet_hash=excluded.parquet_hash,
                row_count=excluded.row_count",
            rusqlite::params![
                project.version.0 as i64,
                project.dataset_id,
                hash,
                project.snapshot.num_rows() as i64,
            ],
        )?;

        if matches!(crash_point, Some(CrashPoint::InsideTransaction)) {
            drop(tx); // rollback
            return Err(ProjectError::CrashInjected);
        }

        tx.execute("DELETE FROM columns", [])?;
        for (name, meta) in &project.columns {
            tx.execute(
                "INSERT INTO columns (name, modeling_type, units, nullable) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    name,
                    modeling_type_str(meta.modeling_type),
                    meta.units.as_deref(),
                    meta.nullable as i64,
                ],
            )?;
        }

        tx.execute("DELETE FROM selections", [])?;
        for sel in &project.selections {
            tx.execute(
                "INSERT INTO selections (name, ids) VALUES (?1, ?2)",
                rusqlite::params![sel.name, serde_json::to_string(&sel.selection)?],
            )?;
        }

        tx.execute("DELETE FROM analyses", [])?;
        for a in &project.analyses {
            tx.execute(
                "INSERT INTO analyses (id, kind, dataset_version, spec, result) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    a.id,
                    a.kind,
                    a.dataset_version.0 as i64,
                    serde_json::to_string(&a.spec)?,
                    a.result.as_ref().map(|r| serde_json::to_string(r)).transpose()?,
                ],
            )?;
        }

        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('current_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![project.version.0.to_string()],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('dataset_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![project.dataset_id],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![SCHEMA_VERSION],
        )?;
        tx.commit()?;

        self.cleanup_orphans(&conn)?;
        Ok(project.version)
    }

    /// Remove orphan staged files and unreferenced objects. Never deletes an
    /// object referenced by a committed snapshot.
    fn cleanup_orphans(&self, conn: &rusqlite::Connection) -> Result<()> {
        let tmp = self.root.join("tmp");
        if tmp.exists() {
            for entry in fs::read_dir(&tmp)? {
                let entry = entry?;
                let _ = fs::remove_file(entry.path());
            }
        }
        let mut referenced = std::collections::BTreeSet::new();
        {
            let mut stmt = conn.prepare("SELECT parquet_hash FROM snapshots")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for r in rows {
                referenced.insert(r?);
            }
        }
        let objects = self.root.join("objects");
        if objects.exists() {
            for entry in fs::read_dir(&objects)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(stem) = name.strip_suffix(".parquet")
                    && !referenced.contains(stem)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }

    /// Reopen the project: load the committed current version, validate the
    /// referenced object, and clean up orphans.
    pub fn open(&self) -> Result<Project> {
        let sqlite_path = self.sqlite_path();
        if !self.root.is_dir() {
            return Err(ProjectError::Storage(format!(
                "project directory does not exist: {}",
                self.root.display()
            )));
        }
        if !sqlite_path.is_file() {
            return Err(ProjectError::Storage(format!(
                "project manifest not found: {}",
                sqlite_path.display()
            )));
        }
        self.ensure_layout()?;
        let conn = rusqlite::Connection::open(&sqlite_path)?;
        Self::init_schema(&conn)?;

        let schema_version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
            .optional()?;
        if let Some(found) = schema_version
            && found != SCHEMA_VERSION
        {
            return Err(ProjectError::Storage(format!(
                "unsupported schema version {found:?}; this build supports {SCHEMA_VERSION}"
            )));
        }

        let current: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='current_version'", [], |r| r.get(0))
            .optional()?;
        let version: u64 = current
            .as_deref()
            .ok_or_else(|| {
                ProjectError::Storage(format!(
                    "no project committed yet in {}",
                    self.root.display()
                ))
            })?
            .parse()
            .map_err(|_| ProjectError::Storage("bad current_version".into()))?;

        let dataset_id: String = conn
            .query_row("SELECT value FROM meta WHERE key='dataset_id'", [], |r| r.get(0))
            .unwrap_or_default();

        let (hash, row_count): (String, i64) = conn.query_row(
            "SELECT parquet_hash, row_count FROM snapshots WHERE version_id=?1",
            rusqlite::params![version as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let obj_path = self.root.join("objects").join(format!("{hash}.parquet"));
        if !obj_path.exists() {
            return Err(ProjectError::Validation(format!(
                "referenced object missing: {}",
                obj_path.display()
            )));
        }
        let mut bytes = Vec::new();
        File::open(&obj_path)?.read_to_end(&mut bytes)?;
        let actual = sha256_hex(&bytes);
        if actual != hash {
            return Err(ProjectError::Validation(format!(
                "checksum mismatch for object {}",
                obj_path.display()
            )));
        }

        let file = File::open(&obj_path)?;
        let builder = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(file)?;
        let mut reader = builder.build()?;
        let mut batches: Vec<RecordBatch> = Vec::new();
        for b in reader.by_ref() {
            batches.push(b?);
        }
        let schema = batches
            .first()
            .map(|b| b.schema())
            .ok_or_else(|| ProjectError::Validation("object contains no rows".into()))?;
        if batches.len() == 1 {
            let batch = batches.into_iter().next().unwrap();
            if batch.num_rows() != row_count as usize {
                return Err(ProjectError::Validation("row count mismatch after reopen".into()));
            }
            self.cleanup_orphans(&conn)?;
            return Ok(self.assemble(&conn, dataset_id, version, batch)?);
        }
        let batch = arrow::compute::concat_batches(&schema, &batches)?;
        if batch.num_rows() != row_count as usize {
            return Err(ProjectError::Validation("row count mismatch after reopen".into()));
        }
        self.cleanup_orphans(&conn)?;
        self.assemble(&conn, dataset_id, version, batch)
    }

    fn assemble(
        &self,
        conn: &rusqlite::Connection,
        dataset_id: String,
        version: u64,
        batch: RecordBatch,
    ) -> Result<Project> {
        let mut columns = BTreeMap::new();
        {
            let mut stmt = conn.prepare("SELECT name, modeling_type, units, nullable FROM columns")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?))
            })?;
            for r in rows {
                let (name, mt, units, nullable) = r?;
                let modeling_type = serde_json::from_value(serde_json::Value::String(mt))
                    .map_err(|_| ProjectError::Validation(format!("bad modeling_type for column {name}")))?;
                columns.insert(
                    name.clone(),
                    ColumnMeta {
                        name,
                        modeling_type,
                        units: leap_core::Units(units),
                        nullable: nullable != 0,
                    },
                );
            }
        }

        let mut selections = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT name, ids FROM selections ORDER BY name")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (name, ids) = r?;
                let selection: SelectionSet = serde_json::from_str(&ids)?;
                selections.push(SelectionRecord { name, selection });
            }
        }

        let mut analyses = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT id, kind, dataset_version, spec, result FROM analyses ORDER BY id")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            for r in rows {
                let (id, kind, dversion, spec, result) = r?;
                analyses.push(AnalysisRecord {
                    id,
                    kind,
                    dataset_version: DatasetVersion(dversion as u64),
                    spec: serde_json::from_str(&spec)?,
                    result: result.map(|r| serde_json::from_str(&r)).transpose()?,
                });
            }
        }

        Ok(Project {
            dataset_id,
            version: DatasetVersion(version),
            snapshot: batch,
            columns,
            selections,
            analyses,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Float64Array, Int64Array, StringArray, UInt64Array, BooleanArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use leap_core::ModelingType;
    use leap_core::RowId;
    use std::sync::Arc;

    fn sample_schema() -> Schema {
        Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("x", DataType::Float64, true),
            Field::new("label", DataType::Utf8, true),
        ])
    }

    fn sample_batch() -> RecordBatch {
        let schema = Arc::new(sample_schema());
        let ids = UInt64Array::from(vec![1, 2, 3, 4]);
        let x = Float64Array::from(vec![1.5, 2.5, 3.5, 4.5]);
        let label = StringArray::from(vec!["a", "b", "c", "d"]);
        RecordBatch::try_new(schema, vec![Arc::new(ids), Arc::new(x), Arc::new(label)]).unwrap()
    }

    fn sample_project() -> Project {
        let mut columns = BTreeMap::new();
        columns.insert(
            "id".to_string(),
            ColumnMeta {
                name: "id".to_string(),
                modeling_type: ModelingType::Nominal,
                units: leap_core::Units::none(),
                nullable: false,
            },
        );
        columns.insert(
            "x".to_string(),
            ColumnMeta {
                name: "x".to_string(),
                modeling_type: ModelingType::Continuous,
                units: leap_core::Units::new("mm"),
                nullable: true,
            },
        );
        columns.insert(
            "label".to_string(),
            ColumnMeta {
                name: "label".to_string(),
                modeling_type: ModelingType::Nominal,
                units: leap_core::Units::none(),
                nullable: true,
            },
        );
        let selections = vec![
            SelectionRecord {
                name: "selected".to_string(),
                selection: SelectionSet::from_ids([RowId(1), RowId(3)]),
            },
            SelectionRecord {
                name: "extremes".to_string(),
                selection: SelectionSet::from_ids([RowId(4)]),
            },
        ];
        let analyses = vec![AnalysisRecord {
            id: "ols-1".to_string(),
            kind: "ols".to_string(),
            dataset_version: DatasetVersion(1),
            spec: serde_json::json!({"x_col": "x", "y_col": "id", "intercept": true}),
            result: Some(serde_json::json!({"r_squared": 0.95, "n_used": 4})),
        }];
        Project {
            dataset_id: "dataset-1".to_string(),
            version: DatasetVersion(1),
            snapshot: sample_batch(),
            columns,
            selections,
            analyses,
        }
    }

    #[test]
    fn save_reopen_roundtrip_fidelity() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let project = sample_project();
        let v = store.save(&project).unwrap();
        assert_eq!(v, DatasetVersion(1));

        let reopened = store.open().unwrap();
        assert_eq!(reopened.dataset_id, project.dataset_id);
        assert_eq!(reopened.version, project.version);
        assert_eq!(reopened.snapshot.schema(), project.snapshot.schema());
        assert_eq!(reopened.snapshot.num_rows(), project.snapshot.num_rows());
        assert_eq!(reopened.columns, project.columns);
        let mut a = reopened.selections.clone(); a.sort_by(|x, y| x.name.cmp(&y.name));
        let mut b = project.selections.clone(); b.sort_by(|x, y| x.name.cmp(&y.name));
        assert_eq!(a, b);
        assert_eq!(reopened.analyses, project.analyses);

        // Snapshot content equality (column-by-column).
        for (a, b) in reopened.snapshot.columns().iter().zip(project.snapshot.columns()) {
            assert_eq!(a.as_ref(), b.as_ref());
        }
    }

    #[test]
    fn roundtrip_with_no_optional_analyses_result() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let mut project = sample_project();
        project.analyses[0].result = None;
        store.save(&project).unwrap();
        let reopened = store.open().unwrap();
        assert_eq!(reopened.analyses, project.analyses);
    }

    #[test]
    fn reopen_after_second_save_uses_newest_version() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let mut project = sample_project();
        store.save(&project).unwrap();

        project.version = DatasetVersion(2);
        project.snapshot = sample_batch(); // same content, new version
        project.analyses[0].dataset_version = DatasetVersion(2);
        store.save(&project).unwrap();

        let reopened = store.open().unwrap();
        assert_eq!(reopened.version, DatasetVersion(2));
        assert_eq!(reopened.analyses[0].dataset_version, DatasetVersion(2));
    }

    #[test]
    fn crash_after_objects_before_commit_preserves_prior_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = sample_project();
        store.save(&v1).unwrap();

        let mut v2 = sample_project();
        v2.version = DatasetVersion(2);
        let ids = UInt64Array::from(vec![10, 20, 30, 40]);
        v2.snapshot = RecordBatch::try_new(
            Arc::new(sample_schema()),
            vec![Arc::new(ids), v2.snapshot.column(1).clone(), v2.snapshot.column(2).clone()],
        )
        .unwrap();

        let err = store.save_with_crash_point(&v2, Some(CrashPoint::AfterObjectsBeforeCommit)).unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        // Prior state fully intact.
        let reopened = store.open().unwrap();
        assert_eq!(reopened.version, DatasetVersion(1));
        assert_eq!(reopened.columns, v1.columns);
        let mut a = reopened.selections.clone(); a.sort_by(|x, y| x.name.cmp(&y.name));
        let mut b = v1.selections.clone(); b.sort_by(|x, y| x.name.cmp(&y.name));
        assert_eq!(a, b);
        assert_eq!(reopened.analyses, v1.analyses);
        assert_eq!(reopened.snapshot.num_rows(), 4);
    }

    #[test]
    fn crash_inside_transaction_preserves_prior_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = sample_project();
        store.save(&v1).unwrap();

        let mut v2 = sample_project();
        v2.version = DatasetVersion(2);
        let err = store.save_with_crash_point(&v2, Some(CrashPoint::InsideTransaction)).unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        let reopened = store.open().unwrap();
        assert_eq!(reopened.version, DatasetVersion(1));
        assert_eq!(reopened.columns, v1.columns);
        let mut a = reopened.selections.clone(); a.sort_by(|x, y| x.name.cmp(&y.name));
        let mut b = v1.selections.clone(); b.sort_by(|x, y| x.name.cmp(&y.name));
        assert_eq!(a, b);
        assert_eq!(reopened.analyses, v1.analyses);
    }

    #[test]
    fn save_after_crash_succeeds_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = sample_project();
        store.save(&v1).unwrap();

        let mut v2 = sample_project();
        v2.version = DatasetVersion(2);
        // Crash inside the transaction on the first attempt.
        let _ = store.save_with_crash_point(&v2, Some(CrashPoint::InsideTransaction));

        // Retrying with the same payload succeeds; old state replaced by v2.
        store.save(&v2).unwrap();
        let reopened = store.open().unwrap();
        assert_eq!(reopened.version, DatasetVersion(2));
        assert_eq!(reopened.columns, v2.columns);
    }

    #[test]
    fn orphans_cleaned_on_open_after_crash() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        store.save(&sample_project()).unwrap();

        let mut v2 = sample_project();
        v2.version = DatasetVersion(2);
        let ids = UInt64Array::from(vec![7, 8, 9, 10]);
        v2.snapshot = RecordBatch::try_new(
            Arc::new(sample_schema()),
            vec![Arc::new(ids), v2.snapshot.column(1).clone(), v2.snapshot.column(2).clone()],
        )
        .unwrap();
        let _ = store.save_with_crash_point(&v2, Some(CrashPoint::AfterObjectsBeforeCommit));

        // Objects directory should contain the committed v1 object and the orphan v2 object.
        let objects_before: Vec<_> = fs::read_dir(dir.path().join("objects")).unwrap().collect();
        assert!(objects_before.len() >= 2, "expected orphan + committed objects");

        // Reopen: orphan removed, committed state intact.
        let reopened = store.open().unwrap();
        assert_eq!(reopened.version, DatasetVersion(1));
        let objects_after: Vec<_> = fs::read_dir(dir.path().join("objects")).unwrap().collect();
        assert_eq!(objects_after.len(), 1);
    }

    #[test]
    fn open_without_save_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let err = store.open().unwrap_err();
        assert!(matches!(err, ProjectError::Storage(_)));
    }

    #[test]
    fn tampered_object_detected() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        store.save(&sample_project()).unwrap();

        // Tamper with the object bytes.
        let objects = dir.path().join("objects");
        for entry in fs::read_dir(&objects).unwrap() {
            let path = entry.unwrap().path();
            let mut bytes = fs::read(&path).unwrap();
            bytes[0] ^= 0xFF;
            fs::write(&path, bytes).unwrap();
        }

        let err = store.open().unwrap_err();
        assert!(matches!(err, ProjectError::Validation(_)));
    }

    #[test]
    fn deterministic_object_bytes_across_saves() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let project = sample_project();
        store.save(&project).unwrap();
        // Saving the same content again (same version) must not duplicate objects.
        store.save(&project).unwrap();
        let objects: Vec<_> = fs::read_dir(dir.path().join("objects")).unwrap().collect();
        assert_eq!(objects.len(), 1);
    }

    #[test]
    fn int_and_bool_columns_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let schema = Arc::new(Schema::new(vec![
            Field::new("n", DataType::Int64, true),
            Field::new("flag", DataType::Boolean, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![1, 2, 3])),
                Arc::new(BooleanArray::from(vec![true, false, true])),
            ],
        )
        .unwrap();
        let mut project = sample_project();
        project.snapshot = batch.clone();
        project.columns.clear();
        store.save(&project).unwrap();
        let reopened = store.open().unwrap();
        assert_eq!(reopened.snapshot.num_rows(), 3);
        assert_eq!(reopened.snapshot.schema(), batch.schema());
    }
}
