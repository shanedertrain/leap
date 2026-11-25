//! Deterministic synthetic dataset generator for benchmark fixtures.
//!
//! Produces Arrow `RecordBatch`es, Parquet files and CSV files from a fixed
//! seed (default 20261123). All outputs are byte-identical across runs on the
//! same crate/library versions.

use std::fs::File;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, Float64Array, Int64Array, StringArray, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use sha2::{Digest, Sha256};

pub const SEED: u64 = 20261123;
pub const BASE_EPOCH_NS: i64 = 1_700_000_000_000_000_000; // 2023-11-14T22:13:20Z
pub const NAMESPACE: &str = "bench-fixtures";
pub const GENERATOR_VERSION: u32 = 1;

const CATEGORIES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];
const OUTLIER_EVERY: u64 = 100; // 1% of rows are 100x outliers in `independent`
const NULL_EVERY: u64 = 10; // 10% of `measured` cells are null
const OUTLIER_FACTOR: f64 = 100.0;

/// Configuration for a generated dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureConfig {
    pub seed: u64,
    pub rows: usize,
}

impl Default for FixtureConfig {
    fn default() -> Self {
        Self {
            seed: SEED,
            rows: 10_000,
        }
    }
}

impl FixtureConfig {
    pub fn new(rows: usize) -> Self {
        Self {
            seed: SEED,
            rows,
        }
    }
}

/// The exact fixture schema (names, types, nullability).
pub fn fixture_schema() -> Schema {
    Schema::new(vec![
        Field::new("row_id", DataType::UInt64, false),
        Field::new("ts_ns", DataType::Int64, false),
        Field::new("correlated_x", DataType::Float64, false),
        Field::new("correlated_y", DataType::Float64, false),
        Field::new("independent", DataType::Float64, false),
        Field::new("category", DataType::Utf8, false),
        Field::new("measured", DataType::Float64, true),
    ])
}

/// Generate the deterministic RecordBatch for `cfg`.
pub fn generate(cfg: &FixtureConfig) -> Result<RecordBatch, Box<dyn std::error::Error + Send + Sync>> {
    let mut rng = StdRng::seed_from_u64(cfg.seed);

    let mut row_id = Vec::with_capacity(cfg.rows);
    let mut ts_ns = Vec::with_capacity(cfg.rows);
    let mut correlated_x = Vec::with_capacity(cfg.rows);
    let mut correlated_y = Vec::with_capacity(cfg.rows);
    let mut independent = Vec::with_capacity(cfg.rows);
    let mut category = Vec::with_capacity(cfg.rows);
    // `measured`: null exactly when row_id % NULL_EVERY == 0.
    let mut measured: Vec<Option<f64>> = Vec::with_capacity(cfg.rows);

    for i in 1..=cfg.rows as u64 {
        let x = rng.random::<f64>() * 100.0;
        let noise = rng.random::<f64>() * 2.0 - 1.0;
        let y = x * 2.0 + noise;
        let mut ind = rng.random::<f64>() * 1.0;
        if i % OUTLIER_EVERY == 0 {
            ind *= OUTLIER_FACTOR;
        }
        let ts = BASE_EPOCH_NS + rng.random_range(0..10_000_000_000_000i64);
        let cat = CATEGORIES[rng.random_range(0..CATEGORIES.len())];

        row_id.push(i);
        ts_ns.push(ts);
        correlated_x.push(x);
        correlated_y.push(y);
        independent.push(ind);
        category.push(cat);
        measured.push(if i % NULL_EVERY == 0 {
            None
        } else {
            Some(x * 0.5 + noise)
        });
    }

    let schema = fixture_schema();
    let columns: Vec<ArrayRef> = vec![
        Arc::new(UInt64Array::from(row_id)),
        Arc::new(Int64Array::from(ts_ns)),
        Arc::new(Float64Array::from(correlated_x)),
        Arc::new(Float64Array::from(correlated_y)),
        Arc::new(Float64Array::from(independent)),
        Arc::new(StringArray::from(category)),
        Arc::new(Float64Array::from(measured)),
    ];

    Ok(RecordBatch::try_new(Arc::new(schema), columns)?)
}

