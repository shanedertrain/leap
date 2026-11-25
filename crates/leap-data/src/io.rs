//! CSV and Parquet import/export for the Leap data engine.
//!
//! Imports:
//! - CSV (via the `csv` crate): infers one of Int64/Float64/Boolean/Utf8 per
//!   column, treating empty cells as nulls, and appends a monotonic `row_id`
//!   (UInt64) column if absent.
//! - Parquet (via `parquet`): reads the file as-is, then appends/validates the
//!   `row_id` column.
//! - Both return a [`ImportOutcome`] carrying the batch and one
//!   [`ColumnMeta`] per column (name, inferred [`ModelingType`], optional
//!   [`Units`]). Units are not inferable from data, so they are always `None`
//!   here; units are attached by the caller.
//!
//! Exports:
//! - [`export_csv`] writes a batch back to CSV (empty cells for nulls).
//! - [`export_parquet`] writes a batch back to Parquet.
//!
//! Invariants:
//! - `row_id` is a `UInt64` column appended at the end of the schema when it
//!   is absent, with values `0..N`. If a `row_id` column is already present it
//!   is kept as-is and must be `UInt64`, otherwise the import fails.
//! - Modeling types are inferred from the Arrow data type: any numeric type
//!   maps to [`ModelingType::Continuous`], everything else to
//!   [`ModelingType::Nominal`]. (`row_id` itself is always `Nominal` because it
//!   is an identifier, not a measurement.)

use std::path::Path;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, BooleanArray, Float64Array, Int64Array, LargeStringArray, StringArray,
    UInt64Array,
};
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use arrow::record_batch::RecordBatch;

use leap_core::{ColumnMeta, LeapError, ModelingType, Units};

/// Name of the monotonic row-identity column.
pub const ROW_ID_COLUMN: &str = "row_id";

/// Outcome of an import: the (possibly row_id-augmented) batch plus one
/// [`ColumnMeta`] per column in batch order.
#[derive(Debug, Clone)]
pub struct ImportOutcome {
    pub batch: RecordBatch,
    pub columns: Vec<ColumnMeta>,
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// Import a CSV file into a [`ImportOutcome`].
pub fn import_csv<P: AsRef<Path>>(path: P) -> Result<ImportOutcome, LeapError> {
    let path = path.as_ref();
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(path)
        .map_err(|e| LeapError::Parse(format!("cannot open CSV {:?}: {e}", path)))?;

    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| LeapError::Parse(format!("cannot read CSV header: {e}")))?
        .iter()
        .map(str::to_string)
        .collect();
    if headers.is_empty() {
        return Err(LeapError::InvalidInput(format!(
            "CSV {:?} has no columns",
            path
        )));
    }
    let mut seen = std::collections::HashSet::new();
    for h in &headers {
        if h.is_empty() {
            return Err(LeapError::Parse("CSV has an empty column name".to_string()));
        }
        if !seen.insert(h) {
            return Err(LeapError::Schema(format!("duplicate CSV column name {h:?}")));
        }
    }

    let n_cols = headers.len();
    // Raw string cells: null iff empty/whitespace-only.
    let mut cells: Vec<Vec<Option<String>>> = vec![Vec::new(); n_cols];
    for (row_idx, record) in reader.records().enumerate() {
        let record = record
            .map_err(|e| LeapError::Parse(format!("CSV row {}: {e}", row_idx + 2)))?;
        if record.len() != n_cols {
            return Err(LeapError::Parse(format!(
                "CSV row {} has {} cells, expected {}",
                row_idx + 2,
                record.len(),
                n_cols
            )));
        }
        for (j, cell) in cells.iter_mut().zip(record.iter()) {
            let trimmed = cell.trim();
            j.push(if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            });
        }
    }

    let mut fields: Vec<Arc<Field>> = Vec::with_capacity(n_cols);
    let mut columns: Vec<ArrayRef> = Vec::with_capacity(n_cols);
    for (name, col) in headers.iter().zip(cells.iter()) {
        let (array, data_type) = if name == ROW_ID_COLUMN {
            // row_id is always UInt64; treat it as the identifier it is.
            let mut values: Vec<Option<u64>> = Vec::with_capacity(col.len());
            for (i, c) in col.iter().enumerate() {
                match c {
                    None => {
                        return Err(LeapError::Schema(format!(
                            "'{ROW_ID_COLUMN}' column has a null cell at row {}",
                            i + 2
                        )));
                    }
                    Some(s) => match s.parse::<u64>() {
                        Ok(v) => values.push(Some(v)),
                        Err(_) => {
                            return Err(LeapError::Schema(format!(
                                "'{ROW_ID_COLUMN}' column value {s:?} is not a u64"
                            )));
                        }
                    },
                }
            }
            (Arc::new(UInt64Array::from(values)) as ArrayRef, DataType::UInt64)
        } else {
            build_column(col)
        };
        // row_id is never nullable; other columns are.
        let nullable = name != ROW_ID_COLUMN;
        fields.push(Arc::new(Field::new(name, data_type, nullable)));
        columns.push(array);
    }

    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema, columns)
        .map_err(|e| LeapError::Schema(format!("failed to build batch: {e}")))?;

    finalize(batch)
}

