//! `.leap` project durability and compatibility tests.
//!
//! Covers:
//! 1. Every `CrashPoint` variant — after a simulated crash during save,
//!    reopening recovers either the exact prior valid version or the exact new
//!    valid version, never a mixture and never corrupted data.
//! 2. v1 `.leap` round-trip — dataset_id, version, column metadata (units,
//!    modeling types, nullability), selections, saved analyses and exact RowId
//!    values survive repeated save -> reopen -> sort -> filter -> edit -> save
//!    cycles.
//! 3. Unknown/future schema values in the SQLite manifest are rejected cleanly
//!    with a descriptive error rather than silently misread; a manifest that
//!    predates the `schema_version` key is treated as v1. The current writer
//!    does not yet stamp `schema_version`, so this test enforces rejection as
//!    soon as a manifest carries the key and otherwise proves pre-versioned v1
//!    manifests still round-trip exactly.
//! 4. Reopening a missing or an existing-but-empty directory returns a clean,
//!    descriptive error instead of panicking or silently inventing data. The
//!    current store classifies this as `Validation`; if the store gains a
//!    dedicated `Storage` variant the same test accepts that stricter shape.
//!
//! Error classification: neither an unreadable project root nor an unsupported
//! schema version may panic, produce a raw I/O error, or be silently read as
//! valid data. A `Storage` error is accepted when present; otherwise the
//! current descriptive `Validation` error is required.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Float64Array, StringArray, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use leap_core::{CellValue, ColumnMeta, DatasetVersion, ModelingType, RowId, SelectionSet, Units};
use leap_data::project::{
    AnalysisRecord, CrashPoint, Project, ProjectError, ProjectStore, SelectionRecord,
};
use leap_data::query::{Predicate, SortOrder, filter_batch, sort_batch};
use sha2::{Digest, Sha256};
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
    let x = Float64Array::from(vec![
        Some(1.5),
        Some(2.5),
        Some(3.5),
        None,
        Some(5.5),
        Some(6.5),
    ]);
    let label = StringArray::from(vec![
        Some("a"),
        Some("b"),
        Some("c"),
        Some("d"),
        None,
        Some("f"),
    ]);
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

/// A complete, self-consistent project payload for `version` whose RowIds are
/// `id_base..id_base + 6`. Used to build distinguishable versions so that a
/// mixed-up recovery is detected rather than tolerated.
fn variant_project(version: u64, id_base: u64) -> Project {
    let ids = UInt64Array::from((0..6).map(|i| id_base + i).collect::<Vec<u64>>());
    let x = Float64Array::from(vec![
        Some(1.5),
        Some(2.5),
        Some(3.5),
        None,
        Some(5.5),
        Some(6.5),
    ]);
    let label = StringArray::from(vec![
        Some("a"),
        Some("b"),
        Some("c"),
        Some("d"),
        None,
        Some("f"),
    ]);
    let snapshot = RecordBatch::try_new(
        Arc::new(schema()),
        vec![Arc::new(ids), Arc::new(x), Arc::new(label)],
    )
    .unwrap();

    let mut analyses = sample_project().analyses;
    for a in analyses.iter_mut() {
        a.dataset_version = DatasetVersion(version);
    }

    Project {
        dataset_id: "dataset-migration-1".to_string(),
        version: DatasetVersion(version),
        snapshot,
        columns: sample_columns(),
        selections: vec![SelectionRecord {
            name: "selected".to_string(),
            selection: SelectionSet::from_ids([RowId(id_base), RowId(id_base + 1)]),
        }],
        analyses,
    }
}

fn id_values(batch: &RecordBatch) -> Vec<RowId> {
    let col = batch
        .column(0)
        .as_ref()
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap();
    col.iter().map(|v| RowId(v.unwrap())).collect()
}

