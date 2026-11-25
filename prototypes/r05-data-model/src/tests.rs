//! Unit/integration tests for the r05-data-model prototype.

use super::*;
use std::collections::BTreeMap;

fn meta() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("created_by".to_string(), "r05-prototype".to_string());
    m.insert("dataset_schema".to_string(), SCHEMA_NAME.to_string());
    m
}

fn base_snapshot(rows: usize) -> Snapshot {
    let batch = generate_synthetic_batch(rows).unwrap();
    Snapshot::new("dataset-r05-test", 1, vec![], meta(), batch).unwrap()
}

#[test]
fn snapshot_immutable_after_overlay() {
    let snap = base_snapshot(1_000);
    let before_id: Vec<u64> = snap.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    let before_checksum = snap.checksum.clone();
    let overlay = Overlay::new(1, vec![
        EditOp::CellSet { row_id: 5, column: COL_X.to_string(), value: CellValue::Float64(42.0) },
        EditOp::RowExclude { row_id: 2 },
    ]);
    let eff = overlay.apply(&snap).unwrap();
    assert_eq!(eff.num_rows(), 999);
    // base snapshot untouched
    let after_id: Vec<u64> = snap.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    assert_eq!(before_id, after_id);
    assert_eq!(before_checksum, snap.checksum);
    assert_eq!(snap.batch.num_rows(), 1_000);
}

#[test]
fn sort_stable_row_ids() {
    let snap = base_snapshot(2_000);
    // introduce many ties in y_f64 so stability is meaningfully tested
    let mut vals: Vec<f64> = snap.batch.column(2).as_any().downcast_ref::<Float64Array>().unwrap().values().to_vec();
    for (i, v) in vals.iter_mut().enumerate() {
        if i % 10 == 0 {
            *v = 0.5; // ties
        }
    }
    let new_col = Arc::new(Float64Array::from(vals.clone()));
    let mut cols: Vec<ArrayRef> = snap.batch.columns().to_vec();
    cols[2] = new_col;
    let tied = RecordBatch::try_new(snap.batch.schema(), cols).unwrap();

    let idx = stable_sort_indices(&tied, COL_Y).unwrap();
    let sorted = sorted_view(&tied, COL_Y).unwrap();
    assert_eq!(sorted.num_rows(), tied.num_rows());
    // row ids are unique and preserved
    let mut ids: Vec<u64> = sorted.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 2_000);
    // sorted by y: non-increasing check across the full range is not expected; check ties keep original order
    let sorted_ids = sorted.column(0).as_any().downcast_ref::<UInt64Array>().unwrap();
    let sorted_y = sorted.column(2).as_any().downcast_ref::<Float64Array>().unwrap();
    let orig_order: HashMap<u64, usize> = tied.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().iter().enumerate()
        .map(|(i, v)| (*v, i)).collect();
    for i in 1..sorted.num_rows() {
        if sorted_y.value(i - 1) == sorted_y.value(i) {
            let a = sorted_ids.value(i - 1);
            let b = sorted_ids.value(i);
            assert!(orig_order[&a] < orig_order[&b], "tie {a} vs {b} must retain original order");
        }
    }
    // ascending order check
    for i in 1..sorted.num_rows() {
        assert!(sorted_y.value(i - 1) <= sorted_y.value(i), "sorted by y ascending");
    }
    let _ = idx;
}

