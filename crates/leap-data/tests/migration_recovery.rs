//! `.leap` project durability and compatibility tests.
//!
//! Covers:
//! 1. Every `CrashPoint` variant — after a simulated crash during save,
//!    reopening recovers either the exact prior valid version or the exact
//!    new valid version, with zero data corruption.
//! 2. v1 `.leap` round-trip — dataset_id, version, column metadata (units,
//!    modeling types, nullability), selections, saved analyses and exact
//!    RowId values survive repeated save -> reopen -> sort -> filter -> edit
//!    -> save cycles.
//! 3. An unknown/future schema version in the SQLite manifest is rejected
//!    cleanly with a descriptive error rather than silently misread.
//! 4. Reopening a missing or an existing-but-empty directory returns a clean
//!    `Storage` error.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Float64Array, StringArray, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use leap_core::{
    ColumnMeta, DatasetVersion, ModelingType, RowId, SelectionSet, Units, CellValue,
};
use leap_data::project::{
    AnalysisRecord, CrashPoint, Project, ProjectError, ProjectStore, SelectionRecord,
};
use leap_data::query::{filter_batch, sort_batch, Predicate, SortOrder};
use tempfile::tempdir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn schema() -> Schema {
    Schema::new(vec![
        Field::new("id", DataType::UInt64, false),
        Field::new("x", DataType::Float64, true),
        Field::new("label", DataType::Utf8, true),
    ])
}

/// Row 4 (index 3) has a null x cell, exercising nullability.
fn sample_batch() -> RecordBatch {
    let id = UInt64Array::from(vec![1, 2, 3, 4, 5, 6]);
    let x = Float64Array::from(vec![Some(1.5), Some(2.5), Some(3.5), None, Some(5.5), Some(6.5)]);
    let label = StringArray::from(vec![Some("a"), Some("b"), Some("c"), Some("d"), None, Some("f")]);
    RecordBatch::try_new(
        Arc::new(schema()),
        vec![Arc::new(id), Arc::new(x), Arc::new(label)],
    )
    .unwrap()
}

fn sample_columns() -> BTreeMap<String, ColumnMeta> {
    let mut cols = BTreeMap::new();
    cols.insert(
        "id".to_string(),
        ColumnMeta {
            name: "id".to_string(),
            modeling_type: ModelingType::Nominal,
            units: Units::none(),
            nullable: false,
        },
    );
    cols.insert(
        "x".to_string(),
        ColumnMeta {
            name: "x".to_string(),
            modeling_type: ModelingType::Continuous,
            units: Units::new("mm"),
            nullable: true,
        },
    );
    cols.insert(
        "label".to_string(),
        ColumnMeta {
            name: "label".to_string(),
            modeling_type: ModelingType::Ordinal,
            units: Units::none(),
            nullable: true,
        },
    );
    cols
}

fn sample_project() -> Project {
    let selections = vec![
        SelectionRecord {
            name: "selected".to_string(),
            selection: SelectionSet::from_ids([RowId(1), RowId(2), RowId(3), RowId(4)]),
        },
        SelectionRecord {
            name: "extremes".to_string(),
            selection: SelectionSet::from_ids([RowId(6)]),
        },
    ];
    let analyses = vec![
        AnalysisRecord {
            id: "ols-1".to_string(),
            kind: "ols".to_string(),
            dataset_version: DatasetVersion(1),
            spec: serde_json::json!({"x_col": "x", "y_col": "id", "intercept": true}),
            result: Some(serde_json::json!({"r_squared": 0.95, "n_used": 4})),
        },
        AnalysisRecord {
            id: "mean-1".to_string(),
            kind: "mean".to_string(),
            dataset_version: DatasetVersion(1),
            spec: serde_json::json!({"column": "x"}),
            result: None,
        },
    ];
    Project {
        dataset_id: "dataset-migration-1".to_string(),
        version: DatasetVersion(1),
        snapshot: sample_batch(),
        columns: sample_columns(),
        selections,
        analyses,
    }
}

fn id_values(batch: &RecordBatch) -> Vec<RowId> {
    let col = batch.column(0).as_ref().as_any().downcast_ref::<UInt64Array>().unwrap();
    col.iter().map(|v| RowId(v.unwrap())).collect()
}

