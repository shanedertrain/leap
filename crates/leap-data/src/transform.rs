//! Tabular transforms over Arrow `RecordBatch`es (e.g. the effective batch of
//! a [`crate::snapshot::Snapshot`]): group-by summary aggregation, wide-to-long
//! stacking / long-to-wide unstacking with explicit source-row provenance,
//! stable-RowId row subseting, and deterministic inner/left joins on key columns.
//!
//! Contract:
//! - Row identity is read from a UInt64 `id` column (default name `"id"`).
//!   Transforms never renumber RowIds; results carry them explicitly.
//! - Missing values are explicit nulls. Aggregates skip nulls; `mean`/`std`/
//!   `min`/`max`/`sum` are null for groups with zero non-null values.
//! - `std` is the sample standard deviation (ddof = 1); null when fewer than
//!   two non-null values exist.
//! - Output row order is deterministic: groups sorted by ascending key; stack
//!   rows in source row order (value columns iterated in the given order);
//!   unstack rows in first-appearance order of their `id`; join output in
//!   left-row order (ties broken by right row order); subset in original
//!   row order.
//! - Nulls in join keys never match.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, Int64Array, Int64Builder,
    RecordBatch, StringArray, StringBuilder, UInt64Array, UInt64Builder,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch as ArrowBatch;
use leap_core::{RowId, SelectionSet};

/// Default name of the UInt64 column holding stable row identities.
pub const DEFAULT_ID_COLUMN: &str = "id";

/// Errors produced by the tabular transforms.
#[derive(Debug, thiserror::Error)]
pub enum TransformError {
    #[error("unknown column: {0}")]
    UnknownColumn(String),
    #[error("id column {0} must be UInt64")]
    IdColumnNotUInt64(String),
    #[error("id column {column} contains a null at row {row}")]
    NullId { column: String, row: usize },
    #[error("key column contains a null at row {row}")]
    NullKey { row: usize },
    #[error("unsupported column type for {what}: {dtype:?}")]
    UnsupportedType { what: &'static str, dtype: DataType },
    #[error("duplicate column name after join: {0}")]
    DuplicateColumn(String),
    #[error("join key column missing or duplicate: {0}")]
    BadJoinKey(String),
    #[error("no value columns supplied for stack")]
    NoValueColumns,
    #[error("duplicate value column in stack: {0}")]
    DuplicateValueColumn(String),
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
}

pub type Result<T> = std::result::Result<T, TransformError>;

fn column_index(batch: &ArrowBatch, column: &str) -> Result<usize> {
    batch.schema().index_of(column).map_err(|_| TransformError::UnknownColumn(column.to_string()))
}

/// Read the UInt64 id column; returns the parsed RowIds (no renumbering).
fn read_ids(batch: &ArrowBatch, id_column: &str) -> Result<Vec<RowId>> {
    let idx = column_index(batch, id_column)?;
    let arr = batch.column(idx);
    if arr.data_type() != &DataType::UInt64 {
        return Err(TransformError::IdColumnNotUInt64(id_column.to_string()));
    }
    let s = arr.as_any().downcast_ref::<UInt64Array>().ok_or_else(|| {
        TransformError::IdColumnNotUInt64(id_column.to_string())
    })?;
    let mut ids = Vec::with_capacity(s.len());
    for i in 0..s.len() {
        if s.is_null(i) {
            return Err(TransformError::NullId { column: id_column.to_string(), row: i });
        }
        ids.push(RowId(s.value(i)));
    }
    Ok(ids)
}

/// Normalized comparable key value. Ordering: Null < Num < Text; Nums by
/// value; Texts by string. Numeric bits are stored in total-order encoding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum KeyVal {
    Null,
    Num(u64),
    Text(String),
}

impl KeyVal {
    fn num(f: f64) -> KeyVal {
        KeyVal::Num(order_bits(f))
    }

    fn num_value(&self) -> Option<f64> {
        match self {
            KeyVal::Num(b) => Some(unorder_bits(*b)),
            _ => None,
        }
    }
}

/// Order-preserving u64 encoding of an f64 (total order).
fn order_bits(f: f64) -> u64 {
    let b = f.to_bits();
    if f.is_sign_negative() { !b } else { b | (1u64 << 63) }
}

fn unorder_bits(b: u64) -> f64 {
    if b & (1u64 << 63) != 0 {
        f64::from_bits(b & !(1u64 << 63))
    } else {
        f64::from_bits(!b)
    }
}

impl PartialOrd for KeyVal {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for KeyVal {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match (self, other) {
            (KeyVal::Null, KeyVal::Null) => Equal,
            (KeyVal::Null, _) => Less,
            (_, KeyVal::Null) => Greater,
            (KeyVal::Num(a), KeyVal::Num(b)) => a.cmp(b),
            (KeyVal::Text(a), KeyVal::Text(b)) => a.cmp(b),
            (KeyVal::Num(_), KeyVal::Text(_)) => Less,
            (KeyVal::Text(_), KeyVal::Num(_)) => Greater,
        }
    }
}