#[test]
fn undo_redo_and_redo_invalidation() {
    let snap = base_snapshot(100);
    let mut session = EditSession::new(snap);
    session.commit_edit(vec![EditOp::CellSet { row_id: 1, column: COL_X.to_string(), value: CellValue::Float64(111.0) }]).unwrap();
    session.commit_edit(vec![EditOp::CellSet { row_id: 2, column: COL_X.to_string(), value: CellValue::Float64(222.0) }]).unwrap();
    session.commit_edit(vec![EditOp::RowExclude { row_id: 9 }]).unwrap();
    assert_eq!(session.undo_depth(), 3);

    // undo removes the last edit only
    assert!(session.undo());
    assert_eq!(session.undo_depth(), 2);
    assert_eq!(session.redo_depth(), 1);
    let eff = session.effective_batch().unwrap();
    assert!(eff.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().contains(&9));

    // redo restores it
    assert!(session.redo());
    assert_eq!(session.undo_depth(), 3);
    assert_eq!(session.redo_depth(), 0);
    let eff = session.effective_batch().unwrap();
    assert!(!eff.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().contains(&9));

    // a new edit after undo invalidates the redo branch
    assert!(session.undo());
    assert_eq!(session.redo_depth(), 1);
    session.commit_edit(vec![EditOp::CellSet { row_id: 3, column: COL_Y.to_string(), value: CellValue::Float64(0.0) }]).unwrap();
    assert_eq!(session.redo_depth(), 0);
    assert!(!session.redo());
}


#[test]
fn stale_base_rejection() {
    let snap_v1 = base_snapshot(10);
    let overlay = Overlay::new(1, vec![EditOp::CellSet { row_id: 1, column: COL_X.to_string(), value: CellValue::Float64(1.0) }]);
    // overlay built against v1; current snapshot is v2 -> reject
    let snap_v2 = Snapshot::new("dataset-r05-test", 2, vec![1], meta(), snap_v1.batch.clone()).unwrap();
    assert!(overlay.apply(&snap_v2).is_err());
}

#[test]
fn cell_delete_and_undo_restore() {
    let snap = base_snapshot(50);
    let col_group_orig: Vec<String> = snap.batch.column(3).as_any().downcast_ref::<StringArray>().unwrap().iter().map(|o| o.unwrap().to_string()).collect();
    let mut session = EditSession::new(snap);
    session.commit_edit(vec![EditOp::CellDelete { row_id: 3, column: COL_GROUP.to_string() }]).unwrap();
    let eff = session.effective_batch().unwrap();
    let col_group = eff.column(3).as_any().downcast_ref::<StringArray>().unwrap();
    let idx3 = eff.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().iter().position(|&v| v == 3).unwrap();
    assert!(col_group.is_null(idx3));
    assert_eq!(col_group.value(0), col_group_orig[0]);

    session.undo();
    let eff = session.effective_batch().unwrap();
    let col_group = eff.column(3).as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(col_group.value(idx3), col_group_orig[idx3]);
}

#[test]
fn row_ids_unique_monotonic_after_exclusion_and_compaction() {
    let snap = base_snapshot(1_000);
    let mut session = EditSession::new(snap);
    session.commit_edit(vec![
        EditOp::RowExclude { row_id: 4 },
        EditOp::RowExclude { row_id: 9 },
        EditOp::CellSet { row_id: 3, column: COL_TS.to_string(), value: CellValue::Int64(123) },
    ]).unwrap();
    let compacted = session.compact().unwrap();
    assert_eq!(compacted.version_id, 2);
    assert_eq!(compacted.row_count(), 998);
    let ids: Vec<u64> = compacted.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    let mut ids_sorted = ids.clone();
    ids_sorted.sort_unstable();
    ids_sorted.dedup();
    assert_eq!(ids_sorted.len(), ids.len(), "row ids must remain unique after compaction");
    assert!(!ids.contains(&4) && !ids.contains(&9));
    // monotonic (ascending) order is retained
    for i in 1..ids.len() {
        assert!(ids[i] > ids[i - 1]);
    }
}

