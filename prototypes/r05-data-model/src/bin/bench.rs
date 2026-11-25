//! Benchmark harness for r05-data-model.
//!
//! Usage: cargo run -p r05-data-model --offline --locked --bin bench -- <output.json>
//!
//! Records real measured timings (median of 5 runs) for 10k-row snapshot,
//! overlay edit, undo/redo, sort, compaction, parquet write+read and
//! save/reopen, into a JSON file.

use std::collections::BTreeMap;
use std::time::Instant;

use r05_data_model::*;

const ROWS: usize = 10_000;
const RUNS: usize = 5;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn meta() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("created_by".to_string(), "r05-prototype".to_string());
    m.insert("dataset_schema".to_string(), SCHEMA_NAME.to_string());
    m
}

fn main() {
    let out_path = std::env::args().nth(1).unwrap_or_else(|| "research/results/R05/rust_benchmarks.json".to_string());

    // snapshot build (median of 5, each run builds a fresh batch)
    let mut snapshot_build_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let batch = generate_synthetic_batch(ROWS).unwrap();
        let _snap = Snapshot::new("bench-r05", 1, vec![], meta(), batch).unwrap();
        snapshot_build_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // edit + apply (overlay with 100 cell edits + 100 row exclusions)
    let snap = Snapshot::new("bench-r05", 1, vec![], meta(), generate_synthetic_batch(ROWS).unwrap()).unwrap();
    let mut edit_ms = Vec::new();
    let ops: Vec<EditOp> = (1..=100)
        .map(|i| EditOp::CellSet { row_id: i, column: COL_X.to_string(), value: CellValue::Float64(i as f64 * 0.5) })
        .chain((1..=100).map(|i| EditOp::RowExclude { row_id: i * 100 }))
        .collect();
    for _ in 0..RUNS {
        let t = Instant::now();
        let overlay = Overlay::new(1, ops.clone());
        let _eff = overlay.apply(&snap).unwrap();
        edit_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // undo/redo (commit + undo + redo)
    let mut undo_redo_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let mut session = EditSession::new(snap.clone());
        session.commit_edit(ops.clone()).unwrap();
        session.undo();
        session.redo();
        undo_redo_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // compaction
    let mut compaction_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let mut session = EditSession::new(snap.clone());
        session.commit_edit(ops.clone()).unwrap();
        let _compacted = session.compact().unwrap();
        compaction_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // sort view (stable, by y_f64)
    let mut sort_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let _view = sorted_view(&snap.batch, COL_Y).unwrap();
        sort_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // parquet write+read bytes (content-addressed object payload)
    let mut parquet_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bench.parquet");
        {
            let mut writer = parquet::arrow::ArrowWriter::try_new(std::fs::File::create(&path).unwrap(), snap.batch.schema(), None).unwrap();
            writer.write(&snap.batch).unwrap();
            writer.close().unwrap();
        }
        let builder = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut reader = builder.build().unwrap();
        let mut rows = 0usize;
        for b in reader.by_ref() {
            let b = b.unwrap();
            rows += b.num_rows();
        }
        assert_eq!(rows, ROWS);
        parquet_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // full save + reopen (tempdir, manifest commit, orphan cleanup, load)
    let mut save_reopen_ms = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectDir::new(dir.path());
        project.save(&snap, None).unwrap();
        let (v, batch) = project.open().unwrap();
        assert_eq!(v, 1);
        assert_eq!(batch.num_rows(), ROWS);
        save_reopen_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    let result = serde_json::json!({
        "tool": "r05-data-model prototype",
        "generated_by": "src/bin/bench.rs",
        "row_count": ROWS,
        "runs": RUNS,
        "median_of": RUNS,
        "timings_ms_median": {
            "snapshot_build": median(snapshot_build_ms.clone()),
            "edit_apply_overlay": median(edit_ms.clone()),
            "undo_redo": median(undo_redo_ms.clone()),
            "compaction": median(compaction_ms.clone()),
            "sort_stable_y_f64": median(sort_ms.clone()),
            "parquet_write_read": median(parquet_ms.clone()),
            "save_reopen": median(save_reopen_ms.clone()),
        },
        "raw_runs_ms": {
            "snapshot_build": snapshot_build_ms,
            "edit_apply_overlay": edit_ms,
            "undo_redo": undo_redo_ms,
            "compaction": compaction_ms,
            "sort_stable_y_f64": sort_ms,
            "parquet_write_read": parquet_ms,
            "save_reopen": save_reopen_ms,
        },
        "environment": {
            "rustc": std::process::Command::new("rustc").arg("--version").output().ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|| "unavailable".to_string()),
            "profile": "debug (cargo run default profile)",
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "notes": "Median of 5 runs on this machine/sandbox; not a production perf claim. 10k rows synthetic r05-synthetic-v1 (seed 20261123).",
    });

    std::fs::write(&out_path, serde_json::to_string_pretty(&result).unwrap()).unwrap();
    println!("wrote {}", out_path);
    println!("{}", serde_json::to_string_pretty(&result["timings_ms_median"]).unwrap());
}