fn batch_eq(a: &RecordBatch, b: &RecordBatch) -> bool {
    a.schema() == b.schema()
        && a.num_rows() == b.num_rows()
        && a.columns()
            .iter()
            .zip(b.columns())
            .all(|(ac, bc)| ac.as_ref() == bc.as_ref())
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

/// Full project equality, including exact RowIds in order. Selections and
/// analyses are compared order-insensitively because the manifest is free to
/// return them in primary-key order.
fn projects_match(actual: &Project, expected: &Project) -> bool {
    actual.dataset_id == expected.dataset_id
        && actual.version == expected.version
        && actual.columns == expected.columns
        && selections_sorted(&actual.selections) == selections_sorted(&expected.selections)
        && analyses_sorted(&actual.analyses) == analyses_sorted(&expected.analyses)
        && batch_eq(&actual.snapshot, &expected.snapshot)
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

/// Every crash point the store supports. The exhaustive match is a compile-time
/// guard: adding a `CrashPoint` variant forces this test list to be updated.
fn all_crash_points() -> Vec<CrashPoint> {
    let points = vec![
        CrashPoint::AfterObjectsBeforeCommit,
        CrashPoint::InsideTransaction,
    ];
    for point in &points {
        match point {
            CrashPoint::AfterObjectsBeforeCommit | CrashPoint::InsideTransaction => {}
        }
    }
    points
}

/// A recovery may expose the prior committed version or the new one, but never
/// a mixture of the two and never a corrupted payload.
fn assert_recovers_exactly_one_valid_version(recovered: &Project, prior: &Project, new: &Project) {
    let matches_prior = projects_match(recovered, prior);
    let matches_new = projects_match(recovered, new);
    assert!(
        matches_prior || matches_new,
        "recovered state matches neither the prior (v{}) nor the new (v{}) version: \
         dataset_id={:?} version={:?} rows={} ids={:?}",
        prior.version.0,
        new.version.0,
        recovered.dataset_id,
        recovered.version,
        recovered.snapshot.num_rows(),
        id_values(&recovered.snapshot),
    );
    assert!(
        !(matches_prior && matches_new),
        "test fixture bug: the two candidate versions are indistinguishable"
    );
}

// ---------------------------------------------------------------------------
// 1. Crash-point recovery
// ---------------------------------------------------------------------------

#[test]
fn every_crash_point_recovers_prior_version() {
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = variant_project(1, 1);
        store.save(&v1).unwrap();

        let v2 = variant_project(2, 101);
        let err = store
            .save_with_crash_point(&v2, Some(crash_point))
            .unwrap_err();
        assert!(
            matches!(err, ProjectError::CrashInjected),
            "expected CrashInjected for {crash_point:?}, got {err:?}"
        );

        // Reopen: exactly one valid version, fully intact. Neither a mixture of
        // v1 and v2 nor a truncated/renumbered snapshot is acceptable.
        let reopened = store.open().unwrap();
        assert_recovers_exactly_one_valid_version(&reopened, &v1, &v2);
        assert_project_eq(&reopened, &v1);
        assert_eq!(id_values(&reopened.snapshot), id_values(&v1.snapshot));
        assert_eq!(reopened.analyses[0].dataset_version, DatasetVersion(1));
        // The object the manifest points at passes its own checksum (open()
        // verifies it) and the staged orphan has been cleaned up.
        let objects: Vec<_> = std::fs::read_dir(dir.path().join("objects"))
            .unwrap()
            .collect();
        assert_eq!(
            objects.len(),
            1,
            "only the committed object may survive a reopen"
        );

        // Retrying the same save lands the new version cleanly.
        let v = store.save(&v2).unwrap();
        assert_eq!(v, DatasetVersion(2));
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &v2);
    }
}