/// Import a Parquet file into a [`ImportOutcome`].
pub fn import_parquet<P: AsRef<Path>>(path: P) -> Result<ImportOutcome, LeapError> {
    let path = path.as_ref();
    let file = std::fs::File::open(path)
        .map_err(|e| LeapError::Storage(format!("cannot open Parquet {:?}: {e}", path)))?;
    let builder = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| LeapError::Storage(format!("cannot read Parquet {:?}: {e}", path)))?;
    let schema = builder.schema().clone();

    let mut batches = Vec::new();
    for result in builder
        .build()
        .map_err(|e| LeapError::Storage(format!("cannot read Parquet {:?}: {e}", path)))?
    {
        batches.push(
            result.map_err(|e| LeapError::Storage(format!("cannot read Parquet {:?}: {e}", path)))?,
        );
    }

    let batch = if batches.is_empty() {
        RecordBatch::new_empty(schema)
    } else if batches.len() == 1 {
        batches.pop().expect("one batch")
    } else {
        arrow::compute::concat_batches(&schema, &batches)
            .map_err(|e| LeapError::Schema(format!("failed to concatenate batches: {e}")))?
    };

    finalize(batch)
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// Export a batch to CSV. Null cells are written as empty strings.
pub fn export_csv<P: AsRef<Path>>(batch: &RecordBatch, path: P) -> Result<(), LeapError> {
    let mut writer = csv::Writer::from_path(path.as_ref())
        .map_err(|e| LeapError::Storage(format!("cannot open CSV {:?}: {e}", path.as_ref())))?;
    let header: Vec<String> = batch
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();
    writer
        .write_record(header)
        .map_err(|e| LeapError::Storage(format!("CSV write failed: {e}")))?;
    for row in 0..batch.num_rows() {
        let mut record = Vec::with_capacity(batch.num_columns());
        for col in 0..batch.num_columns() {
            record.push(cell_string(batch.column(col), row)?);
        }
        writer
            .write_record(record)
            .map_err(|e| LeapError::Storage(format!("CSV write failed: {e}")))?;
    }
    writer
        .flush()
        .map_err(|e| LeapError::Storage(format!("CSV write failed: {e}")))?;
    Ok(())
}

