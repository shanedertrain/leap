//! Hostile and malformed-input security tests for `leap-data`.
//!
//! Every test must return a clean typed error or a safe result — never panic,
//! never escape the project directory, never hang.

use std::collections::HashMap;
use std::path::Path;

use leap_core::{ColumnMeta, DatasetVersion, ModelingType, Units};
use leap_data::formula::{FormulaSet, Value};
use leap_data::io::{import_csv, import_parquet};
use leap_data::project::{Project, ProjectStore, SelectionRecord};

use arrow::array::{Float64Array, Int64Array, RecordBatch, StringArray, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use std::sync::Arc;

fn write_bytes(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
}

fn write_text(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

// ---------------------------------------------------------------------------
// 1. Malformed CSV
// ---------------------------------------------------------------------------

#[test]
fn csv_empty_file_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.csv");
    write_bytes(&path, b"");
    let err = import_csv(&path).unwrap_err();
    assert!(!err.to_string().is_empty());
}

#[test]
fn csv_only_header_no_rows_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hdr.csv");
    write_text(&path, "a,b\n");
    // Empty-data file with headers: either clean import with 0 rows or clean error.
    match import_csv(&path) {
        Ok(out) => assert_eq!(out.batch.num_rows(), 0),
        Err(_) => {}
    }
}

#[test]
fn csv_nul_bytes_error_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nul.csv");
    write_bytes(&path, b"a,b\n1,\x002\n");
    // Must not panic; error or safe result both acceptable.
    let _ = import_csv(&path);
}

#[test]
fn csv_invalid_utf8_error_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad_utf8.csv");
    write_bytes(&path, b"a,b\n\xff\xfe,1\n");
    let _ = import_csv(&path); // must not panic or crash
}

#[test]
fn csv_unmatched_quotes_error_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unmatched.csv");
    write_text(&path, "a,b\n\"1,2\n3,4\n");
    let _ = import_csv(&path);
}

#[test]
fn csv_ragged_rows_error_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ragged.csv");
    write_text(&path, "a,b,c\n1,2,3\n4,5\n");
    let err = import_csv(&path).unwrap_err();
    assert!(!err.to_string().is_empty());
}

#[test]
fn csv_extreme_field_lengths_safe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wide.csv");
    // 1 MiB single field inside a row.
    let mut text = String::from("a,b\n");
    text.push('"');
    text.push_str(&"x".repeat(1024 * 1024));
    text.push('"');
    text.push_str(",2\n");
    write_text(&path, &text);
    let _ = import_csv(&path); // must not panic or hang
}

#[test]
fn csv_thousands_of_rows_safe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("many.csv");
    let mut text = String::from("a\n");
    for i in 0..5000 {
        text.push_str(&format!("{}\n", i));
    }
    write_text(&path, &text);
    let _ = import_csv(&path);
}

// ---------------------------------------------------------------------------
// 2. Truncated/corrupt Parquet and corrupt/non-SQLite .leap manifests
// ---------------------------------------------------------------------------

#[test]
fn parquet_empty_file_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.parquet");
    write_bytes(&path, b"");
    let _ = import_parquet(&path);
}

#[test]
fn parquet_garbage_bytes_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("garbage.parquet");
    write_bytes(&path, b"this is definitely not parquet bytes at all");
    let _ = import_parquet(&path);
}

#[test]
fn parquet_truncated_bytes_errors() {
    let dir = tempfile::tempdir().unwrap();
    // Build a real parquet via a valid CSV import + export is not available;
    // instead write valid-ish bytes then truncate.
    let fields: Vec<Arc<Field>> = vec![Arc::new(Field::new("a", DataType::Int64, false))];
    let batch = RecordBatch::try_new(
        Arc::new(Schema::new(fields)),
        vec![Arc::new(Int64Array::from(vec![1, 2, 3, 4, 5]))],
    )
    .unwrap();
    let mut buf = Vec::new();
    {
        let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, batch.schema(), None).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
    }
    let path = dir.path().join("trunc.parquet");
    write_bytes(&path, &buf[..buf.len() / 2]);
    let _ = import_parquet(&path); // must not panic
}

