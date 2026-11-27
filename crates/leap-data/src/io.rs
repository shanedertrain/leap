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
    Array, ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, Int64Array,
    Int64Builder, LargeStringArray, StringArray, StringBuilder, UInt64Array, UInt64Builder,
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

/// Read buffer capacity (64 KiB) used for streaming CSV passes.
const CSV_BUF_CAPACITY: usize = 64 * 1024;

/// Parquet reader batch size (65,536 rows) to avoid excessive tiny batches on
/// multi-million-row files.
const PARQUET_BATCH_SIZE: usize = 65_536;

/// Streaming column-type inference state machine for CSV Pass 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColInfer {
    AllNull,
    Int64,
    Float64,
    Boolean,
    Utf8,
}

#[inline]
fn is_bool_str(s: &str) -> bool {
    s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false")
}

impl ColInfer {
    #[inline]
    fn observe(&mut self, s: &str) {
        *self = match *self {
            Self::AllNull => {
                if s.parse::<i64>().is_ok() {
                    Self::Int64
                } else if s.parse::<f64>().is_ok() {
                    Self::Float64
                } else if is_bool_str(s) {
                    Self::Boolean
                } else {
                    Self::Utf8
                }
            }
            Self::Int64 => {
                if s.parse::<i64>().is_ok() {
                    Self::Int64
                } else if s.parse::<f64>().is_ok() {
                    Self::Float64
                } else {
                    Self::Utf8
                }
            }
            Self::Float64 => {
                if s.parse::<f64>().is_ok() {
                    Self::Float64
                } else {
                    Self::Utf8
                }
            }
            Self::Boolean => {
                if is_bool_str(s) {
                    Self::Boolean
                } else {
                    Self::Utf8
                }
            }
            Self::Utf8 => Self::Utf8,
        };
    }
}

enum ColBuilder {
    RowId(UInt64Builder),
    Int64(Int64Builder),
    Float64(Float64Builder),
    Boolean(BooleanBuilder),
    Utf8(StringBuilder),
}

impl ColBuilder {
    fn from_inferred(is_row_id: bool, infer: ColInfer, n_rows: usize, utf8_bytes: usize) -> Self {
        if is_row_id {
            return Self::RowId(UInt64Builder::with_capacity(n_rows));
        }
        match infer {
            ColInfer::AllNull | ColInfer::Int64 => Self::Int64(Int64Builder::with_capacity(n_rows)),
            ColInfer::Float64 => Self::Float64(Float64Builder::with_capacity(n_rows)),
            ColInfer::Boolean => Self::Boolean(BooleanBuilder::with_capacity(n_rows)),
            ColInfer::Utf8 => Self::Utf8(StringBuilder::with_capacity(n_rows, utf8_bytes)),
        }
    }