/// Write the batch to `path` as a Parquet file.
pub fn write_parquet(
    batch: &RecordBatch,
    path: impl AsRef<Path>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let file = File::create(path)?;
    let props = parquet::file::properties::WriterProperties::builder()
        .set_compression(parquet::basic::Compression::SNAPPY)
        .build();
    let mut writer = parquet::arrow::ArrowWriter::try_new(file, batch.schema(), Some(props))?;
    writer.write(batch)?;
    writer.close()?;
    Ok(())
}

/// Serialize the batch to Parquet bytes (in memory).
pub fn parquet_bytes(batch: &RecordBatch) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let mut buf = Vec::new();
    let props = parquet::file::properties::WriterProperties::builder()
        .set_compression(parquet::basic::Compression::SNAPPY)
        .build();
    let mut writer = parquet::arrow::ArrowWriter::try_new(&mut buf, batch.schema(), Some(props))?;
    writer.write(batch)?;
    writer.close()?;
    Ok(buf)
}

/// Read a Parquet file back into a single RecordBatch.
pub fn read_parquet(
    path: impl AsRef<Path>,
) -> Result<RecordBatch, Box<dyn std::error::Error + Send + Sync>> {
    let file = File::open(path)?;
    let builder = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(file)?;
    let reader = builder.build()?;
    let mut batches = Vec::new();
    for b in reader {
        batches.push(b?);
    }
    if batches.is_empty() {
        return Ok(RecordBatch::new_empty(Arc::new(fixture_schema())));
    }
    if batches.len() == 1 {
        return Ok(batches.pop().unwrap());
    }
    let schema = batches[0].schema();
    Ok(arrow::compute::concat_batches(&schema, &batches)?)
}

/// Write the batch to `path` as CSV (header row + one row per record, empty
/// cell for nulls).
pub fn write_csv(
    batch: &RecordBatch,
    path: impl AsRef<Path>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut buf = Vec::new();
    {
        let mut w = csv::Writer::from_writer(&mut buf);
        write_csv_into(batch, &mut w)?;
        w.flush()?;
    }
    std::fs::write(path, buf)?;
    Ok(())
}

/// Serialize the batch to CSV bytes (in memory).
pub fn csv_bytes(batch: &RecordBatch) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let mut buf = Vec::new();
    {
        let mut w = csv::Writer::from_writer(&mut buf);
        write_csv_into(batch, &mut w)?;
        w.flush()?;
    }
    Ok(buf)
}

fn write_csv_into<W: Write>(
    batch: &RecordBatch,
    w: &mut csv::Writer<W>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    w.write_record(fixture_schema().fields().iter().map(|f| f.name().clone()))?;
    let row_id = batch
        .column(0)
        .as_ref()
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap();
    let ts_ns = batch
        .column(1)
        .as_ref()
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    let cx = batch
        .column(2)
        .as_ref()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let cy = batch
        .column(3)
        .as_ref()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let ind = batch
        .column(4)
        .as_ref()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let cat = batch
        .column(5)
        .as_ref()
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let meas = batch
        .column(6)
        .as_ref()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();

    for row in 0..batch.num_rows() {
        let measured_cell = if meas.is_null(row) {
            String::new()
        } else {
            format!("{}", meas.value(row))
        };
        w.write_record([
            row_id.value(row).to_string(),
            ts_ns.value(row).to_string(),
            format!("{}", cx.value(row)),
            format!("{}", cy.value(row)),
            format!("{}", ind.value(row)),
            cat.value(row).to_string(),
            measured_cell,
        ])?;
    }
    Ok(())
}

/// SHA-256 of the given bytes, hex-encoded.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// SHA-256 of a file on disk, hex-encoded.
pub fn sha256_file(path: impl AsRef<Path>) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    Ok(sha256_hex(&std::fs::read(path)?))
}