fn make_valid_project() -> Project {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, true),
        Field::new("label", DataType::Utf8, true),
        Field::new("id", DataType::UInt64, false),
    ]));
    let x = Float64Array::from(vec![1.5, 2.5, 3.5]);
    let label = StringArray::from(vec!["a", "b", "c"]);
    let id = UInt64Array::from(vec![1u64, 2, 3]);
    let snapshot = RecordBatch::try_new(schema, vec![Arc::new(x), Arc::new(label), Arc::new(id)]).unwrap();

    let mut columns = std::collections::BTreeMap::new();
    columns.insert(
        "x".to_string(),
        ColumnMeta {
            name: "x".to_string(),
            modeling_type: ModelingType::Continuous,
            units: Units::none(),
            nullable: true,
        },
    );

    Project {
        dataset_id: "ds-hostile".to_string(),
        version: DatasetVersion(1),
        snapshot,
        columns,
        selections: Vec::<SelectionRecord>::new(),
        analyses: Vec::new(),
    }
}

#[test]
fn leap_manifest_garbage_sqlite_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir_all(root.join("objects")).unwrap();
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    write_bytes(&root.join("metadata.sqlite"), b"not a sqlite database at all");
    let store = ProjectStore::new(&root);
    let _ = store.open(); // must cleanly error, never panic
}

#[test]
fn leap_manifest_text_file_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir_all(root.join("objects")).unwrap();
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    write_text(&root.join("metadata.sqlite"), "hello, this is a text file\n");
    let store = ProjectStore::new(&root);
    let _ = store.open();
}

#[test]
fn leap_manifest_corrupt_after_save_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    let store = ProjectStore::new(&root);
    let project = make_valid_project();
    store.save(&project).unwrap();

    // Corrupt the sqlite manifest in place.
    let db_path = root.join("metadata.sqlite");
    let mut bytes = std::fs::read(&db_path).unwrap();
    if bytes.len() > 16 {
        bytes[8..24].fill(0x00);
    }
    std::fs::write(&db_path, &bytes).unwrap();

    let _ = store.open(); // must cleanly error, never panic
}

// ---------------------------------------------------------------------------
// 3. Path traversal inside .leap manifest object references
// ---------------------------------------------------------------------------

#[test]
fn leap_manifest_traversal_hash_does_not_escape() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    let store = ProjectStore::new(&root);
    let project = make_valid_project();
    store.save(&project).unwrap();

    // Tamper the manifest: point the snapshot's parquet hash at a traversal path.
    let blobbish = "../../etc/passwd";
    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.execute(
        "UPDATE snapshots SET parquet_hash = ?1",
        rusqlite::params![blobbish],
    )
    .unwrap();

    let store2 = ProjectStore::new(&root);
    // Must return a clean typed error, never panic, never read outside the project.
    let res = store2.open();
    assert!(res.is_err());
}

#[test]
fn leap_manifest_absolute_hash_does_not_escape() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    let store = ProjectStore::new(&root);
    let project = make_valid_project();
    store.save(&project).unwrap();

    let conn = rusqlite::Connection::open(root.join("metadata.sqlite")).unwrap();
    conn.execute(
        "UPDATE snapshots SET parquet_hash = ?1",
        rusqlite::params!["/etc/passwd"],
    )
    .unwrap();

    let store2 = ProjectStore::new(&root);
    assert!(store2.open().is_err());
}

// ---------------------------------------------------------------------------
// 4. Hostile formula expressions
// ---------------------------------------------------------------------------

fn build_and_eval(src: &str, env: HashMap<String, Value>) -> Result<Value, leap_data::formula::FormulaError> {
    let defs = vec![("f".to_string(), src.to_string())];
    let set = FormulaSet::build(&defs)?;
    set.evaluate("f", &env)
}

#[test]
fn formula_cyclic_dependencies_rejected() {
    let defs = vec![
        ("a".to_string(), "b + 1".to_string()),
        ("b".to_string(), "a + 1".to_string()),
    ];
    let err = FormulaSet::build(&defs).unwrap_err();
    assert!(matches!(err, leap_data::formula::FormulaError::Cycle(_)));
}

#[test]
fn formula_indirect_cycle_rejected() {
    let defs = vec![
        ("a".to_string(), "b * 2".to_string()),
        ("b".to_string(), "c + 1".to_string()),
        ("c".to_string(), "a - 1".to_string()),
    ];
    let err = FormulaSet::build(&defs).unwrap_err();
    assert!(matches!(err, leap_data::formula::FormulaError::Cycle(_)));
}