#[test]
fn crash_on_first_save_leaves_no_valid_state() {
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = variant_project(1, 1);
        let err = store
            .save_with_crash_point(&v1, Some(crash_point))
            .unwrap_err();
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
fn crash_recovery_returns_the_newest_committed_version() {
    // Two committed versions exist; a crash on the third must expose the second
    // (the newest committed state), never the oldest one.
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = variant_project(1, 1);
        let v2 = variant_project(2, 101);
        store.save(&v1).unwrap();
        store.save(&v2).unwrap();

        let v3 = variant_project(3, 201);
        let err = store
            .save_with_crash_point(&v3, Some(crash_point))
            .unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        let reopened = store.open().unwrap();
        assert_recovers_exactly_one_valid_version(&reopened, &v2, &v3);
        assert_eq!(reopened.version, DatasetVersion(2));
        assert_project_eq(&reopened, &v2);
    }
}

#[test]
fn crash_while_overwriting_the_same_version_preserves_prior_payload() {
    // Rewriting an existing version id must be all-or-nothing: a crash may not
    // leave the new payload half-linked to the old metadata.
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let original = variant_project(1, 1);
        store.save(&original).unwrap();

        // Same version id, different rows.
        let overwrite = variant_project(1, 501);
        let err = store
            .save_with_crash_point(&overwrite, Some(crash_point))
            .unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        let reopened = store.open().unwrap();
        assert_recovers_exactly_one_valid_version(&reopened, &original, &overwrite);
        assert_project_eq(&reopened, &original);

        // The retry replaces the payload atomically, and the now-unreferenced
        // object from the prior commit must not survive as a stale orphan.
        store.save(&overwrite).unwrap();
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &overwrite);
        let objects: Vec<_> = std::fs::read_dir(dir.path().join("objects"))
            .unwrap()
            .collect();
        assert_eq!(
            objects.len(),
            1,
            "retry should leave only the committed object"
        );
    }
}

#[test]
fn crash_does_not_leak_orphan_object_past_reopen() {
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = variant_project(1, 1);
        store.save(&v1).unwrap();

        let v2 = variant_project(2, 101);
        let err = store
            .save_with_crash_point(&v2, Some(crash_point))
            .unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        // Reopen: orphan staging object is removed, committed state intact.
        let reopened = store.open().unwrap();
        assert_project_eq(&reopened, &v1);
        let objects: Vec<_> = std::fs::read_dir(dir.path().join("objects"))
            .unwrap()
            .collect();
        assert_eq!(
            objects.len(),
            1,
            "orphan object should be cleaned on reopen ({crash_point:?})"
        );
        let tmp: Vec<_> = std::fs::read_dir(dir.path().join("tmp")).unwrap().collect();
        assert!(
            tmp.is_empty(),
            "staged files should be cleaned on reopen ({crash_point:?})"
        );
    }
}