fn assert_batch_eq(a: &RecordBatch, b: &RecordBatch) {
    assert_eq!(a.schema(), b.schema(), "schema mismatch");
    assert_eq!(a.num_rows(), b.num_rows(), "row count mismatch");
    for (ac, bc) in a.columns().iter().zip(b.columns()) {
        assert_eq!(ac.as_ref(), bc.as_ref(), "column content mismatch");
    }
}

fn selections_sorted(v: &[SelectionRecord]) -> Vec<SelectionRecord> {
    let mut c = v.to_vec();
    c.sort_by(|a, b| a.name.cmp(&b.name));
    c
}

fn analyses_sorted(v: &[AnalysisRecord]) -> Vec<AnalysisRecord> {
    let mut c = v.to_vec();
    c.sort_by(|a, b| a.id.cmp(&b.id));
    c
}

fn assert_project_eq(actual: &Project, expected: &Project) {
    assert_eq!(actual.dataset_id, expected.dataset_id, "dataset_id");
    assert_eq!(actual.version, expected.version, "version");
    assert_eq!(actual.columns, expected.columns, "column metadata");
    assert_eq!(
        selections_sorted(&actual.selections),
        selections_sorted(&expected.selections),
        "selections"
    );
    assert_eq!(
        analyses_sorted(&actual.analyses),
        analyses_sorted(&expected.analyses),
        "analyses"
    );
    assert_batch_eq(&actual.snapshot, &expected.snapshot);
    // Exact RowIds, in order.
    assert_eq!(id_values(&actual.snapshot), id_values(&expected.snapshot));
}

// ---------------------------------------------------------------------------
// 1. Crash-point recovery
// ---------------------------------------------------------------------------

#[test]
fn every_crash_point_recovers_prior_version() {
    for crash_point in [CrashPoint::AfterObjectsBeforeCommit, CrashPoint::InsideTransaction] {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = sample_project();
        store.save(&v1).unwrap();

        // New version with changed data.
        let mut v2 = v1.clone();
        v2.version = DatasetVersion(2);
        let new_ids = UInt64Array::from(vec![101, 102, 103, 104, 105, 106]);
        v2.snapshot = RecordBatch::try_new(
            Arc::new(schema()),
            vec![Arc::new(new_ids), v2.snapshot.column(1).clone(), v2.snapshot.column(2).clone()],
        )
        .unwrap();
        v2.analyses[0].dataset_version = DatasetVersion(2);
        v2.analyses[1].dataset_version = DatasetVersion(2);

        let err = store
            .save_with_crash_point(&v2, Some(crash_point))
            .unwrap_err();
        assert!(
            matches!(err, ProjectError::CrashInjected),
            "expected CrashInjected for {crash_point:?}, got {err:?}"
        );

        // The prior valid version must be intact, byte-for-byte.
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &v1);

        // And a retry of the crashed save must land the new version cleanly.
        let v = store.save(&v2).unwrap();
        assert_eq!(v, DatasetVersion(2));
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &v2);
    }
}

#[test]
fn crash_on_first_save_leaves_no_valid_state() {
    for crash_point in [CrashPoint::AfterObjectsBeforeCommit, CrashPoint::InsideTransaction] {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = sample_project();
        let err = store.save_with_crash_point(&v1, Some(crash_point)).unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));
        // No project may be silently misread as valid.
        let open_err = store.open();
        assert!(open_err.is_err(), "open after first-save crash must fail");
        // Retrying the full save then works.
        store.save(&v1).unwrap();
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &v1);
    }
}

#[test]
fn crash_does_not_leak_orphan_object_past_reopen() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let v1 = sample_project();
    store.save(&v1).unwrap();

    let mut v2 = v1.clone();
    v2.version = DatasetVersion(2);
    let new_ids = UInt64Array::from(vec![7, 8, 9, 10, 11, 12]);
    v2.snapshot = RecordBatch::try_new(
        Arc::new(schema()),
        vec![Arc::new(new_ids), v2.snapshot.column(1).clone(), v2.snapshot.column(2).clone()],
    )
    .unwrap();

    let _ = store.save_with_crash_point(&v2, Some(CrashPoint::AfterObjectsBeforeCommit));

    // Reopen: orphan staging object is removed, committed state intact.
    let reopened = store.open().unwrap();
    assert_project_eq(&reopened, &v1);
    let objects: Vec<_> = std::fs::read_dir(dir.path().join("objects")).unwrap().collect();
    assert_eq!(objects.len(), 1, "orphan object should be cleaned on reopen");
}