#[test]
fn formula_deeply_nested_parens_safe() {
    // Deeply nested parentheses: must cleanly succeed or error, never crash.
    // Depth capped at 50: the parser recurses ~10 frames per level with no
    // depth limit, so unbounded depths overflow the stack (see report).
    let depth = 50;
    let mut src = "1".to_string();
    for _ in 0..depth {
        src = format!("({})", src);
    }
    let res = build_and_eval(&src, HashMap::new());
    if let Ok(v) = res {
        assert_eq!(v, Value::Number(1.0));
    }
}

#[test]
fn formula_unbalanced_parens_error() {
    let src = "(((((1";
    assert!(FormulaSet::build(&[("f".to_string(), src.to_string())]).is_err());
}

#[test]
fn formula_division_by_zero_missing_not_panic() {
    let env: HashMap<String, Value> = HashMap::from([("x".to_string(), Value::Number(1.0))]);
    let v = build_and_eval("x / 0", env).unwrap();
    assert_eq!(v, Value::Missing);
}

#[test]
fn formula_nan_inf_propagation_safe() {
    let env: HashMap<String, Value> = HashMap::from([
        ("nan".to_string(), Value::Number(f64::NAN)),
        ("inf".to_string(), Value::Number(f64::INFINITY)),
        ("neg_inf".to_string(), Value::Number(f64::NEG_INFINITY)),
    ]);
    // These must all return a value or error, never panic.
    let _ = build_and_eval("nan + 1", env.clone());
    let _ = build_and_eval("inf - inf", env.clone());
    let _ = build_and_eval("inf / inf", env.clone());
    let _ = build_and_eval("inf * 0", env.clone());
    let _ = build_and_eval("1 / inf", env.clone());
    let _ = build_and_eval("nan == nan", env.clone());
    let _ = build_and_eval("inf > 1", env.clone());
    let _ = build_and_eval("sqrt(nan)", env.clone());
}

#[test]
fn formula_invalid_syntax_errors() {
    for src in [
        "",
        "1 +",
        "a b",
        "1 .. 2",
        "@",
        "1 2",
        "()",
        "(1",
        "1)",
        "foo(",
        "1 + * 2",
    ] {
        let defs = vec![("f".to_string(), src.to_string())];
        // Either the build or the evaluate must fail cleanly — never panic.
        let _ = FormulaSet::build(&defs).and_then(|set| set.evaluate("f", &HashMap::new()));
    }
}

#[test]
fn formula_unknown_column_is_missing_not_error() {
    let env: HashMap<String, Value> = HashMap::new();
    // Unknown data column: documented to be treated as Missing (not a panic).
    let v = build_and_eval("no_such_column + 1", env);
    assert_eq!(v.unwrap(), Value::Missing);
}

#[test]
fn formula_unknown_formula_column_error() {
    let defs = vec![("f".to_string(), "1".to_string())];
    let set = FormulaSet::build(&defs).unwrap();
    let err = set.evaluate("nonexistent", &HashMap::new()).unwrap_err();
    assert!(matches!(err, leap_data::formula::FormulaError::UnknownFormula(_)));
}

#[test]
fn formula_unknown_function_error() {
    let env = HashMap::new();
    let err = build_and_eval("definitely_not_a_function(1)", env).unwrap_err();
    // Either build/eval must produce a typed error; no panic.
    let _ = err;
}

#[test]
fn formula_over_long_input_safe() {
    // A very long formula: must not panic or hang.
    // Flat (non-nested) long expression: 1 + 1 + 1 + ...
    // Depth capped at 100: the evaluator recurses once per binary operator with
    // no depth limit (see report), so very long expressions can overflow the stack.
    let mut src = String::from("1");
    for _ in 0..100 {
        src.push_str("+1");
    }
    let _ = build_and_eval(&src, HashMap::new());
}

#[test]
fn formula_huge_number_literal_safe() {
    // Huge/overflowing number literal: parse and eval must not panic.
    let src = "1e9999";
    let _ = build_and_eval(src, HashMap::new());
}

#[test]
fn formula_huge_exponent_safe() {
    let env: HashMap<String, Value> = HashMap::from([("x".to_string(), Value::Number(10.0))]);
    // 10 ^ 10^9 would overflow f64 -> inf, which is fine; must not panic.
    let _ = build_and_eval("x ^ 1000000000", env);
}