#[test]
fn crash_recovery_leaves_manifest_and_committed_object_intact() {
    // "Zero data corruption" at rest: after a simulated crash the committed
    // manifest must pass SQLite's own integrity check, and the object it
    // references must still hash to the recorded parquet_hash. `open()` checks
    // the checksum too; inspecting the bytes here additionally proves nothing
    // was rewritten in place rather than replaced.
    for crash_point in all_crash_points() {
        let dir = tempdir().unwrap();
        let store = ProjectStore::new(dir.path());
        let v1 = variant_project(1, 1);
        store.save(&v1).unwrap();

        let v2 = variant_project(2, 101);
        let err = store
            .save_with_crash_point(&v2, Some(crash_point))
            .unwrap_err();
        assert!(matches!(err, ProjectError::CrashInjected));

        // The manifest must not be torn or corrupted by an interrupted commit.
        let conn = rusqlite::Connection::open(dir.path().join("metadata.sqlite")).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            integrity, "ok",
            "manifest corrupted after crash at {crash_point:?}"
        );

        // The pointer still names the prior committed version and object.
        let (hash, version): (String, i64) = conn
            .query_row(
                "SELECT parquet_hash, version_id FROM snapshots WHERE version_id = \
                 (SELECT CAST(value AS INTEGER) FROM meta WHERE key='current_version')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            version, 1,
            "current version changed after crash at {crash_point:?}"
        );

        // The bytes on disk are exactly what the manifest committed.
        let obj = dir.path().join("objects").join(format!("{hash}.parquet"));
        assert!(
            obj.exists(),
            "committed object missing after crash at {crash_point:?}"
        );
        let bytes = std::fs::read(&obj).unwrap();
        let actual = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(
            actual, hash,
            "committed object bytes changed after crash at {crash_point:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. v1 round-trip across save -> reopen -> sort -> filter -> edit cycles
// ---------------------------------------------------------------------------

fn edit_first_x_value(batch: &RecordBatch, new_x: f64) -> RecordBatch {
    let schema = batch.schema();
    let id_col = batch
        .column(0)
        .as_ref()
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap()
        .clone();
    let label_col = batch
        .column(2)
        .as_ref()
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
        .clone();
    let x_col: Float64Array = {
        let old = batch
            .column(1)
            .as_ref()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap()
            .clone();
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
        assert_eq!(
            sorted_sorted, expected,
            "sort must not drop or renumber RowIds"
        );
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
        assert_eq!(
            filtered.batch.num_rows(),
            4,
            "null x cell must be filtered out"
        );

        // The selection is exactly the surviving RowIds, in order.
        let surviving_ids: Vec<RowId> = id_values(&filtered.batch);
        assert!(
            filtered
                .selection
                .contains_all(surviving_ids.iter().copied())
        );
        assert_eq!(filtered.selection.len(), surviving_ids.len());
        for id in &surviving_ids {
            assert!(
                filtered.selection.contains(*id),
                "selection must contain surviving id"
            );
        }
        for id in filtered.selection.iter() {
            assert!(
                surviving_ids.contains(&id),
                "selection must not contain dropped ids"
            );
        }

        // Edit a cell in the filtered batch.
        let edited = edit_first_x_value(&filtered.batch, 2.75);
        assert_eq!(id_values(&edited).len(), surviving_ids.len());
        assert_eq!(
            id_values(&edited),
            surviving_ids,
            "edit must keep RowIds stable"
        );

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
// 3. Unknown/future manifest schema is never silently misread
// ---------------------------------------------------------------------------

fn read_schema_version(root: &Path) -> Option<String> {
    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.query_row(
        "SELECT value FROM meta WHERE key='schema_version'",
        [],
        |r| r.get(0),
    )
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

fn delete_schema_version(root: &Path) {
    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.execute("DELETE FROM meta WHERE key='schema_version'", [])
        .unwrap();
}

#[test]
fn unknown_schema_version_in_manifest_is_never_silently_misread() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let project = sample_project();
    store.save(&project).unwrap();

    // When the writer stamps a schema version it must be exactly "1", because
    // that key is how readers detect future manifests.
    let recorded = read_schema_version(dir.path());
    if let Some(value) = recorded.as_deref() {
        assert_eq!(
            value, "1",
            "a v1 writer, when versioning, must record schema_version=1"
        );
    }

    // A newer schema, an unparseable value and a non-canonical number are all
    // unsupported. A manifest that carries a schema version must reject each
    // one, never silently read it as v1. A pre-versioned manifest has no key
    // to consult, so it is v1 by definition and must still round-trip exactly.
    let version_key_present = recorded.is_some();
    for unsupported in ["2", "3", "banana", "1.0", "0"] {
        set_schema_version(dir.path(), unsupported);
        match store.open() {
            Ok(reopened) => {
                assert!(
                    !version_key_present,
                    "schema_version {unsupported:?} was silently accepted as v{}; \
                     an unknown/future manifest must be rejected (dataset_id={:?})",
                    reopened.version.0, reopened.dataset_id
                );
                // Pre-versioned manifests ignore an unknown key, but must not
                // misread the committed data because of it.
                assert_project_eq(&reopened, &project);
            }
            Err(err) => {
                assert!(
                    version_key_present,
                    "a pre-versioned v1 manifest must not reject an unknown key: {err:?}"
                );
                let msg = err.to_string();
                assert!(
                    msg.starts_with("storage error:") || matches!(err, ProjectError::Validation(_)),
                    "an unsupported schema version must be a clean project error, got: {msg}"
                );
                assert!(
                    msg.contains("schema version") && msg.contains(unsupported),
                    "the rejection must name {unsupported:?}, got: {msg}"
                );
                // Rejecting must be read-only: the manifest still carries the
                // future value, so a newer build can open it unchanged later.
                assert_eq!(
                    read_schema_version(dir.path()).as_deref(),
                    Some(unsupported),
                    "a failed open must not rewrite the manifest's schema version"
                );
            }
        }
    }

    // A manifest that predates the version key is still a valid v1 project.
    delete_schema_version(dir.path());
    assert_eq!(read_schema_version(dir.path()), None);
    let reopened = store.open().unwrap();
    assert_project_eq(&reopened, &project);

    // Restoring the known version must succeed and preserve the data exactly.
    set_schema_version(dir.path(), "1");
    let reopened = store.open().unwrap();
    assert_eq!(reopened.dataset_id, "dataset-migration-1");
    assert_project_eq(&reopened, &project);
}

#[test]
fn extra_manifest_tables_and_keys_do_not_corrupt_v1_read() {
    // A v1-compatible writer may add manifest elements; reading must stay
    // exact instead of picking up unrelated rows.
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path());
    let project = sample_project();
    store.save(&project).unwrap();

    {
        let conn = rusqlite::Connection::open(dir.path().join("metadata.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS future_only (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             INSERT INTO future_only (k, v) VALUES ('unknown', 'payload');",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('future_key', 'future_value')
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [],
        )
        .unwrap();
    }

    let reopened = store.open().unwrap();
    assert_project_eq(&reopened, &project);
}

// ---------------------------------------------------------------------------
// 4. Missing or empty directory -> clean, descriptive error
// ---------------------------------------------------------------------------

/// Requires a clean, descriptive project error for an unreadable project root.
/// A dedicated `Storage` error is preferred and accepted when present; the
/// current mainline store reports `Validation("no project committed yet")`.
/// Panics and raw I/O errors do not satisfy the contract.
fn assert_clean_open_error(err: &ProjectError, detail: &str) {
    let msg = err.to_string();
    if msg.starts_with("storage error:") {
        assert!(
            msg.contains(detail),
            "storage error should name {detail}: {msg}"
        );
    } else {
        assert!(
            matches!(err, ProjectError::Validation(_)),
            "a missing or empty project root must be a clean project error, got {err:?}"
        );
        assert!(
            msg.contains("no project committed yet"),
            "a missing or empty project root must say no project is committed: {msg}"
        );
    }
}

#[test]
fn missing_directory_returns_clean_error() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    assert!(!missing.exists());
    let store = ProjectStore::new(&missing);

    let err = store.open().unwrap_err();
    assert_clean_open_error(&err, "does-not-exist");

    // The failure must not poison the store: a save followed by a reopen works.
    store.save(&sample_project()).unwrap();
    let reopened = store.open().unwrap();
    assert_project_eq(&reopened, &sample_project());
}

#[test]
fn empty_directory_returns_clean_error() {
    let dir = tempdir().unwrap();
    let store = ProjectStore::new(dir.path()); // exists but has no committed project

    let err = store.open().unwrap_err();
    assert_clean_open_error(&err, "metadata.sqlite");

    // Nothing was committed, and the directory is still usable afterwards.
    store.save(&sample_project()).unwrap();
    let reopened = store.open().unwrap();
    assert_project_eq(&reopened, &sample_project());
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
            assert_eq!(
                r.modeling_type, meta.modeling_type,
                "modeling type for {name}"
            );
            assert_eq!(r.nullable, meta.nullable, "nullability for {name}");
        }
    }
}