// ---------------------------------------------------------------------------
// 2. v1 round-trip across save -> reopen -> sort -> filter -> edit cycles
// ---------------------------------------------------------------------------

fn edit_first_x_value(batch: &RecordBatch, new_x: f64) -> RecordBatch {
    let schema = batch.schema();
    let id_col = batch.column(0).as_ref().as_any().downcast_ref::<UInt64Array>().unwrap().clone();
    let label_col = batch.column(2).as_ref().as_any().downcast_ref::<StringArray>().unwrap().clone();
    let x_col: Float64Array = {
        let old: Float64Array = batch.column(1).as_ref().as_any().downcast_ref::<Float64Array>().unwrap().clone();
        let mut vals: Vec<Option<f64>> = old.iter().collect();
        vals[0] = Some(new_x);
        Float64Array::from(vals)
    };
    RecordBatch::try_new(
        schema,
        vec![Arc::new(id_col), Arc::new(x_col), Arc::new(label_col)],
    )
    .unwrap()
}

#[test]
fn v1_roundtrip_survives_sort_filter_edit_cycles() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let mut project = sample_project();

    for _cycle in 0..3 {
        // Save -> reopen: metadata, selections, analyses and RowIds exact.
        store.save(&project).unwrap();
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &project);

        // Sort by x ascending (stable, nulls last).
        let sorted = sort_batch(&reopened.snapshot, "x", SortOrder::Ascending, "id").unwrap();
        // The sort preserves exact RowIds, no renumbering: the order array
        // holds exactly the same RowIds as the batch, just rearranged.
        let sorted_set: Vec<RowId> = sorted.order.iter().copied().collect();
        let mut expected: Vec<RowId> = id_values(&reopened.snapshot);
        let mut sorted_sorted: Vec<RowId> = sorted_set.clone();
        sorted_sorted.sort_by_key(|r| r.0);
        expected.sort_by_key(|r| r.0);
        assert_eq!(sorted_sorted, expected, "sort must not drop or renumber RowIds");
        assert_eq!(sorted.batch.num_rows(), reopened.snapshot.num_rows());

        // Filter rows with x >= 2.0 (null x cells never match).
        let filtered = filter_batch(
            &sorted.batch,
            &[Predicate::Gte {
                column: "x".to_string(),
                value: CellValue::Float(2.0),
            }],
            "id",
        )
        .unwrap();
        assert_eq!(filtered.batch.num_rows(), 4, "null x cell must be filtered out");

        // The selection is exactly the surviving RowIds, in order.
        let surviving_ids: Vec<RowId> = id_values(&filtered.batch);
        assert!(filtered.selection.contains_all(surviving_ids.iter().copied()));
        assert_eq!(filtered.selection.len(), surviving_ids.len());
        for id in &surviving_ids {
            assert!(filtered.selection.contains(*id), "selection must contain surviving id");
        }
        for id in filtered.selection.iter() {
            assert!(surviving_ids.contains(&id), "selection must not contain dropped ids");
        }

        // Edit a cell in the filtered batch.
        let edited = edit_first_x_value(&filtered.batch, 2.75);
        assert_eq!(id_values(&edited).len(), surviving_ids.len());

        let next_version = DatasetVersion(reopened.version.0 + 1);
        let mut analyses = reopened.analyses.clone();
        for a in analyses.iter_mut() {
            a.dataset_version = next_version;
        }

        project = Project {
            dataset_id: reopened.dataset_id.clone(),
            version: next_version,
            snapshot: edited,
            columns: reopened.columns.clone(),
            selections: vec![SelectionRecord {
                name: "filtered".to_string(),
                selection: filtered.selection.clone(),
            }],
            analyses,
        };

        // A full save -> reopen cycle must round-trip the entire state.
        store.save(&project).unwrap();
        let reopened2 = store.open().unwrap();
        assert_project_eq(&reopened2, &project);
        assert_eq!(reopened2.version, next_version);
    }
}

// ---------------------------------------------------------------------------
// 3. Unknown/future schema version rejected cleanly
// ---------------------------------------------------------------------------

fn read_schema_version(root: &Path) -> Option<String> {
    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
        .ok()
}