/// Extract a numeric column (Float64/Int64/UInt64) as Vec<Option<f64>>.
fn numeric_values(batch: &ArrowBatch, column: &str) -> Result<Vec<Option<f64>>> {
    let idx = column_index(batch, column)?;
    let arr = batch.column(idx);
    let n = batch.num_rows();
    let mut out = Vec::with_capacity(n);
    match arr.data_type() {
        DataType::Float64 => {
            let s = arr.as_any().downcast_ref::<Float64Array>().ok_or(TransformError::UnsupportedType {
                what: "numeric column",
                dtype: arr.data_type().clone(),
            })?;
            for i in 0..n {
                out.push(if s.is_null(i) { None } else { Some(s.value(i)) });
            }
        }
        DataType::Int64 => {
            let s = arr.as_any().downcast_ref::<Int64Array>().ok_or(TransformError::UnsupportedType {
                what: "numeric column",
                dtype: arr.data_type().clone(),
            })?;
            for i in 0..n {
                out.push(if s.is_null(i) { None } else { Some(s.value(i) as f64) });
            }
        }
        DataType::UInt64 => {
            let s = arr.as_any().downcast_ref::<UInt64Array>().ok_or(TransformError::UnsupportedType {
                what: "numeric column",
                dtype: arr.data_type().clone(),
            })?;
            for i in 0..n {
                out.push(if s.is_null(i) { None } else { Some(s.value(i) as f64) });
            }
        }
        _ => {
            return Err(TransformError::UnsupportedType {
                what: "numeric column",
                dtype: arr.data_type().clone(),
            })
        }
    }
    Ok(out)
}

/// Extract a key column (Utf8/Float64/Int64/UInt64) as KeyVals.
fn key_values(batch: &ArrowBatch, column: &str) -> Result<Vec<KeyVal>> {
    let idx = column_index(batch, column)?;
    let arr = batch.column(idx);
    match arr.data_type() {
        DataType::Utf8 => {
            let s = arr.as_any().downcast_ref::<StringArray>().ok_or(TransformError::UnsupportedType {
                what: "key column",
                dtype: arr.data_type().clone(),
            })?;
            let n = batch.num_rows();
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                out.push(if s.is_null(i) { KeyVal::Null } else { KeyVal::Text(s.value(i).to_string()) });
            }
            Ok(out)
        }
        t if matches!(t, DataType::Float64 | DataType::Int64 | DataType::UInt64) => {
            let vals = numeric_values(batch, column)?;
            Ok(vals
                .into_iter()
                .map(|v| match v {
                    Some(f) => KeyVal::num(f),
                    None => KeyVal::Null,
                })
                .collect())
        }
        _ => Err(TransformError::UnsupportedType {
            what: "key column",
            dtype: arr.data_type().clone(),
        }),
    }
}