/// Read CSV bytes back into rows (header excluded).
pub fn csv_rows(bytes: &[u8]) -> Result<Vec<Vec<String>>, Box<dyn std::error::Error + Send + Sync>> {
    let mut rdr = csv::Reader::from_reader(Cursor::new(bytes));
    let mut out = Vec::new();
    for rec in rdr.records() {
        out.push(rec?.iter().map(|s| s.to_string()).collect());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bench-fixtures-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn schema_is_exact() {
        let s = fixture_schema();
        let expected = vec![
            ("row_id", DataType::UInt64, false),
            ("ts_ns", DataType::Int64, false),
            ("correlated_x", DataType::Float64, false),
            ("correlated_y", DataType::Float64, false),
            ("independent", DataType::Float64, false),
            ("category", DataType::Utf8, false),
            ("measured", DataType::Float64, true),
        ];
        assert_eq!(s.fields().len(), expected.len());
        for (i, (name, dt, nullable)) in expected.iter().enumerate() {
            let f = s.field(i);
            assert_eq!(f.name(), name);
            assert_eq!(f.data_type(), dt);
            assert_eq!(f.is_nullable(), *nullable);
        }
    }

    #[test]
    fn determinism_byte_identical() {
        let cfg = FixtureConfig::default();
        let b1 = generate(&cfg).unwrap();
        let b2 = generate(&cfg).unwrap();
        assert_eq!(b1, b2);
        assert_eq!(parquet_bytes(&b1).unwrap(), parquet_bytes(&b2).unwrap());
        assert_eq!(csv_bytes(&b1).unwrap(), csv_bytes(&b2).unwrap());
    }

    #[test]
    fn row_ids_monotonic_and_null_count_exact() {
        let cfg = FixtureConfig::new(1_234);
        let b = generate(&cfg).unwrap();
        assert_eq!(b.num_rows(), 1_234);
        let row_id = b
            .column(0)
            .as_ref()
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        for i in 0..b.num_rows() {
            assert_eq!(row_id.value(i), (i + 1) as u64);
        }
        let meas = b
            .column(6)
            .as_ref()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        let nulls = (0..b.num_rows()).filter(|&i| meas.is_null(i)).count();
        assert_eq!(nulls, 1_234 / 10);
    }

    #[test]
    fn parquet_round_trip_parity() {
        let cfg = FixtureConfig::new(5_001);
        let b = generate(&cfg).unwrap();
        let dir = tmp_dir("parquet");
        let path = dir.join("fixture.parquet");
        write_parquet(&b, &path).unwrap();
        let back = read_parquet(&path).unwrap();
        assert_eq!(back, b);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn csv_round_trip_parity() {
        let cfg = FixtureConfig::new(2_000);
        let b = generate(&cfg).unwrap();
        let bytes = csv_bytes(&b).unwrap();
        let rows = csv_rows(&bytes).unwrap();
        assert_eq!(rows.len(), 2_000);
        let row_id = b
            .column(0)
            .as_ref()
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        let meas = b
            .column(6)
            .as_ref()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), 7);
            assert_eq!(row[0], row_id.value(i).to_string());
            if meas.is_null(i) {
                assert_eq!(row[6], "");
            } else {
                assert_eq!(row[6], format!("{}", meas.value(i)));
            }
        }
    }

    #[test]
    fn manifest_checksums_match_generator() {
        let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("benchmarks")
            .join("fixtures_manifest.json")
            .canonicalize()
            .unwrap();
        let text = std::fs::read_to_string(&manifest_path).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(manifest["seed"], SEED);
        assert_eq!(manifest["generator_version"], GENERATOR_VERSION);
        for fixture in manifest["fixtures"].as_array().unwrap() {
            let rows = fixture["rows"].as_u64().unwrap() as usize;
            let cfg = FixtureConfig {
                seed: manifest["seed"].as_u64().unwrap(),
                rows,
            };
            let batch = generate(&cfg).unwrap();
            let parquet_hex = sha256_hex(&parquet_bytes(&batch).unwrap());
            let csv_hex = sha256_hex(&csv_bytes(&batch).unwrap());
            assert_eq!(
                parquet_hex,
                fixture["parquet_sha256"].as_str().unwrap(),
                "parquet checksum mismatch for fixture {}",
                fixture["name"].as_str().unwrap()
            );
            assert_eq!(
                csv_hex,
                fixture["csv_sha256"].as_str().unwrap(),
                "csv checksum mismatch for fixture {}",
                fixture["name"].as_str().unwrap()
            );
        }
    }
}