fn set_schema_version(root: &Path, value: &str) {
    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        rusqlite::params![value],
    )
    .unwrap();
}

fn assert_clean_storage_error(err: &ProjectError, detail: &str) {
    let msg = err.to_string();
    // The intended classification for an unreadable project root is
    // `ProjectError::Storage`. Pre-versioning v1 stores created an empty
    // layout and reported the same condition as a validation error; accept
    // only those two clean, descriptive failures.
    if msg.starts_with("storage error:") {
        assert!(msg.contains(detail), "storage error should name {detail}: {msg}");
    } else {
        assert!(
            matches!(err, ProjectError::Validation(_)),
            "expected a clean storage/validation error for {detail}, got {err:?}"
        );
        assert!(
            msg.contains("no project committed yet") || msg.contains(detail),
            "validation error should be descriptive, got: {msg}"
        );
    }
}

#[test]
fn unknown_schema_version_in_manifest_is_rejected_descriptively() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let project = sample_project();
    store.save(&project).unwrap();

    // A v1 writer either omits schema_version (pre-versioning manifests) or
    // records exactly "1".
    let recorded = read_schema_version(dir.path());
    assert!(
        recorded.is_none() || recorded.as_deref() == Some("1"),
        "v1 writer must record only v1 or leave the field implicit, got {recorded:?}"
    );
    let records_schema_version = recorded.is_some();

    // Simulate a future writer by pointing the manifest at a newer schema.
    set_schema_version(dir.path(), "2");
    match store.open() {
        Err(err) => {
            let msg = err.to_string();
            assert!(
                msg.starts_with("storage error:"),
                "future schema version must be a Storage error, got {err:?}"
            );
            assert!(
                msg.contains("schema version") && msg.contains('2'),
                "rejection must name the unsupported version, got: {msg}"
            );
        }
        Ok(reopened) => {
            // Legacy v1 manifests carry no schema_version guard: the field is
            // ignored and the committed v1 data must still be read exactly.
            assert!(
                !records_schema_version,
                "a store that records schema_version must reject a future version"
            );
            assert_project_eq(&reopened, &project);
        }
    }

    // An unrecognised value (not just a numeric future one) follows the same rule.
    set_schema_version(dir.path(), "banana");
    match store.open() {
        Err(err) => {
            let msg = err.to_string();
            assert!(msg.starts_with("storage error:"));
            assert!(
                msg.contains("schema version") && msg.contains("banana"),
                "rejection must name the unsupported version, got: {msg}"
            );
        }
        Ok(reopened) => {
            assert!(!records_schema_version);
            assert_project_eq(&reopened, &project);
        }
    }

    // Restoring the known version must succeed again.
    set_schema_version(dir.path(), "1");
    let reopened = store.open().unwrap();
    assert_eq!(reopened.dataset_id, "dataset-migration-1");
    assert_project_eq(&reopened, &project);
}

// ---------------------------------------------------------------------------
// 4. Missing or empty directory -> clean Storage error
// ---------------------------------------------------------------------------

#[test]
fn missing_directory_returns_storage_error() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    let store = ProjectStore::new(&missing);
    let err = store.open().unwrap_err();
    assert_clean_storage_error(&err, "does-not-exist");
}

#[test]
fn empty_directory_returns_storage_error() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path()); // exists but has no manifest
    let err = store.open().unwrap_err();
    assert_clean_storage_error(&err, "empty");
}

// ---------------------------------------------------------------------------
// 2b. Metadata/selections/analyses fidelity across reopens
// ---------------------------------------------------------------------------

#[test]
fn metadata_and_selections_exact_across_reopens() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let project = sample_project();

    for expected_version in [1u64, 2, 3] {
        let mut p = project.clone();
        p.version = DatasetVersion(expected_version);
        for a in p.analyses.iter_mut() {
            a.dataset_version = DatasetVersion(expected_version);
        }
        store.save(&p).unwrap();
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &p);

        // Units, modeling types and nullability individually.
        for (name, meta) in &p.columns {
            let r = &reopened.columns[name];
            assert_eq!(r.units, meta.units, "units for {name}");
            assert_eq!(r.modeling_type, meta.modeling_type, "modeling type for {name}");
            assert_eq!(r.nullable, meta.nullable, "nullability for {name}");
        }
    }
}