/// Build a group-key output column with the native type of `field`.
fn build_key_column(field: &Field, vals: &[KeyVal]) -> Result<ArrayRef> {
    match field.data_type() {
        DataType::Utf8 => {
            let mut out = StringBuilder::new();
            for v in vals {
                match v {
                    KeyVal::Text(s) => out.append_value(s),
                    KeyVal::Null => out.append_null(),
                    KeyVal::Num(_) => {
                        return Err(TransformError::UnsupportedType {
                            what: "group key column",
                            dtype: field.data_type().clone(),
                        })
                    }
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Float64 => {
            let mut out = Float64Builder::new();
            for v in vals {
                match v {
                    KeyVal::Num(_) => out.append_value(v.num_value().unwrap()),
                    KeyVal::Null => out.append_null(),
                    KeyVal::Text(_) => {
                        return Err(TransformError::UnsupportedType {
                            what: "group key column",
                            dtype: field.data_type().clone(),
                        })
                    }
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Int64 => {
            let mut out = Int64Builder::new();
            for v in vals {
                match v {
                    KeyVal::Num(_) => out.append_value(v.num_value().unwrap() as i64),
                    KeyVal::Null => out.append_null(),
                    KeyVal::Text(_) => {
                        return Err(TransformError::UnsupportedType {
                            what: "group key column",
                            dtype: field.data_type().clone(),
                        })
                    }
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::UInt64 => {
            let mut out = UInt64Builder::new();
            for v in vals {
                match v {
                    KeyVal::Num(_) => out.append_value(v.num_value().unwrap() as u64),
                    KeyVal::Null => out.append_null(),
                    KeyVal::Text(_) => {
                        return Err(TransformError::UnsupportedType {
                            what: "group key column",
                            dtype: field.data_type().clone(),
                        })
                    }
                }
            }
            Ok(Arc::new(out.finish()))
        }
        _ => Err(TransformError::UnsupportedType {
            what: "group key column",
            dtype: field.data_type().clone(),
        }),
    }
}

fn push_f64_col(columns: &mut Vec<ArrayRef>, vals: impl Iterator<Item = Option<f64>>) -> Result<()> {
    let mut out = Float64Builder::new();
    for v in vals {
        match v {
            Some(x) => out.append_value(x),
            None => out.append_null(),
        }
    }
    columns.push(Arc::new(out.finish()));
    Ok(())
}

fn push_i64_col(columns: &mut Vec<ArrayRef>, vals: impl Iterator<Item = u64>) {
    let mut out = Int64Builder::new();
    for v in vals {
        out.append_value(v as i64);
    }
    columns.push(Arc::new(out.finish()));
}

// ---------------------------------------------------------------------------
// 1. group_by_summary
// ---------------------------------------------------------------------------

/// Plain-data view of one group key cell (stable inspection).
#[derive(Debug, Clone, PartialEq)]
pub enum KeyValView {
    Null,
    Num(f64),
    Text(String),
}

impl From<KeyVal> for KeyValView {
    fn from(v: KeyVal) -> Self {
        match v {
            KeyVal::Null => KeyValView::Null,
            KeyVal::Num(_) => KeyValView::Num(v.num_value().unwrap()),
            KeyVal::Text(s) => KeyValView::Text(s),
        }
    }
}

/// Result of [`group_by_summary`]: one row per group, ordered by ascending
/// group key, plus the explicit group keys for each output row.
#[derive(Debug)]
pub struct GroupBySummary {
    pub batch: ArrowBatch,
    /// One entry per output row: the group key cells.
    pub groups: Vec<Vec<KeyValView>>,
}

struct Stats {
    count: u64,
    mean: Option<f64>,
    std: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    sum: Option<f64>,
}

fn summarize(values: &[Option<f64>]) -> Stats {
    let mut count = 0u64;
    let mut sum = 0.0;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for v in values {
        if let Some(x) = v {
            count += 1;
            sum += *x;
            if *x < min {
                min = *x;
            }
            if *x > max {
                max = *x;
            }
        }
    }
    if count == 0 {
        return Stats { count, mean: None, std: None, min: None, max: None, sum: None };
    }
    let mean = sum / count as f64;
    let std = if count >= 2 {
        let mut var_sum = 0.0;
        for v in values {
            if let Some(x) = v {
                let d = *x - mean;
                var_sum += d * d;
            }
        }
        Some((var_sum / (count - 1) as f64).sqrt())
    } else {
        None
    };
    Stats { count, mean: Some(mean), std, min: Some(min), max: Some(max), sum: Some(sum) }
}

/// Group `batch` by `group_columns` and compute per-numeric-column summary
/// statistics. Column layout: `{group cols}` + `count` (rows) + per numeric
/// column: `{col}_count`, `{col}_mean`, `{col}_std`, `{col}_min`, `{col}_max`,
/// `{col}_sum`. Output rows are ordered by ascending group key.
pub fn group_by_summary(
    batch: &ArrowBatch,
    group_columns: &[&str],
    numeric_columns: &[&str],
) -> Result<GroupBySummary> {
    if group_columns.is_empty() {
        return Err(TransformError::BadJoinKey("at least one group column is required".into()));
    }
    let group_vals: Vec<Vec<KeyVal>> = group_columns
        .iter()
        .map(|c| key_values(batch, c))
        .collect::<Result<Vec<_>>>()?;
    let numeric_vals: Vec<Vec<Option<f64>>> = numeric_columns
        .iter()
        .map(|c| numeric_values(batch, c))
        .collect::<Result<Vec<_>>>()?;

    let n = batch.num_rows();
    let mut key_pos: HashMap<Vec<KeyVal>, usize> = HashMap::new();
    let mut key_order: Vec<Vec<KeyVal>> = Vec::new();
    let mut key_rows: Vec<Vec<usize>> = Vec::new();
    for row in 0..n {
        let key: Vec<KeyVal> = group_vals.iter().map(|g| g[row].clone()).collect();
        match key_pos.get(&key) {
            Some(&pos) => key_rows[pos].push(row),
            None => {
                let pos = key_order.len();
                key_pos.insert(key.clone(), pos);
                key_order.push(key);
                key_rows.push(vec![row]);
            }
        }
    }
    let mut order: Vec<usize> = (0..key_order.len()).collect();
    order.sort_by(|&a, &b| key_order[a].cmp(&key_order[b]));

    let mut fields: Vec<Field> = group_columns
        .iter()
        .map(|c| {
            let idx = column_index(batch, c).unwrap();
            batch.schema().field(idx).clone()
        })
        .collect();
    fields.push(Field::new("count", DataType::Int64, false));
    for c in numeric_columns {
        for suffix in ["_count", "_mean", "_std", "_min", "_max", "_sum"] {
            let dt = if suffix == "_count" { DataType::Int64 } else { DataType::Float64 };
            let nullable = suffix != "_count";
            fields.push(Field::new(format!("{c}{suffix}"), dt, nullable));
        }
    }
    let schema = Arc::new(Schema::new(fields));

    let mut columns: Vec<ArrayRef> = Vec::new();
    for (j, _c) in group_columns.iter().enumerate() {
        let field = schema.field(j).clone();
        let vals: Vec<KeyVal> = order.iter().map(|&k| key_order[k][j].clone()).collect();
        columns.push(build_key_column(&field, &vals)?);
    }

    let mut count_col: Vec<u64> = Vec::new();
    let mut stats_per_col: Vec<Vec<Stats>> = (0..numeric_columns.len()).map(|_| Vec::new()).collect();
    for &k in &order {
        let rows = &key_rows[k];
        count_col.push(rows.len() as u64);
        for (j, vals) in numeric_vals.iter().enumerate() {
            let group_vals: Vec<Option<f64>> = rows.iter().map(|&r| vals[r]).collect();
            stats_per_col[j].push(summarize(&group_vals));
        }
    }

    push_i64_col(&mut columns, count_col.iter().copied());

    for j in 0..numeric_columns.len() {
        let stats = &stats_per_col[j];
        push_i64_col(&mut columns, stats.iter().map(|s| s.count));
        push_f64_col(&mut columns, stats.iter().map(|s| s.mean))?;
        push_f64_col(&mut columns, stats.iter().map(|s| s.std))?;
        push_f64_col(&mut columns, stats.iter().map(|s| s.min))?;
        push_f64_col(&mut columns, stats.iter().map(|s| s.max))?;
        push_f64_col(&mut columns, stats.iter().map(|s| s.sum))?;
    }

    let batch_out = RecordBatch::try_new(schema, columns)?;

    let groups: Vec<Vec<KeyValView>> = order
        .iter()
        .map(|&k| key_order[k].iter().cloned().map(KeyValView::from).collect())
        .collect();

    Ok(GroupBySummary { batch: batch_out, groups })
}

// ---------------------------------------------------------------------------
// 2. stack / unstack
// ---------------------------------------------------------------------------

/// Result of [`stack`]: long-format batch with columns `id`, `key` (Utf8, the
/// source column name) and `value` (Float64). RowIds are provenance-preserved
/// in the `id` column.
#[derive(Debug)]
pub struct StackedBatch {
    pub batch: ArrowBatch,
}

/// Stack numeric columns of `batch` into long format. Row `i` of the source
/// produces one output row per value column (value columns in the given order).
/// Missing values stay null; source RowIds are preserved in `id`.
pub fn stack(batch: &ArrowBatch, value_columns: &[&str], id_column: &str) -> Result<StackedBatch> {
    if value_columns.is_empty() {
        return Err(TransformError::NoValueColumns);
    }
    let mut seen = HashSet::new();
    for c in value_columns {
        if !seen.insert(*c) {
            return Err(TransformError::DuplicateValueColumn(c.to_string()));
        }
    }
    let ids = read_ids(batch, id_column)?;

    let mut id_col: Vec<u64> = Vec::new();
    let mut key_col: Vec<String> = Vec::new();
    let mut value_col: Vec<Option<f64>> = Vec::new();
    let per_col: Vec<Vec<Option<f64>>> = value_columns
        .iter()
        .map(|c| numeric_values(batch, c))
        .collect::<Result<Vec<_>>>()?;
    for row_idx in 0..batch.num_rows() {
        for (ci, c) in value_columns.iter().enumerate() {
            id_col.push(ids[row_idx].0);
            key_col.push(c.to_string());
            value_col.push(per_col[ci][row_idx]);
        }
    }

    let mut id_builder = UInt64Builder::new();
    for v in &id_col {
        id_builder.append_value(*v);
    }
    let mut key_builder = StringBuilder::new();
    for v in &key_col {
        key_builder.append_value(v);
    }
    let mut val_builder = Float64Builder::new();
    for v in &value_col {
        match v {
            Some(x) => val_builder.append_value(*x),
            None => val_builder.append_null(),
        }
    }

    let schema = Arc::new(Schema::new(vec![
        Field::new(id_column, DataType::UInt64, false),
        Field::new("key", DataType::Utf8, false),
        Field::new("value", DataType::Float64, true),
    ]));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(id_builder.finish()),
        Arc::new(key_builder.finish()),
        Arc::new(val_builder.finish()),
    ];
    let out = RecordBatch::try_new(schema, columns)?;
    Ok(StackedBatch { batch: out })
}

/// Result of [`unstack`]: wide-format batch with columns `id` and one Float64
/// column per requested key, plus the explicit RowId mapping. Rows are one per
/// distinct `id`, in first-appearance order.
#[derive(Debug)]
pub struct UnstackedBatch {
    pub batch: ArrowBatch,
    pub row_ids: Vec<RowId>,
}

/// Unstack a long-format batch (columns `id`, `key`, `value`) into wide form.
/// Keys not present in the explicit `keys` list are ignored. A missing
/// (id, key) combination produces a null cell. Source RowIds are preserved
/// in `id`.
pub fn unstack(
    batch: &ArrowBatch,
    keys: &[&str],
    id_column: &str,
    key_column: &str,
    value_column: &str,
) -> Result<UnstackedBatch> {
    let id_idx = column_index(batch, id_column)?;
    if batch.column(id_idx).data_type() != &DataType::UInt64 {
        return Err(TransformError::IdColumnNotUInt64(id_column.to_string()));
    }
    let id_arr = batch.column(id_idx).as_any().downcast_ref::<UInt64Array>().unwrap();
    let key_idx = column_index(batch, key_column)?;
    if batch.column(key_idx).data_type() != &DataType::Utf8 {
        return Err(TransformError::UnsupportedType {
            what: "key column",
            dtype: batch.column(key_idx).data_type().clone(),
        });
    }
    let key_arr = batch.column(key_idx).as_any().downcast_ref::<StringArray>().unwrap();
    let value_vals = numeric_values(batch, value_column)?;

    let n = batch.num_rows();
    let mut id_order: Vec<u64> = Vec::new();
    let mut id_pos: HashMap<u64, usize> = HashMap::new();
    for i in 0..n {
        if id_arr.is_null(i) {
            return Err(TransformError::NullId { column: id_column.to_string(), row: i });
        }
        let id = id_arr.value(i);
        if !id_pos.contains_key(&id) {
            id_pos.insert(id, id_order.len());
            id_order.push(id);
        }
    }

    let mut cells: Vec<Vec<Option<f64>>> = vec![vec![None; keys.len()]; id_order.len()];
    for i in 0..n {
        if key_arr.is_null(i) {
            return Err(TransformError::NullKey { row: i });
        }
        let key = key_arr.value(i);
        let Some(kp) = keys.iter().position(|k| *k == key) else { continue };
        let id = id_arr.value(i);
        let pos = id_pos[&id];
        cells[pos][kp] = value_vals[i];
    }

    let mut fields = vec![Field::new(id_column, DataType::UInt64, false)];
    for k in keys {
        fields.push(Field::new(*k, DataType::Float64, true));
    }
    let schema = Arc::new(Schema::new(fields));

    let mut columns: Vec<ArrayRef> = Vec::new();
    let mut id_builder = UInt64Builder::new();
    for id in &id_order {
        id_builder.append_value(*id);
    }
    columns.push(Arc::new(id_builder.finish()));
    for kp in 0..keys.len() {
        let mut vals = Float64Builder::new();
        for row in &cells {
            match row[kp] {
                Some(x) => vals.append_value(x),
                None => vals.append_null(),
            }
        }
        columns.push(Arc::new(vals.finish()));
    }

    let out = RecordBatch::try_new(schema, columns)?;
    let row_ids = id_order.iter().map(|&i| RowId(i)).collect();
    Ok(UnstackedBatch { batch: out, row_ids })
}

// ---------------------------------------------------------------------------
// 3. subset_rows
// ---------------------------------------------------------------------------

/// Result of [`subset_rows`]: the selected rows (in original row order) and
/// the explicit RowId mapping. RowIds are never renumbered.
#[derive(Debug)]
pub struct SubsetResult {
    pub batch: ArrowBatch,
    pub row_ids: Vec<RowId>,
}

/// Select rows by an explicit `SelectionSet`. Output rows preserve the
/// original row order; the selection is a set, never an ordering.
pub fn subset_rows(batch: &ArrowBatch, selection: &SelectionSet, id_column: &str) -> Result<SubsetResult> {
    let ids = read_ids(batch, id_column)?;
    let mut indices: Vec<usize> = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        if selection.contains(*id) {
            indices.push(i);
        }
    }
    let idx = arrow::array::UInt32Array::from(indices.iter().map(|&i| i as u32).collect::<Vec<u32>>());
    let schema = batch.schema();
    let mut columns: Vec<ArrayRef> = Vec::with_capacity(schema.fields().len());
    for c_i in 0..schema.fields().len() {
        columns.push(arrow::compute::take(batch.column(c_i), &idx, None)?);
    }
    let out = RecordBatch::try_new(schema.clone(), columns)?;
    let row_ids: Vec<RowId> = indices.iter().map(|&i| ids[i]).collect();
    Ok(SubsetResult { batch: out, row_ids })
}

// ---------------------------------------------------------------------------
// 4. inner_join / left_join
// ---------------------------------------------------------------------------

/// Result of a join: the joined batch in left-row order (ties broken by right
/// row order) and the left RowId of every output row.
#[derive(Debug)]
pub struct JoinResult {
    pub batch: ArrowBatch,
    pub left_row_ids: Vec<RowId>,
}

fn key_tuples(batch: &ArrowBatch, keys: &[&str]) -> Result<Vec<Vec<KeyVal>>> {
    let key_vals: Vec<Vec<KeyVal>> = keys.iter().map(|k| key_values(batch, k)).collect::<Result<_>>()?;
    let n = batch.num_rows();
    let mut out = Vec::with_capacity(n);
    for row in 0..n {
        out.push(key_vals.iter().map(|c| c[row].clone()).collect());
    }
    Ok(out)
}

fn right_index_map(batch: &ArrowBatch, keys: &[&str]) -> Result<HashMap<Vec<KeyVal>, Vec<usize>>> {
    let tuples = key_tuples(batch, keys)?;
    let mut map: HashMap<Vec<KeyVal>, Vec<usize>> = HashMap::new();
    for (i, t) in tuples.iter().enumerate() {
        // Null key tuples never match.
        if t.iter().any(|k| matches!(k, KeyVal::Null)) {
            continue;
        }
        map.entry(t.clone()).or_default().push(i);
    }
    Ok(map)
}

fn apply_null_mask(arr: ArrayRef, nulls: &[bool], dt: &DataType) -> Result<ArrayRef> {
    match dt {
        DataType::Float64 => {
            let src = arr.as_any().downcast_ref::<Float64Array>().unwrap();
            let mut out = Float64Builder::new();
            for i in 0..src.len() {
                if nulls[i] || src.is_null(i) {
                    out.append_null();
                } else {
                    out.append_value(src.value(i));
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Int64 => {
            let src = arr.as_any().downcast_ref::<Int64Array>().unwrap();
            let mut out = Int64Builder::new();
            for i in 0..src.len() {
                if nulls[i] || src.is_null(i) {
                    out.append_null();
                } else {
                    out.append_value(src.value(i));
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::UInt64 => {
            let src = arr.as_any().downcast_ref::<UInt64Array>().unwrap();
            let mut out = UInt64Builder::new();
            for i in 0..src.len() {
                if nulls[i] || src.is_null(i) {
                    out.append_null();
                } else {
                    out.append_value(src.value(i));
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Utf8 => {
            let src = arr.as_any().downcast_ref::<StringArray>().unwrap();
            let mut out = StringBuilder::new();
            for i in 0..src.len() {
                if nulls[i] || src.is_null(i) {
                    out.append_null();
                } else {
                    out.append_value(src.value(i));
                }
            }
            Ok(Arc::new(out.finish()))
        }
        DataType::Boolean => {
            let src = arr.as_any().downcast_ref::<BooleanArray>().unwrap();
            let mut out = BooleanBuilder::new();
            for i in 0..src.len() {
                if nulls[i] || src.is_null(i) {
                    out.append_null();
                } else {
                    out.append_value(src.value(i));
                }
            }
            Ok(Arc::new(out.finish()))
        }
        _ => Err(TransformError::UnsupportedType {
            what: "joined column",
            dtype: dt.clone(),
        }),
    }
}

fn build_output_batch(
    left: &ArrowBatch,
    right: &ArrowBatch,
    keys: &[&str],
    left_rows: &[usize],
    right_rows: &[Option<usize>],
    id_column: &str,
) -> Result<ArrowBatch> {
    let left_schema = left.schema();
    let right_schema = right.schema();
    let mut out_fields: Vec<Field> = left_schema.fields().iter().map(|f| f.as_ref().clone()).collect();
    for field in right_schema.fields() {
        let name = field.name();
        if keys.contains(&name.as_str()) || name.as_str() == id_column {
            continue;
        }
        if left_schema.field_with_name(name).is_ok() {
            return Err(TransformError::DuplicateColumn(name.clone()));
        }
        out_fields.push(Field::new(name, field.data_type().clone(), true));
    }
    let schema = Arc::new(Schema::new(out_fields));
    let n_out = left_rows.len();

    // Left columns: take rows in left order.
    let mut columns: Vec<ArrayRef> = Vec::new();
    for c_i in 0..left_schema.fields().len() {
        let col = left.column(c_i);
        let idx = arrow::array::UInt32Array::from(left_rows.iter().map(|&r| r as u32).collect::<Vec<u32>>());
        columns.push(arrow::compute::take(col, &idx, None)?);
    }

    // Right columns (non-key): value or null per output row.
    for (c_i, field) in right_schema.fields().iter().enumerate() {
        let name = field.name();
        if keys.contains(&name.as_str()) || name.as_str() == id_column {
            continue;
        }
        let col = right.column(c_i);
        let mut idx: Vec<u32> = Vec::with_capacity(n_out);
        let mut nulls = vec![false; n_out];
        for (j, &r) in right_rows.iter().enumerate() {
            match r {
                Some(ri) => {
                    idx.push(ri as u32);
                    nulls[j] = false;
                }
                None => {
                    idx.push(0); // placeholder masked below
                    nulls[j] = true;
                }
            }
        }
        let idxs = arrow::array::UInt32Array::from(idx);
        let taken = arrow::compute::take(col, &idxs, None)?;
        columns.push(apply_null_mask(taken, &nulls, field.data_type())?);
    }

    RecordBatch::try_new(schema, columns).map_err(Into::into)
}

/// Inner join on key columns. Output rows are left rows with one matching
/// right row each; a left row with N matching right rows yields N rows.
/// Deterministic order: left-row order, ties by right row order.
pub fn inner_join(left: &ArrowBatch, right: &ArrowBatch, keys: &[&str], id_column: &str) -> Result<JoinResult> {
    join(left, right, keys, id_column, true)
}

/// Left join on key columns. Output rows: one per left row (per match); a
/// left row with no match yields a single null-padded row. Deterministic
/// order: left-row order, ties by right row order.
pub fn left_join(left: &ArrowBatch, right: &ArrowBatch, keys: &[&str], id_column: &str) -> Result<JoinResult> {
    join(left, right, keys, id_column, false)
}

fn join(
    left: &ArrowBatch,
    right: &ArrowBatch,
    keys: &[&str],
    id_column: &str,
    inner: bool,
) -> Result<JoinResult> {
    if keys.is_empty() {
        return Err(TransformError::BadJoinKey("at least one join key is required".into()));
    }
    let mut seen_keys = HashSet::new();
    for k in keys {
        if !seen_keys.insert(*k) {
            return Err(TransformError::BadJoinKey(k.to_string()));
        }
    }
    let left_ids = read_ids(left, id_column)?;
    let _right_ids = read_ids(right, id_column)?;

    let right_map = right_index_map(right, keys)?;
    let left_tuples = key_tuples(left, keys)?;

    let mut left_rows: Vec<usize> = Vec::new();
    let mut right_rows: Vec<Option<usize>> = Vec::new();
    for (i, t) in left_tuples.iter().enumerate() {
        if t.iter().any(|k| matches!(k, KeyVal::Null)) {
            if !inner {
                left_rows.push(i);
                right_rows.push(None);
            }
            continue;
        }
        match right_map.get(t) {
            Some(matches) => {
                for &r in matches {
                    left_rows.push(i);
                    right_rows.push(Some(r));
                }
            }
            None => {
                if !inner {
                    left_rows.push(i);
                    right_rows.push(None);
                }
            }
        }
    }

    let left_ids_out: Vec<RowId> = left_rows.iter().map(|&i| left_ids[i]).collect();
    let batch_out = build_output_batch(left, right, keys, &left_rows, &right_rows, id_column)?;

    Ok(JoinResult { batch: batch_out, left_row_ids: left_ids_out })
}


#[cfg(test)]
mod tests {
    use super::*;

    fn batch_with_nulls() -> ArrowBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("grp", DataType::Utf8, true),
            Field::new("x", DataType::Float64, true),
            Field::new("y", DataType::Int64, true),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt64Array::from(vec![1u64, 2, 3, 4])),
                Arc::new(StringArray::from(vec![Some("A"), Some("B"), Some("A"), None])),
                Arc::new(Float64Array::from(vec![Some(1.5), Some(2.5), None, Some(4.5)])),
                Arc::new(Int64Array::from(vec![Some(10i64), Some(20), None, None])),
            ],
        )
        .unwrap()
    }

    fn empty_batch() -> ArrowBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("grp", DataType::Utf8, true),
            Field::new("x", DataType::Float64, true),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt64Array::from(Vec::<u64>::new())),
                Arc::new(StringArray::from(Vec::<String>::new())),
                Arc::new(Float64Array::from(Vec::<f64>::new())),
            ],
        )
        .unwrap()
    }

    fn f64_col(batch: &ArrowBatch, name: &str) -> Vec<Option<f64>> {
        let idx = batch.schema().index_of(name).unwrap();
        let arr = batch.column(idx).as_any().downcast_ref::<Float64Array>().unwrap();
        (0..arr.len()).map(|i| if arr.is_null(i) { None } else { Some(arr.value(i)) }).collect()
    }

    fn i64_col(batch: &ArrowBatch, name: &str) -> Vec<i64> {
        let idx = batch.schema().index_of(name).unwrap();
        let arr = batch.column(idx).as_any().downcast_ref::<Int64Array>().unwrap();
        (0..arr.len()).map(|i| arr.value(i)).collect()
    }

    fn ids_of(batch: &ArrowBatch) -> Vec<u64> {
        let idx = batch.schema().index_of("id").unwrap();
        let arr = batch.column(idx).as_any().downcast_ref::<UInt64Array>().unwrap();
        arr.values().to_vec()
    }

    // ---- group_by_summary ----

    #[test]
    fn group_by_summary_basic() {
        let b = batch_with_nulls();
        let out = group_by_summary(&b, &["grp"], &["x", "y"]).unwrap();
        // Groups: A, B, <null>
        let keys: Vec<Vec<KeyValView>> = out.groups.clone();
        assert_eq!(keys.len(), 3);
        assert!(matches!(keys[0][0], KeyValView::Null));
        assert!(matches!(keys[1][0], KeyValView::Text(ref s) if s == "A"));
        assert!(matches!(keys[2][0], KeyValView::Text(ref s) if s == "B"));

        assert!(out.batch.schema().field_with_name("id").is_err());
    }

    #[test]
    fn group_by_summary_missing_values_skip_nulls() {
        let b = batch_with_nulls();
        let out = group_by_summary(&b, &["grp"], &["x"]).unwrap();
        assert_eq!(out.batch.num_rows(), 3);
        let x_mean = f64_col(&out.batch, "x_mean");
        // ordering: Null group, A group, B group
        // <null> row 3: mean 4.5
        assert_eq!(x_mean[0], Some(4.5));
        // Group A rows 0 (1.5) and 2 (null): mean 1.5
        assert_eq!(x_mean[1], Some(1.5));
        // Group B row 1: 2.5
        assert_eq!(x_mean[2], Some(2.5));
        let x_count = i64_col(&out.batch, "x_count");
        assert_eq!(x_count, vec![1, 1, 1]);
        // std of single-value groups is null
        let x_std = f64_col(&out.batch, "x_std");
        assert_eq!(x_std[1], None);
        // row counts: <null> has 1 row, A has 2 rows, B has 1 row
        let count = i64_col(&out.batch, "count");
        assert_eq!(count, vec![1, 2, 1]);
        // sum
        let x_sum = f64_col(&out.batch, "x_sum");
        assert_eq!(x_sum[1], Some(1.5));
    }

    #[test]
    fn group_by_summary_empty() {
        let b = empty_batch();
        let out = group_by_summary(&b, &["grp"], &["x"]).unwrap();
        assert_eq!(out.batch.num_rows(), 0);
        assert!(out.groups.is_empty());
    }

    #[test]
    fn group_by_summary_std_sample_ddof1() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("grp", DataType::Utf8, false),
            Field::new("x", DataType::Float64, false),
        ]));
        let b = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt64Array::from(vec![1u64, 2, 3])),
                Arc::new(StringArray::from(vec!["g", "g", "g"])),
                Arc::new(Float64Array::from(vec![2.0, 4.0, 6.0])),
            ],
        )
        .unwrap();
        let out = group_by_summary(&b, &["grp"], &["x"]).unwrap();
        let x_std = f64_col(&out.batch, "x_std");
        // sample std of [2,4,6] = 2.0
        assert!((x_std[0].unwrap() - 2.0).abs() < 1e-12);
    }

    // ---- stack / unstack ----

    #[test]
    fn stack_preserves_row_ids_and_nulls() {
        let b = batch_with_nulls();
        let out = stack(&b, &["x", "y"], "id").unwrap();
        assert_eq!(out.batch.num_rows(), 8);
        let ids = ids_of(&out.batch);
        // value columns iterated in given order; row 0 -> x then y
        assert_eq!(ids, vec![1, 1, 2, 2, 3, 3, 4, 4]);
        let keys: Vec<String> = out.batch.column(1).as_any().downcast_ref::<StringArray>().unwrap().iter().map(|v| v.unwrap().to_string()).collect();
        assert_eq!(keys, vec!["x", "y", "x", "y", "x", "y", "x", "y"]);
        let values = f64_col(&out.batch, "value");
        assert_eq!(values[0], Some(1.5));
        assert_eq!(values[2], Some(2.5));
        assert_eq!(values[4], None); // row 3 x is null
        assert_eq!(values[6], Some(4.5));
    }

    #[test]
    fn stack_empty() {
        let b = empty_batch();
        let out = stack(&b, &["x"], "id").unwrap();
        assert_eq!(out.batch.num_rows(), 0);
    }

    #[test]
    fn unstack_restores_wide_and_preserves_ids() {
        let b = batch_with_nulls();
        let stacked = stack(&b, &["x", "y"], "id").unwrap();
        let out = unstack(&stacked.batch, &["x", "y"], "id", "key", "value").unwrap();
        assert_eq!(ids_of(&out.batch), vec![1, 2, 3, 4]);
        assert_eq!(out.row_ids.len(), 4);
        assert_eq!(ids_of(&out.batch), out.row_ids.iter().map(|r| r.0).collect::<Vec<u64>>());
        let x = f64_col(&out.batch, "x");
        assert_eq!(x, vec![Some(1.5), Some(2.5), None, Some(4.5)]);
        let y = f64_col(&out.batch, "y");
        assert_eq!(y, vec![Some(10.0), Some(20.0), None, None]);
    }

    #[test]
    fn unstack_missing_combination_is_null() {
        // long table with only one key per id
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, false),
            Field::new("value", DataType::Float64, true),
        ]));
        let b = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt64Array::from(vec![7u64, 7])),
                Arc::new(StringArray::from(vec!["a", "b"])),
                Arc::new(Float64Array::from(vec![Some(1.0), Some(2.0)])),
            ],
        )
        .unwrap();
        let out = unstack(&b, &["a", "b", "c"], "id", "key", "value").unwrap();
        assert_eq!(out.batch.num_rows(), 1);
        let c = f64_col(&out.batch, "c");
        assert_eq!(c, vec![None]);
    }

    // ---- subset_rows ----

    #[test]
    fn subset_rows_preserves_row_ids() {
        let b = batch_with_nulls();
        let selection = SelectionSet::from_ids([RowId(1), RowId(3)]);
        let out = subset_rows(&b, &selection, "id").unwrap();
        assert_eq!(ids_of(&out.batch), vec![1, 3]);
        assert_eq!(out.row_ids, vec![RowId(1), RowId(3)]);
    }

    #[test]
    fn subset_rows_empty_and_empty_selection() {
        let b = batch_with_nulls();
        let empty_sel = SelectionSet::from_ids(Vec::<RowId>::new());
        let out = subset_rows(&b, &empty_sel, "id").unwrap();
        assert_eq!(out.batch.num_rows(), 0);
        assert!(out.row_ids.is_empty());

        let b_empty = empty_batch();
        let sel = SelectionSet::from_ids([RowId(99)]);
        let out = subset_rows(&b_empty, &sel, "id").unwrap();
        assert_eq!(out.batch.num_rows(), 0);
    }

    // ---- joins ----

    fn join_inputs() -> (ArrowBatch, ArrowBatch) {
        let schema_l = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, true),
            Field::new("a", DataType::Float64, true),
        ]));
        let left = RecordBatch::try_new(
            schema_l,
            vec![
                Arc::new(UInt64Array::from(vec![1u64, 2, 3])),
                Arc::new(StringArray::from(vec![Some("k"), Some("k"), None])),
                Arc::new(Float64Array::from(vec![Some(1.0), Some(2.0), Some(3.0)])),
            ],
        )
        .unwrap();
        let schema_r = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, true),
            Field::new("b", DataType::Int64, true),
        ]));
        let right = RecordBatch::try_new(
            schema_r,
            vec![
                Arc::new(UInt64Array::from(vec![10u64, 11])),
                Arc::new(StringArray::from(vec![Some("k"), Some("z")])),
                Arc::new(Int64Array::from(vec![Some(100i64), Some(200)])),
            ],
        )
        .unwrap();
        (left, right)
    }

    #[test]
    fn inner_join_drops_non_matching() {
        let (l, r) = join_inputs();
        let out = inner_join(&l, &r, &["key"], "id").unwrap();
        // Left rows 1,2 match k; row 3 (null key) dropped
        assert_eq!(out.batch.num_rows(), 2);
        assert_eq!(out.left_row_ids, vec![RowId(1), RowId(2)]);
        let b = i64_col(&out.batch, "b");
        assert_eq!(b, vec![100, 100]);
    }

    #[test]
    fn left_join_pads_missing() {
        let (l, r) = join_inputs();
        let out = left_join(&l, &r, &["key"], "id").unwrap();
        assert_eq!(out.batch.num_rows(), 3);
        assert_eq!(out.left_row_ids, vec![RowId(1), RowId(2), RowId(3)]);
        let b_idx = out.batch.schema().index_of("b").unwrap();
        let b_arr = out.batch.column(b_idx).as_any().downcast_ref::<Int64Array>().unwrap();
        assert!(!b_arr.is_null(0) && b_arr.value(0) == 100);
        assert!(!b_arr.is_null(1) && b_arr.value(1) == 100);
        assert!(b_arr.is_null(2));
    }

    #[test]
    fn join_empty() {
        let schema_l = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, true),
        ]));
        let l = RecordBatch::try_new(
            schema_l,
            vec![
                Arc::new(UInt64Array::from(Vec::<u64>::new())),
                Arc::new(StringArray::from(Vec::<String>::new())),
            ],
        )
        .unwrap();
        let schema_r = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, true),
            Field::new("b", DataType::Int64, true),
        ]));
        let r = RecordBatch::try_new(
            schema_r,
            vec![
                Arc::new(UInt64Array::from(Vec::<u64>::new())),
                Arc::new(StringArray::from(Vec::<String>::new())),
                Arc::new(Int64Array::from(Vec::<i64>::new())),
            ],
        )
        .unwrap();
        let out = left_join(&l, &r, &["key"], "id").unwrap();
        assert_eq!(out.batch.num_rows(), 0);
        let out2 = inner_join(&l, &r, &["key"], "id").unwrap();
        assert_eq!(out2.batch.num_rows(), 0);
    }

    #[test]
    fn join_duplicate_name_rejected() {
        // right column name collides with left (non-key) column
        let schema_l = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, false),
            Field::new("a", DataType::Float64, true),
        ]));
        let l = RecordBatch::try_new(
            schema_l,
            vec![
                Arc::new(UInt64Array::from(vec![1u64])),
                Arc::new(StringArray::from(vec!["k"])),
                Arc::new(Float64Array::from(vec![Some(1.0)])),
            ],
        )
        .unwrap();
        let schema_r = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("key", DataType::Utf8, false),
            Field::new("a", DataType::Float64, true),
        ]));
        let r = RecordBatch::try_new(
            schema_r,
            vec![
                Arc::new(UInt64Array::from(vec![2u64])),
                Arc::new(StringArray::from(vec!["k"])),
                Arc::new(Float64Array::from(vec![Some(2.0)])),
            ],
        )
        .unwrap();
        let err = inner_join(&l, &r, &["key"], "id").unwrap_err();
        assert!(err.to_string().contains("duplicate column"));
    }
}