/// Export a batch to Parquet.
pub fn export_parquet<P: AsRef<Path>>(
    batch: &RecordBatch,
    path: P,
) -> Result<(), LeapError> {
    let file = std::fs::File::create(path.as_ref())
        .map_err(|e| LeapError::Storage(format!("cannot open Parquet {:?}: {e}", path.as_ref())))?;
    let mut writer = parquet::arrow::ArrowWriter::try_new(file, batch.schema(), None)
        .map_err(|e| LeapError::Storage(format!("Parquet write failed: {e}")))?;
    writer
        .write(batch)
        .map_err(|e| LeapError::Storage(format!("Parquet write failed: {e}")))?;
    writer
        .close()
        .map_err(|e| LeapError::Storage(format!("Parquet write failed: {e}")))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Internals
// ---------------------------------------------------------------------------

/// Ensure the batch has a monotonic `row_id` column, then attach metadata.
fn finalize(batch: RecordBatch) -> Result<ImportOutcome, LeapError> {
    let schema = batch.schema();
    let row_id_idx = schema
        .fields()
        .iter()
        .position(|f| f.name() == ROW_ID_COLUMN);

    let (batch, schema): (RecordBatch, SchemaRef) = match row_id_idx {
        Some(idx) => {
            if schema.field(idx).data_type() != &DataType::UInt64 {
                return Err(LeapError::Schema(format!(
                    "'{ROW_ID_COLUMN}' column must be UInt64, found {:?}",
                    schema.field(idx).data_type()
                )));
            }
            (batch, schema)
        }
        None => {
            let n = batch.num_rows();
            let ids: UInt64Array = (0..n as u64).collect();
            let mut fields: Vec<Arc<Field>> = schema.fields().to_vec();
            fields.push(Arc::new(Field::new(ROW_ID_COLUMN, DataType::UInt64, false)));
            let new_schema = Arc::new(Schema::new(fields));
            let mut columns: Vec<ArrayRef> = (0..batch.num_columns())
                .map(|i| batch.column(i).clone())
                .collect();
            columns.push(Arc::new(ids) as ArrayRef);
            let new_batch = RecordBatch::try_new(new_schema.clone(), columns)
                .map_err(|e| LeapError::Schema(format!("failed to add row_id: {e}")))?;
            (new_batch, new_schema)
        }
    };

    let columns = schema
        .fields()
        .iter()
        .map(|f| ColumnMeta {
            name: f.name().clone(),
            modeling_type: modeling_type_for(f.name(), f.data_type()),
            units: Units::none(),
            nullable: f.is_nullable(),
        })
        .collect();

    Ok(ImportOutcome { batch, columns })
}

/// Infer a column's Arrow type from its raw string cells.
///
/// Rules, in order: every non-null cell parses as `i64` (Int64); else every
/// non-null cell parses as `f64` (Float64); else every non-null cell is
/// `true`/`false` (Boolean); else Utf8.
///
/// A column whose cells are all empty/null is therefore Int64 (documented,
/// stable default: empty columns carry no type signal of their own).
fn build_column(cells: &[Option<String>]) -> (ArrayRef, DataType) {
    let all_int = cells.iter().all(|c| match c {
        None => true,
        Some(s) => s.parse::<i64>().is_ok(),
    });
    if all_int {
        let values: Vec<Option<i64>> = cells
            .iter()
            .map(|c| c.as_ref().map(|s| s.parse::<i64>().expect("i64 parse")))
            .collect();
        return (Arc::new(Int64Array::from(values)) as ArrayRef, DataType::Int64);
    }

    let all_float = cells.iter().all(|c| match c {
        None => true,
        Some(s) => s.parse::<f64>().is_ok(),
    });
    if all_float {
        let values: Vec<Option<f64>> = cells
            .iter()
            .map(|c| c.as_ref().map(|s| s.parse::<f64>().expect("f64 parse")))
            .collect();
        return (Arc::new(Float64Array::from(values)) as ArrayRef, DataType::Float64);
    }

    let all_bool = cells.iter().all(|c| match c {
        None => true,
        Some(s) => {
            let l = s.to_ascii_lowercase();
            l == "true" || l == "false"
        }
    });
    if all_bool {
        let values: Vec<Option<bool>> = cells
            .iter()
            .map(|c| c.as_ref().map(|s| s.eq_ignore_ascii_case("true")))
            .collect();
        return (Arc::new(BooleanArray::from(values)) as ArrayRef, DataType::Boolean);
    }

    let values: Vec<Option<String>> = cells.to_vec();
    (Arc::new(StringArray::from(values)) as ArrayRef, DataType::Utf8)
}

/// Map a column name + Arrow type to the modeling type used in metadata.
fn modeling_type_for(name: &str, dt: &DataType) -> ModelingType {
    if name == ROW_ID_COLUMN {
        return ModelingType::Nominal;
    }
    match dt {
        DataType::Float16
        | DataType::Float32
        | DataType::Float64
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Decimal128(_, _)
        | DataType::Decimal256(_, _)
        | DataType::Duration(_) => ModelingType::Continuous,
        _ => ModelingType::Nominal,
    }
}

/// Render one cell as its CSV string form (empty for null).
fn cell_string(array: &ArrayRef, row: usize) -> Result<String, LeapError> {
    if array.is_null(row) {
        return Ok(String::new());
    }
    let s = match array.data_type() {
        DataType::Boolean => {
            let a = array.as_any().downcast_ref::<BooleanArray>().expect("boolean");
            a.value(row).to_string()
        }
        DataType::Int8 => format!("{}", array.as_any().downcast_ref::<arrow::array::Int8Array>().expect("int8").value(row)),
        DataType::Int16 => format!("{}", array.as_any().downcast_ref::<arrow::array::Int16Array>().expect("int16").value(row)),
        DataType::Int32 => format!("{}", array.as_any().downcast_ref::<arrow::array::Int32Array>().expect("int32").value(row)),
        DataType::Int64 => format!("{}", array.as_any().downcast_ref::<Int64Array>().expect("int64").value(row)),
        DataType::UInt8 => format!("{}", array.as_any().downcast_ref::<arrow::array::UInt8Array>().expect("uint8").value(row)),
        DataType::UInt16 => format!("{}", array.as_any().downcast_ref::<arrow::array::UInt16Array>().expect("uint16").value(row)),
        DataType::UInt32 => format!("{}", array.as_any().downcast_ref::<arrow::array::UInt32Array>().expect("uint32").value(row)),
        DataType::UInt64 => format!("{}", array.as_any().downcast_ref::<UInt64Array>().expect("uint64").value(row)),
        DataType::Float16 => format!("{}", array.as_any().downcast_ref::<arrow::array::Float16Array>().expect("float16").value(row)),
        DataType::Float32 => format!("{}", array.as_any().downcast_ref::<arrow::array::Float32Array>().expect("float32").value(row)),
        DataType::Float64 => format!("{}", array.as_any().downcast_ref::<Float64Array>().expect("float64").value(row)),
        DataType::Utf8 => {
            array.as_any().downcast_ref::<StringArray>().expect("utf8").value(row).to_string()
        }
        DataType::LargeUtf8 => {
            array.as_any().downcast_ref::<LargeStringArray>().expect("largeutf8").value(row).to_string()
        }
        other => {
            return Err(LeapError::Schema(format!(
                "unsupported column type {other:?} for CSV export"
            )));
        }
    };
    Ok(s)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_csv(path: &std::path::Path, contents: &str) {
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn csv_import_assigns_monotonic_row_id() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data.csv");
        write_csv(&path, "a,b\n1,x\n2,y\n3,z\n");

        let out = import_csv(&path).unwrap();
        assert_eq!(out.batch.num_rows(), 3);
        // row_id appended last, 0..N.
        let schema = out.batch.schema();
        assert_eq!(schema.field(schema.fields().len() - 1).name(), ROW_ID_COLUMN);
        let row_id_idx = schema.fields().len() - 1;
        let row_id = out
            .batch
            .column(row_id_idx)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        let ids: Vec<u64> = row_id.iter().map(|v| v.unwrap()).collect();
        assert_eq!(ids, vec![0, 1, 2]);
    }

    #[test]
    fn csv_import_keeps_existing_row_id() {
        let dir = tempdir().unwrap();

        // Construct a UInt64 row_id batch directly (CSV cannot infer u64).
        let fields: Vec<Arc<Field>> = vec![
            Arc::new(Field::new("a", DataType::Int64, true)),
            Arc::new(Field::new(ROW_ID_COLUMN, DataType::UInt64, false)),
        ];
        let a: Int64Array = vec![1, 2, 3].into_iter().collect();
        let ids: UInt64Array = vec![10u64, 20, 30].into_iter().collect();
        let schema = Arc::new(Schema::new(fields));
        let batch = RecordBatch::try_new(schema, vec![
            Arc::new(a) as ArrayRef,
            Arc::new(ids) as ArrayRef,
        ])
        .unwrap();

        let pq = dir.path().join("keep.parquet");
        export_parquet(&batch, &pq).unwrap();

        let reimported = import_parquet(&pq).unwrap();
        assert_eq!(
            reimported.batch.schema().fields().len(),
            2,
            "row_id must not be appended twice"
        );
        let rid = reimported
            .batch
            .schema()
            .fields()
            .iter()
            .position(|f| f.name() == ROW_ID_COLUMN)
            .expect("row_id present");
        let ids: Vec<u64> = reimported
            .batch
            .column(rid)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .iter()
            .map(|v| v.unwrap())
            .collect();
        assert_eq!(ids, vec![10, 20, 30]);
    }

    #[test]
    fn parquet_import_rejects_non_uint64_row_id() {
        let dir = tempdir().unwrap();
        let fields: Vec<Arc<Field>> = vec![
            Arc::new(Field::new("a", DataType::Int64, true)),
            Arc::new(Field::new(ROW_ID_COLUMN, DataType::Int64, false)),
        ];
        let a: Int64Array = vec![1, 2].into_iter().collect();
        let bad: Int64Array = vec![10, 20].into_iter().collect();
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            vec![Arc::new(a) as ArrayRef, Arc::new(bad) as ArrayRef],
        )
        .unwrap();
        let pq = dir.path().join("bad_id.parquet");
        export_parquet(&batch, &pq).unwrap();
        let err = import_parquet(&pq).unwrap_err();
        assert!(
            err.to_string().contains("UInt64"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn csv_import_infers_types_and_nulls() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("typed.csv");
        write_csv(
            &path,
            "i,f,s,b\n1,1.5,hello,true\n2,,world,false\n3,3.25,,\n",
        );

        let out = import_csv(&path).unwrap();
        let schema = out.batch.schema();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert_eq!(names, vec!["i", "f", "s", "b", ROW_ID_COLUMN]);
        assert_eq!(schema.field(0).data_type(), &DataType::Int64);
        assert_eq!(schema.field(1).data_type(), &DataType::Float64);
        assert_eq!(schema.field(2).data_type(), &DataType::Utf8);
        assert_eq!(schema.field(3).data_type(), &DataType::Boolean);

        let i = out.batch.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(i.null_count(), 0);
        let f = out.batch.column(1).as_any().downcast_ref::<Float64Array>().unwrap();
        assert_eq!(f.null_count(), 1);
        assert!(f.is_null(1));
        let s = out.batch.column(2).as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(s.null_count(), 1);
        assert!(s.is_null(2));
        let b = out.batch.column(3).as_any().downcast_ref::<BooleanArray>().unwrap();
        assert_eq!(b.null_count(), 1);
        assert!(b.is_null(2));
        assert!(!b.is_null(1));
        assert!(b.value(1) == false);
    }

    #[test]
    fn csv_import_mixed_ints_and_strings_becomes_utf8() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("mixed.csv");
        write_csv(&path, "v\n1\ntwo\n3\n");

        let out = import_csv(&path).unwrap();
        let schema = out.batch.schema();
        assert_eq!(schema.field(0).data_type(), &DataType::Utf8);
        let v = out.batch.column(0).as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(v.value(0), "1");
        assert_eq!(v.value(1), "two");
    }

    #[test]
    fn csv_import_rejects_duplicate_headers() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("dup.csv");
        write_csv(&path, "a,a\n1,2\n");
        let err = import_csv(&path).unwrap_err();
        assert!(err.to_string().contains("duplicate"), "unexpected error: {err}");
    }

    #[test]
    fn csv_import_rejects_ragged_rows() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("ragged.csv");
        write_csv(&path, "a,b\n1,2\n3\n");
        let err = import_csv(&path).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("cells") || msg.contains("fields"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn csv_roundtrip_preserves_values() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("src.csv");
        write_csv(
            &path,
            "name,temp,ok\nalpha,1.5,yes\nbeta,,no\ngamma,3.25,yes\n",
        );

        // mixed column + null + strings: name is Utf8, temp Float64, ok Utf8
        // ("yes"/"no" cannot parse as bool)
        let imported = import_csv(&path).unwrap();
        let out_path = dir.path().join("out.csv");
        export_csv(&imported.batch, &out_path).unwrap();
        let reimported = import_csv(&out_path).unwrap();

        assert_eq!(imported.batch, reimported.batch);
    }

    #[test]
    fn csv_roundtrip_preserves_nulls() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("src.csv");
        write_csv(&path, "x,y\n1,a\n2,\n3,c\n");
        let imported = import_csv(&path).unwrap();
        let out_path = dir.path().join("out.csv");
        export_csv(&imported.batch, &out_path).unwrap();
        let reimported = import_csv(&out_path).unwrap();
        assert_eq!(imported.batch, reimported.batch);
        let y = reimported.batch.column(1).as_any().downcast_ref::<StringArray>().unwrap();
        assert!(y.is_null(1));
    }

    #[test]
    fn parquet_roundtrip_preserves_batch() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("src.csv");
        write_csv(&path, "a,b,s\n1,1.5,alpha\n2,2.5,\n3,3.5,gamma\n");

        let imported = import_csv(&path).unwrap();
        let pq = dir.path().join("data.parquet");
        export_parquet(&imported.batch, &pq).unwrap();
        let reimported = import_parquet(&pq).unwrap();

        assert_eq!(imported.batch, reimported.batch);
    }

    #[test]
    fn parquet_import_assigns_row_id_when_absent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("src.csv");
        write_csv(&path, "a\n1\n2\n3\n4\n");

        let imported = import_csv(&path).unwrap();
        // Re-export without row_id to simulate a foreign parquet.
        let schema = imported.batch.schema();
        let fields: Vec<Arc<Field>> = schema
            .fields()
            .iter()
            .filter(|f| f.name() != ROW_ID_COLUMN)
            .cloned()
            .collect();
        let columns: Vec<ArrayRef> = (0..schema.fields().len() - 1)
            .map(|i| imported.batch.column(i).clone())
            .collect();
        let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap();

        let pq = dir.path().join("no_id.parquet");
        export_parquet(&batch, &pq).unwrap();
        let out = import_parquet(&pq).unwrap();
        assert_eq!(out.batch.num_rows(), 4);
        let schema = out.batch.schema();
        let rid = schema.fields().len() - 1;
        let ids = out.batch.column(rid).as_any().downcast_ref::<UInt64Array>().unwrap();
        assert_eq!(ids.value(0), 0);
        assert_eq!(ids.value(3), 3);
    }

    #[test]
    fn column_meta_modeling_types_and_units() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("meta.csv");
        write_csv(&path, "i,f,s,b\n1,1.5,hello,true\n");

        let out = import_csv(&path).unwrap();
        assert_eq!(out.columns.len(), 5);

        let by_name: std::collections::HashMap<&str, &ColumnMeta> = out
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();
        assert_eq!(by_name["i"].modeling_type, ModelingType::Continuous);
        assert_eq!(by_name["f"].modeling_type, ModelingType::Continuous);
        assert_eq!(by_name["s"].modeling_type, ModelingType::Nominal);
        assert_eq!(by_name["b"].modeling_type, ModelingType::Nominal);
        assert_eq!(by_name[ROW_ID_COLUMN].modeling_type, ModelingType::Nominal);
        for c in &out.columns {
            assert_eq!(c.units.as_deref(), None);
        }
        // nullable flag reflects the imported (nullable) CSV columns
        assert!(by_name["i"].nullable);
        // row_id is not nullable
        assert!(!by_name[ROW_ID_COLUMN].nullable);
    }

    #[test]
    fn export_csv_supports_large_utf8() {
        let dir = tempdir().unwrap();
        let fields: Vec<Arc<Field>> = vec![Arc::new(Field::new("s", DataType::LargeUtf8, true))];
        let values = vec![Some("alpha".to_string()), None, Some("gamma".to_string())];
        let array = LargeStringArray::from(values.clone());
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            vec![Arc::new(array) as ArrayRef],
        )
        .unwrap();

        let pq = dir.path().join("large.parquet");
        export_parquet(&batch, &pq).unwrap();
        let imported = import_parquet(&pq).unwrap();
        assert_eq!(imported.batch.schema().field(0).data_type(), &DataType::LargeUtf8);

        let csv_path = dir.path().join("large.csv");
        export_csv(&imported.batch, &csv_path).unwrap();
        let csv_text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.contains("alpha"), "csv={csv_text}");
        assert!(csv_text.contains("gamma"), "csv={csv_text}");
    }

    #[test]
    fn fully_null_column_infers_int64_documented() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nulls.csv");
        write_csv(&path, "a,b\n,x\n,y\n");
        let out = import_csv(&path).unwrap();
        // All-null column "a" infers Int64 (stable, documented default).
        assert_eq!(out.batch.schema().field(0).data_type(), &DataType::Int64);
        let a = out.batch.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(a.null_count(), 2);
    }

    #[test]
    fn export_csv_rejects_unsupported_type_cleanly() {
        let dir = tempdir().unwrap();
        let fields: Vec<Arc<Field>> = vec![Arc::new(Field::new("d", DataType::Date32, true))];
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            vec![Arc::new(arrow::array::Date32Array::from(vec![Some(1), None, Some(3)])) as ArrayRef],
        )
        .unwrap();
        let err = export_csv(&batch, dir.path().join("x.csv")).unwrap_err();
        assert!(err.to_string().contains("unsupported column type"), "unexpected: {err}");
    }

    #[test]
    fn import_csv_empty_file_errors() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("empty.csv");
        write_csv(&path, "");
        let err = import_csv(&path).unwrap_err();
        assert!(err.to_string().contains("no columns"), "unexpected: {err}");
    }

    #[test]
    fn import_parquet_empty_file_yields_empty_batch() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("src.csv");
        write_csv(&path, "a,b\n1,2\n");
        let imported = import_csv(&path).unwrap();
        let schema = imported.batch.schema();
        let empty = RecordBatch::new_empty(schema);
        let pq = dir.path().join("empty.parquet");
        export_parquet(&empty, &pq).unwrap();
        let out = import_parquet(&pq).unwrap();
        assert_eq!(out.batch.num_rows(), 0);
        assert_eq!(out.columns.len(), 3); // a, b, row_id
    }
}