    #[inline]
    fn push_trimmed(&mut self, s: &str, row_num: usize) -> Result<(), LeapError> {
        match self {
            Self::RowId(b) => {
                if s.is_empty() {
                    return Err(LeapError::Schema(format!(
                        "'{ROW_ID_COLUMN}' column has a null cell at row {row_num}"
                    )));
                }
                let v = s.parse::<u64>().map_err(|_| {
                    LeapError::Schema(format!(
                        "'{ROW_ID_COLUMN}' column value {s:?} is not a u64"
                    ))
                })?;
                b.append_value(v);
            }
            Self::Int64(b) => {
                if s.is_empty() {
                    b.append_null();
                } else {
                    let v = s.parse::<i64>().map_err(|e| {
                        LeapError::Parse(format!("CSV row {row_num}: invalid i64 {s:?}: {e}"))
                    })?;
                    b.append_value(v);
                }
            }
            Self::Float64(b) => {
                if s.is_empty() {
                    b.append_null();
                } else {
                    let v = s.parse::<f64>().map_err(|e| {
                        LeapError::Parse(format!("CSV row {row_num}: invalid f64 {s:?}: {e}"))
                    })?;
                    b.append_value(v);
                }
            }
            Self::Boolean(b) => {
                if s.is_empty() {
                    b.append_null();
                } else {
                    b.append_value(s.eq_ignore_ascii_case("true"));
                }
            }
            Self::Utf8(b) => {
                if s.is_empty() {
                    b.append_null();
                } else {
                    b.append_value(s);
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> (ArrayRef, DataType) {
        match self {
            Self::RowId(mut b) => (Arc::new(b.finish()) as ArrayRef, DataType::UInt64),
            Self::Int64(mut b) => (Arc::new(b.finish()) as ArrayRef, DataType::Int64),
            Self::Float64(mut b) => (Arc::new(b.finish()) as ArrayRef, DataType::Float64),
            Self::Boolean(mut b) => (Arc::new(b.finish()) as ArrayRef, DataType::Boolean),
            Self::Utf8(mut b) => (Arc::new(b.finish()) as ArrayRef, DataType::Utf8),
        }
    }
}

/// Import a CSV file into a [`ImportOutcome`] using a 2-pass streaming parser
/// with zero per-cell heap allocations.
pub fn import_csv<P: AsRef<Path>>(path: P) -> Result<ImportOutcome, LeapError> {
    let path = path.as_ref();

    // Pass 1: validate headers, rectangularity, UTF-8, and row_id, while
    // inferring per-column Arrow types and exact Utf8 byte budgets.
    let mut reader = csv::ReaderBuilder::new()
        .buffer_capacity(CSV_BUF_CAPACITY)
        .has_headers(true)
        .flexible(true)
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
    let mut seen = std::collections::HashSet::with_capacity(headers.len());
    let mut row_id_col: Option<usize> = None;
    for (idx, h) in headers.iter().enumerate() {
        if h.is_empty() {
            return Err(LeapError::Parse("CSV has an empty column name".to_string()));
        }
        if !seen.insert(h.as_str()) {
            return Err(LeapError::Schema(format!("duplicate CSV column name {h:?}")));
        }
        if h == ROW_ID_COLUMN {
            row_id_col = Some(idx);
        }
    }

    let n_cols = headers.len();
    let mut infer = vec![ColInfer::AllNull; n_cols];
    let mut utf8_bytes = vec![0usize; n_cols];
    let mut n_rows: usize = 0;
    let mut record = csv::ByteRecord::new();

    while reader
        .read_byte_record(&mut record)
        .map_err(|e| LeapError::Parse(format!("CSV row {}: {e}", n_rows + 2)))?
    {
        let row_num = n_rows + 2;
        if record.len() != n_cols {
            return Err(LeapError::Parse(format!(
                "CSV row {row_num} has {} cells, expected {n_cols}",
                record.len()
            )));
        }
        for c in 0..n_cols {
            let raw = &record[c];
            let text = std::str::from_utf8(raw).map_err(|e| {
                LeapError::Parse(format!("CSV row {row_num} col {}: invalid UTF-8: {e}", c + 1))
            })?;
            let trimmed = text.trim();
            if Some(c) == row_id_col {
                if trimmed.is_empty() {
                    return Err(LeapError::Schema(format!(
                        "'{ROW_ID_COLUMN}' column has a null cell at row {row_num}"
                    )));
                }
                if trimmed.parse::<u64>().is_err() {
                    return Err(LeapError::Schema(format!(
                        "'{ROW_ID_COLUMN}' column value {trimmed:?} is not a u64"
                    )));
                }
            } else if !trimmed.is_empty() {
                infer[c].observe(trimmed);
                utf8_bytes[c] += trimmed.len();
            }
        }
        n_rows += 1;
    }
    drop(reader);

    // Pass 2: pre-allocate exact-capacity Arrow builders and stream directly
    // from disk into typed columnar buffers.
    let mut builders: Vec<ColBuilder> = (0..n_cols)
        .map(|c| ColBuilder::from_inferred(Some(c) == row_id_col, infer[c], n_rows, utf8_bytes[c]))
        .collect();

    if n_rows > 0 {
        let mut reader2 = csv::ReaderBuilder::new()
            .buffer_capacity(CSV_BUF_CAPACITY)
            .has_headers(true)
            .flexible(true)
            .from_path(path)
            .map_err(|e| LeapError::Parse(format!("cannot reopen CSV {:?}: {e}", path)))?;
        let _ = reader2
            .byte_headers()
            .map_err(|e| LeapError::Parse(format!("cannot read CSV header: {e}")))?;

        let mut pass2_rows: usize = 0;
        while reader2
            .read_byte_record(&mut record)
            .map_err(|e| LeapError::Parse(format!("CSV row {}: {e}", pass2_rows + 2)))?
        {
            let row_num = pass2_rows + 2;
            if record.len() != n_cols {
                return Err(LeapError::Parse(format!(
                    "CSV row {row_num} has {} cells, expected {n_cols}",
                    record.len()
                )));
            }
            for (c, builder) in builders.iter_mut().enumerate() {
                let text = std::str::from_utf8(&record[c]).map_err(|e| {
                    LeapError::Parse(format!(
                        "CSV row {row_num} col {}: invalid UTF-8: {e}",
                        c + 1
                    ))
                })?;
                builder.push_trimmed(text.trim(), row_num)?;
            }
            pass2_rows += 1;
        }
    }

    let mut fields: Vec<Arc<Field>> = Vec::with_capacity(n_cols);
    let mut columns: Vec<ArrayRef> = Vec::with_capacity(n_cols);
    for (name, builder) in headers.into_iter().zip(builders) {
        let nullable = name != ROW_ID_COLUMN;
        let (array, data_type) = builder.finish();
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
        .map_err(|e| LeapError::Storage(format!("cannot read Parquet {:?}: {e}", path)))?
        .with_batch_size(PARQUET_BATCH_SIZE);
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
    let schema = batch.schema();
    let header: Vec<&str> = schema
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    writer
        .write_record(header)
        .map_err(|e| LeapError::Storage(format!("CSV write failed: {e}")))?;
    let mut record = Vec::with_capacity(batch.num_columns());
    for row in 0..batch.num_rows() {
        record.clear();
        for col in 0..batch.num_columns() {
            record.push(cell_string(batch.column(col), row)?);
        }
        writer
            .write_record(&record)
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
            let ids = UInt64Array::from_iter_values(0..n as u64);
            let mut fields: Vec<Arc<Field>> = schema.fields().to_vec();
            fields.push(Arc::new(Field::new(ROW_ID_COLUMN, DataType::UInt64, false)));
            let new_schema = Arc::new(Schema::new(fields));
            let mut columns: Vec<ArrayRef> = Vec::with_capacity(batch.num_columns() + 1);
            columns.extend(batch.columns().iter().cloned());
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
        assert!(!b.value(1));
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

    #[test]
    fn csv_streaming_inference_transitions_and_ragged_message() {
        let dir = tempdir().unwrap();

        // Transition coverage:
        // c1: AllNull -> Int64 -> Float64
        // c2: AllNull -> Boolean -> Utf8 (boolean then int)
        // c3: AllNull -> Int64 -> Utf8 (int then boolean)
        // c4: AllNull -> Boolean (mixed case + whitespace)
        // c5: whitespace-only -> AllNull -> Int64
        let path = dir.path().join("transitions.csv");
        write_csv(
            &path,
            "c1,c2,c3,c4,c5\n,true,1,  TRUE ,   \n2,1,false,False,\n3.5,false,2,, \n",
        );
        let out = import_csv(&path).unwrap();
        let schema = out.batch.schema();
        assert_eq!(schema.field(0).data_type(), &DataType::Float64);
        assert_eq!(schema.field(1).data_type(), &DataType::Utf8);
        assert_eq!(schema.field(2).data_type(), &DataType::Utf8);
        assert_eq!(schema.field(3).data_type(), &DataType::Boolean);
        assert_eq!(schema.field(4).data_type(), &DataType::Int64);

        let c4 = out
            .batch
            .column(3)
            .as_any()
            .downcast_ref::<BooleanArray>()
            .unwrap();
        assert!(c4.value(0));
        assert!(!c4.value(1));
        assert!(c4.is_null(2));

        // Exact rectangularity error message format.
        let ragged = dir.path().join("ragged_exact.csv");
        write_csv(&ragged, "a,b,c\n1,2,3\n4,5\n");
        let err = import_csv(&ragged).unwrap_err().to_string();
        assert!(
            err.contains("CSV row 3 has 2 cells, expected 3"),
            "unexpected error: {err}"
        );

        // row_id validation in CSV: valid u64, null rejected, non-u64 rejected.
        let good_id = dir.path().join("good_id.csv");
        write_csv(&good_id, "row_id,x\n10,1.5\n20,2.5\n");
        let out = import_csv(&good_id).unwrap();
        let ids = out
            .batch
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        assert_eq!(ids.values().as_ref(), &[10, 20]);

        let null_id = dir.path().join("null_id.csv");
        write_csv(&null_id, "row_id,x\n10,1.5\n,2.5\n");
        assert!(import_csv(&null_id).unwrap_err().to_string().contains("null cell at row 3"));

        let bad_id = dir.path().join("bad_id.csv");
        write_csv(&bad_id, "row_id,x\n-1,1.5\n");
        assert!(import_csv(&bad_id).unwrap_err().to_string().contains("not a u64"));
    }

    #[test]
    fn streaming_csv_one_million_rows_roundtrip_and_memory_budget() {
        use std::io::{BufWriter, Write};

        let dir = tempdir().unwrap();
        let path = dir.path().join("one_million.csv");
        const N: usize = 1_000_000;
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut w = BufWriter::with_capacity(256 * 1024, file);
            writeln!(w, "idx,val,grp").unwrap();
            for i in 0..N {
                let grp = match i & 3 {
                    0 => "A",
                    1 => "B",
                    2 => "C",
                    _ => "D",
                };
                writeln!(w, "{i},{:.2},{grp}", (i as f64) * 0.25).unwrap();
            }
            w.flush().unwrap();
        }

        let outcome = import_csv(&path).unwrap();
        assert_eq!(outcome.batch.num_rows(), N);
        assert_eq!(outcome.batch.schema().field(0).data_type(), &DataType::Int64);
        assert_eq!(outcome.batch.schema().field(1).data_type(), &DataType::Float64);
        assert_eq!(outcome.batch.schema().field(2).data_type(), &DataType::Utf8);

        let table = crate::table::ColumnarTable::from_import_outcome(outcome).unwrap();
        assert_eq!(table.row_count(), N);
        assert_eq!(table.column_count(), 3);
        assert_eq!(table.ids()[0], 0);
        assert_eq!(table.ids()[N - 1], (N - 1) as u64);

        // Zero-copy Float64 slice directly over the 1M-row Arrow buffer.
        let vals = table.f64_slice_if_dense(1).expect("dense f64 slice");
        assert_eq!(vals.len(), N);
        assert!((vals[0] - 0.0).abs() < 1e-12);
        assert!((vals[N - 1] - ((N - 1) as f64) * 0.25).abs() < 1e-6);

        // Compact memory footprint: ~8 MB i64 + ~8 MB f64 + ~5 MB utf8 + ~8 MB ids = ~29 MB.
        let heap = table.estimated_heap_bytes();
        assert!(
            heap < 64 * 1024 * 1024,
            "expected < 64 MB for 1M x 3 table, got {heap} bytes"
        );
    }
}