#[test]
fn ten_thousand_row_flow() {
    let rows = 10_000;
    let snap = base_snapshot(rows);
    let mut session = EditSession::new(snap);
    let ops: Vec<EditOp> = (1..=50)
        .map(|i| EditOp::CellSet { row_id: i, column: COL_X.to_string(), value: CellValue::Float64(999.0 + i as f64) })
        .chain((1..=20).map(|i| EditOp::RowExclude { row_id: i * 500 }))
        .collect();
    session.commit_edit(ops).unwrap();
    // edit applied
    let eff = session.effective_batch().unwrap();
    assert_eq!(eff.num_rows(), rows - 20);
    // undo/redo
    assert!(session.undo());
    assert_eq!(session.effective_batch().unwrap().num_rows(), rows);
    assert!(session.redo());
    assert_eq!(session.effective_batch().unwrap().num_rows(), rows - 20);
    // compaction
    let compacted = session.compact().unwrap();
    assert_eq!(compacted.row_count(), rows - 20);
    assert_eq!(compacted.version_id, 2);
}

#[test]
fn parquet_round_trip_and_save_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let snap = base_snapshot(5_000);
    let project = ProjectDir::new(dir.path());
    let v = project.save(&snap, None).unwrap();
    assert_eq!(v, 1);
    let (reopened_version, reopened) = project.open().unwrap();
    assert_eq!(reopened_version, 1);
    assert_eq!(reopened.num_rows(), snap.row_count());
    let orig_id: Vec<u64> = snap.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    let new_id: Vec<u64> = reopened.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
    assert_eq!(orig_id, new_id);
    let orig_x: Vec<f64> = snap.batch.column(1).as_any().downcast_ref::<Float64Array>().unwrap().values().to_vec();
    let new_x: Vec<f64> = reopened.column(1).as_any().downcast_ref::<Float64Array>().unwrap().values().to_vec();
    assert_eq!(orig_x, new_x);
}

#[test]
fn crash_recovery_old_snapshot_intact() {
    let dir = tempfile::tempdir().unwrap();
    let project = ProjectDir::new(dir.path());

    // v1 committed fine
    let v1 = base_snapshot(1_000);
    project.save(&v1, None).unwrap();

    // v2 commit crashes after objects durable, before the manifest transaction
    let v2 = Snapshot::new("dataset-r05-test", 2, vec![1], meta(), generate_synthetic_batch(1_000).unwrap()).unwrap();
    let err = project.save(&v2, Some(CrashPoint::AfterObjectsBeforeCommit)).unwrap_err();
    assert!(matches!(err, Error::CrashInjected));

    // old snapshot intact on reopen
    let (version, batch) = project.open().unwrap();
    assert_eq!(version, 1);
    assert_eq!(batch.num_rows(), 1_000);

    // objects orphaned by the crash are cleaned by open; tmp is empty
    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("objects")).unwrap().collect();
    assert_eq!(leftovers.len(), 1, "only the v1 object should remain after orphan cleanup");
    let tmp_leftovers: Vec<_> = std::fs::read_dir(dir.path().join("tmp")).unwrap().collect();
    assert!(tmp_leftovers.is_empty());
}

#[test]
fn crash_inside_transaction_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let project = ProjectDir::new(dir.path());
    let v1 = base_snapshot(1_000);
    project.save(&v1, None).unwrap();

    let v2 = Snapshot::new("dataset-r05-test", 2, vec![1], meta(), generate_synthetic_batch(1_000).unwrap()).unwrap();
    let err = project.save(&v2, Some(CrashPoint::InsideTransaction)).unwrap_err();
    assert!(matches!(err, Error::CrashInjected));

    let (version, batch) = project.open().unwrap();
    assert_eq!(version, 1, "mid-transaction crash must not commit v2");
    assert_eq!(batch.num_rows(), 1_000);
}

#[test]
fn double_save_same_version_overwrites_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let project = ProjectDir::new(dir.path());
    let v1 = base_snapshot(100);
    project.save(&v1, None).unwrap();
    let mut meta2 = meta();
    meta2.insert("note".to_string(), "rewrite".to_string());
    let v1_rewritten = Snapshot::new("dataset-r05-test", 1, vec![], meta2, v1.batch.clone()).unwrap();
    project.save(&v1_rewritten, None).unwrap();
    let (version, batch) = project.open().unwrap();
    assert_eq!(version, 1);
    assert_eq!(batch.num_rows(), 100);
}


