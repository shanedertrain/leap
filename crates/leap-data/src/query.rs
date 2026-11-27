//! Deterministic column sort and predicate filter over Arrow `RecordBatch`es.
//!
//! Contract (mirrors the DATA_MODEL.md row-identity rules):
//! - Sorting and filtering never renumber `RowId`s and never drop rows
//!   silently: every result carries the stable ordering as an explicit
//!   `Vec<RowId>` (sort) or an explicit `SelectionSet` (filter).
//! - A `SelectionSet` is always explicit and never encodes implicit exclusion;
//!   a filter result selection contains exactly the matching RowIds.
//! - Sorts are stable: rows with equal keys keep their original relative order.
//! - Nulls always sort last, in both ascending and descending order.
//! - Filters are stable: surviving rows keep their original relative order.
//!
//! RowIds are read from a UInt64 `id` column (default name `"id"`, overridable).
//!
//! Numeric keys are compared in `f64`; integers beyond 2^53 lose exact precision
//! (documented; matches the R05 prototype convention). NaN sorts as "+infinity"
//! (i.e. after all finite values, before nulls). Comparisons involving NaN
//! cells never match a predicate.

use std::cmp::Ordering;
use std::collections::HashSet;

use arrow::array::{Array, ArrayRef, Float64Array, Int64Array, StringArray, UInt32Array, UInt64Array};
use arrow::compute::take;
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch as ArrowBatch;
use leap_core::{RowId, SelectionSet};

/// Default name of the UInt64 column holding stable row identities.
pub const DEFAULT_ID_COLUMN: &str = "id";

/// Errors produced by the sort/filter API.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    #[error("unknown column: {0}")]
    UnknownColumn(String),
    #[error("id column {0} must be UInt64")]
    IdColumnNotUInt64(String),
    #[error("id column {column} contains a null at row {row}")]
    NullId { column: String, row: usize },
    #[error("unsupported array type for {what}: {dtype:?}")]
    UnsupportedType {
        what: &'static str,
        dtype: DataType,
    },
    #[error("row id column {column} must contain exactly {row_count} rows")]
    IdLengthMismatch { column: String, row_count: usize },
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
}

pub type Result<T> = std::result::Result<T, QueryError>;

/// Sort direction. Nulls always sort last regardless of direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// A typed comparable scalar used by predicates.
pub use leap_core::CellValue as ScalarValue;

/// Predicate operations over a single column.
#[derive(Debug, Clone, PartialEq)]
pub enum Predicate {
    Eq { column: String, value: ScalarValue },
    Ne { column: String, value: ScalarValue },
    Lt { column: String, value: ScalarValue },
    Lte { column: String, value: ScalarValue },
    Gt { column: String, value: ScalarValue },
    Gte { column: String, value: ScalarValue },
    InSet { column: String, values: Vec<ScalarValue> },
    NotNull { column: String },
}

impl Predicate {
    pub fn column(&self) -> &str {
        match self {
            Predicate::Eq { column, .. }
            | Predicate::Ne { column, .. }
            | Predicate::Lt { column, .. }
            | Predicate::Lte { column, .. }
            | Predicate::Gt { column, .. }
            | Predicate::Gte { column, .. }
            | Predicate::InSet { column, .. }
            | Predicate::NotNull { column } => column,
        }
    }
}

/// Result of a stable sort. `order[i]` is the `RowId` of the row now at position `i`.
#[derive(Debug)]
pub struct SortedBatch {
    pub batch: ArrowBatch,
    pub order: Vec<RowId>,
}

/// Result of a predicate filter. `selection` is the explicit selection of exactly
/// the matching RowIds; surviving rows keep their original relative order.
#[derive(Debug)]
pub struct FilteredBatch {
    pub batch: ArrowBatch,
    pub selection: SelectionSet,
}

// ---------------------------------------------------------------------------
// Typed Arrow helpers (zero per-row Key allocation)
// ---------------------------------------------------------------------------

fn column_index(batch: &ArrowBatch, column: &str) -> Result<usize> {
    batch
        .schema()
        .index_of(column)
        .map_err(|_| QueryError::UnknownColumn(column.to_string()))
}

/// Total ordering for non-null `f64` values where NaN maps to `+infinity`
/// (sorts after all finite values, before nulls).
#[inline]
pub(crate) fn cmp_f64_nan_inf(a: f64, b: f64) -> Ordering {
    let x = if a.is_nan() { f64::INFINITY } else { a };
    let y = if b.is_nan() { f64::INFINITY } else { b };
    x.partial_cmp(&y).unwrap_or(Ordering::Equal)
}

fn partition_non_null_and_null(arr: &ArrayRef) -> (Vec<usize>, Vec<usize>) {
    let n = arr.len();
    if arr.null_count() == 0 {
        return ((0..n).collect(), Vec::new());
    }
    let mut non_null = Vec::with_capacity(n - arr.null_count());
    let mut nulls = Vec::with_capacity(arr.null_count());
    for i in 0..n {
        if arr.is_null(i) {
            nulls.push(i);
        } else {
            non_null.push(i);
        }
    }
    (non_null, nulls)
}

/// Stably sort row indices directly on a typed Arrow array without materializing
/// intermediate `Key` buffers or cloning strings. Nulls always sort last.
pub(crate) fn sort_array_indices(arr: &ArrayRef, order: SortOrder) -> Result<Vec<usize>> {
    match arr.data_type() {
        DataType::Float64 => {
            let s = arr
                .as_any()
                .downcast_ref::<Float64Array>()
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            let vals = s.values();
            let (mut idx, nulls) = partition_non_null_and_null(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&a, &b| cmp_f64_nan_inf(vals[a], vals[b])),
                SortOrder::Descending => idx.sort_by(|&a, &b| cmp_f64_nan_inf(vals[b], vals[a])),
            }
            idx.extend_from_slice(&nulls);
            Ok(idx)
        }
        DataType::Int64 => {
            let s = arr
                .as_any()
                .downcast_ref::<Int64Array>()
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            let vals = s.values();
            let (mut idx, nulls) = partition_non_null_and_null(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&a, &b| vals[a].cmp(&vals[b])),
                SortOrder::Descending => idx.sort_by(|&a, &b| vals[b].cmp(&vals[a])),
            }
            idx.extend_from_slice(&nulls);
            Ok(idx)
        }
        DataType::UInt64 => {
            let s = arr
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            let vals = s.values();
            let (mut idx, nulls) = partition_non_null_and_null(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&a, &b| vals[a].cmp(&vals[b])),
                SortOrder::Descending => idx.sort_by(|&a, &b| vals[b].cmp(&vals[a])),
            }
            idx.extend_from_slice(&nulls);
            Ok(idx)
        }
        DataType::Utf8 => {
            let s = arr
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            let (mut idx, nulls) = partition_non_null_and_null(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&a, &b| s.value(a).cmp(s.value(b))),
                SortOrder::Descending => idx.sort_by(|&a, &b| s.value(b).cmp(s.value(a))),
            }
            idx.extend_from_slice(&nulls);
            Ok(idx)
        }
        other => Err(QueryError::UnsupportedType {
            what: "sort/filter",
            dtype: other.clone(),
        }),
    }
}

fn id_column<'a>(batch: &'a ArrowBatch, id_col: &str) -> Result<&'a UInt64Array> {
    let idx = column_index(batch, id_col)?;
    let arr = batch.column(idx);
    if arr.data_type() != &DataType::UInt64 {
        return Err(QueryError::IdColumnNotUInt64(id_col.to_string()));
    }
    let s = arr
        .as_any()
        .downcast_ref::<UInt64Array>()
        .ok_or_else(|| QueryError::IdColumnNotUInt64(id_col.to_string()))?;
    if s.len() != batch.num_rows() {
        return Err(QueryError::IdLengthMismatch {
            column: id_col.to_string(),
            row_count: batch.num_rows(),
        });
    }
    if s.null_count() > 0 {
        for i in 0..s.len() {
            if s.is_null(i) {
                return Err(QueryError::NullId {
                    column: id_col.to_string(),
                    row: i,
                });
            }
        }
    }
    Ok(s)
}

fn take_batch(batch: &ArrowBatch, positions: &[usize]) -> Result<ArrowBatch> {
    let idx_arr = UInt32Array::from_iter_values(positions.iter().map(|&i| i as u32));
    let mut cols = Vec::with_capacity(batch.num_columns());
    for col in batch.columns() {
        cols.push(take(col, &idx_arr, None)?);
    }
    // Keep the original schema; take preserves field metadata.
    Ok(ArrowBatch::try_new(batch.schema(), cols)?)
}

// ---------------------------------------------------------------------------
// Sort
// ---------------------------------------------------------------------------

/// Return the sorted row positions (stable; nulls last) for `batch` by `column`.
pub fn sorted_positions(batch: &ArrowBatch, column: &str, order: SortOrder) -> Result<Vec<usize>> {
    let col_idx = column_index(batch, column)?;
    sort_array_indices(batch.column(col_idx), order)
}

/// Stable-sorted view of `batch`. Returns the new batch plus the ordered RowIds.
pub fn sort_batch(
    batch: &ArrowBatch,
    column: &str,
    order: SortOrder,
    id_col: &str,
) -> Result<SortedBatch> {
    let positions = sorted_positions(batch, column, order)?;
    let ids = id_column(batch, id_col)?;
    let id_vals = ids.values();
    let mut out_order = Vec::with_capacity(positions.len());
    for &p in &positions {
        out_order.push(RowId(id_vals[p]));
    }
    let sorted = take_batch(batch, &positions)?;
    Ok(SortedBatch {
        batch: sorted,
        order: out_order,
    })
}

// ---------------------------------------------------------------------------
// Filter (compiled typed predicates — zero per-row Key/String allocations)
// ---------------------------------------------------------------------------

enum TypedCol<'a> {
    Float64(&'a Float64Array),
    Int64(&'a Int64Array),
    UInt64(&'a UInt64Array),
    Utf8(&'a StringArray),
}

impl<'a> TypedCol<'a> {
    fn from_array(arr: &'a ArrayRef) -> Result<Self> {
        match arr.data_type() {
            DataType::Float64 => arr
                .as_any()
                .downcast_ref::<Float64Array>()
                .map(Self::Float64)
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                }),
            DataType::Int64 => arr
                .as_any()
                .downcast_ref::<Int64Array>()
                .map(Self::Int64)
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                }),
            DataType::UInt64 => arr
                .as_any()
                .downcast_ref::<UInt64Array>()
                .map(Self::UInt64)
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                }),
            DataType::Utf8 => arr
                .as_any()
                .downcast_ref::<StringArray>()
                .map(Self::Utf8)
                .ok_or_else(|| QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                }),
            other => Err(QueryError::UnsupportedType {
                what: "sort/filter",
                dtype: other.clone(),
            }),
        }
    }

    #[inline]
    fn is_null(&self, row: usize) -> bool {
        match self {
            Self::Float64(a) => a.is_null(row),
            Self::Int64(a) => a.is_null(row),
            Self::UInt64(a) => a.is_null(row),
            Self::Utf8(a) => a.is_null(row),
        }
    }
}

enum NumOp {
    Eq(f64),
    Ne(f64),
    Lt(f64),
    Lte(f64),
    Gt(f64),
    Gte(f64),
    InSet(Vec<f64>),
}

enum StrOp<'a> {
    Eq(&'a str),
    Ne(&'a str),
    Lt(&'a str),
    Lte(&'a str),
    Gt(&'a str),
    Gte(&'a str),
    InSet(HashSet<&'a str>),
}

enum CompiledPred<'a> {
    IsNull(TypedCol<'a>),
    NotNull(TypedCol<'a>),
    AlwaysFalse,
    Float64(&'a Float64Array, NumOp),
    Int64(&'a Int64Array, NumOp),
    UInt64(&'a UInt64Array, NumOp),
    Utf8(&'a StringArray, StrOp<'a>),
}

fn scalar_as_f64(v: &ScalarValue) -> Option<f64> {
    match v {
        ScalarValue::Float(f) => Some(*f),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::Text(_) | ScalarValue::Null => None,
    }
}

#[inline]
fn eval_num_op(val: f64, op: &NumOp) -> bool {
    if val.is_nan() {
        return false;
    }
    match op {
        NumOp::Eq(t) => !t.is_nan() && val == *t,
        NumOp::Ne(t) => !t.is_nan() && val != *t,
        NumOp::Lt(t) => val < *t,
        NumOp::Lte(t) => val <= *t,
        NumOp::Gt(t) => val > *t,
        NumOp::Gte(t) => val >= *t,
        NumOp::InSet(set) => set.contains(&val),
    }
}

#[inline]
fn eval_str_op(val: &str, op: &StrOp<'_>) -> bool {
    match op {
        StrOp::Eq(t) => val == *t,
        StrOp::Ne(t) => val != *t,
        StrOp::Lt(t) => val < *t,
        StrOp::Lte(t) => val <= *t,
        StrOp::Gt(t) => val > *t,
        StrOp::Gte(t) => val >= *t,
        StrOp::InSet(set) => set.contains(val),
    }
}

fn compile_predicate<'a>(batch: &'a ArrowBatch, pred: &'a Predicate) -> Result<CompiledPred<'a>> {
    let idx = column_index(batch, pred.column())?;
    let col = TypedCol::from_array(batch.column(idx))?;

    match pred {
        Predicate::NotNull { .. } => Ok(CompiledPred::NotNull(col)),
        Predicate::Eq {
            value: ScalarValue::Null,
            ..
        } => Ok(CompiledPred::IsNull(col)),
        Predicate::Ne {
            value: ScalarValue::Null,
            ..
        } => Ok(CompiledPred::NotNull(col)),
        _ => match col {
            TypedCol::Utf8(arr) => {
                let op = match pred {
                    Predicate::Eq {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Eq(s.as_str()),
                    Predicate::Ne {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Ne(s.as_str()),
                    Predicate::Lt {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Lt(s.as_str()),
                    Predicate::Lte {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Lte(s.as_str()),
                    Predicate::Gt {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Gt(s.as_str()),
                    Predicate::Gte {
                        value: ScalarValue::Text(s),
                        ..
                    } => StrOp::Gte(s.as_str()),
                    Predicate::InSet { values, .. } => {
                        let set: HashSet<&str> = values
                            .iter()
                            .filter_map(|v| match v {
                                ScalarValue::Text(s) => Some(s.as_str()),
                                _ => None,
                            })
                            .collect();
                        if set.is_empty() {
                            return Ok(CompiledPred::AlwaysFalse);
                        }
                        StrOp::InSet(set)
                    }
                    _ => return Ok(CompiledPred::AlwaysFalse),
                };
                Ok(CompiledPred::Utf8(arr, op))
            }
            TypedCol::Float64(arr) => {
                let Some(op) = compile_num_op(pred) else {
                    return Ok(CompiledPred::AlwaysFalse);
                };
                Ok(CompiledPred::Float64(arr, op))
            }
            TypedCol::Int64(arr) => {
                let Some(op) = compile_num_op(pred) else {
                    return Ok(CompiledPred::AlwaysFalse);
                };
                Ok(CompiledPred::Int64(arr, op))
            }
            TypedCol::UInt64(arr) => {
                let Some(op) = compile_num_op(pred) else {
                    return Ok(CompiledPred::AlwaysFalse);
                };
                Ok(CompiledPred::UInt64(arr, op))
            }
        },
    }
}

fn compile_num_op(pred: &Predicate) -> Option<NumOp> {
    match pred {
        Predicate::Eq { value, .. } => scalar_as_f64(value).map(NumOp::Eq),
        Predicate::Ne { value, .. } => scalar_as_f64(value).map(NumOp::Ne),
        Predicate::Lt { value, .. } => scalar_as_f64(value).map(NumOp::Lt),
        Predicate::Lte { value, .. } => scalar_as_f64(value).map(NumOp::Lte),
        Predicate::Gt { value, .. } => scalar_as_f64(value).map(NumOp::Gt),
        Predicate::Gte { value, .. } => scalar_as_f64(value).map(NumOp::Gte),
        Predicate::InSet { values, .. } => {
            let nums: Vec<f64> = values
                .iter()
                .filter_map(scalar_as_f64)
                .filter(|v| !v.is_nan())
                .collect();
            if nums.is_empty() {
                None
            } else {
                Some(NumOp::InSet(nums))
            }
        }
        Predicate::NotNull { .. } => None,
    }
}

impl CompiledPred<'_> {
    #[inline]
    fn matches(&self, row: usize) -> bool {
        match self {
            Self::IsNull(col) => col.is_null(row),
            Self::NotNull(col) => !col.is_null(row),
            Self::AlwaysFalse => false,
            Self::Float64(a, op) => !a.is_null(row) && eval_num_op(a.value(row), op),
            Self::Int64(a, op) => !a.is_null(row) && eval_num_op(a.value(row) as f64, op),
            Self::UInt64(a, op) => !a.is_null(row) && eval_num_op(a.value(row) as f64, op),
            Self::Utf8(a, op) => !a.is_null(row) && eval_str_op(a.value(row), op),
        }
    }
}

/// Filter `batch` by the conjunction of `predicates` (AND). Row order is
/// preserved. Returns the surviving batch and an explicit SelectionSet.
pub fn filter_batch(
    batch: &ArrowBatch,
    predicates: &[Predicate],
    id_col: &str,
) -> Result<FilteredBatch> {
    if predicates.is_empty() {
        // No filter: keep everything, explicit selection of all RowIds.
        let ids = id_column(batch, id_col)?;
        let selection = SelectionSet::from_ids(ids.values().iter().copied().map(RowId));
        return Ok(FilteredBatch {
            batch: batch.clone(),
            selection,
        });
    }

    // Validate and compile predicates up front (fail-fast on unknown columns or types).
    let mut compiled = Vec::with_capacity(predicates.len());
    for pred in predicates {
        compiled.push(compile_predicate(batch, pred)?);
    }

    let ids = id_column(batch, id_col)?;
    let id_vals = ids.values();
    let n = batch.num_rows();
    let mut indices = Vec::new();
    for i in 0..n {
        if compiled.iter().all(|p| p.matches(i)) {
            indices.push(i);
        }
    }

    let selection = SelectionSet::from_ids(indices.iter().map(|&i| RowId(id_vals[i])));
    let filtered = take_batch(batch, &indices)?;
    Ok(FilteredBatch {
        batch: filtered,
        selection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Float64Builder, StringBuilder, UInt64Builder};
    use arrow::datatypes::{DataType, Field, Schema};
    use std::sync::Arc;

    fn schema(with_nulls: bool) -> Schema {
        let numeric_nullable = with_nulls;
        Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("score", DataType::Float64, numeric_nullable),
            Field::new("group", DataType::Utf8, with_nulls),
        ])
    }

    fn make_batch(
        ids: &[u64],
        scores: &[Option<f64>],
        groups: &[Option<&str>],
    ) -> ArrowBatch {
        let mut id = UInt64Builder::new();
        let mut sc = Float64Builder::new();
        let mut gr = StringBuilder::new();
        for (i, (&v, &g)) in scores.iter().zip(groups.iter()).enumerate() {
            id.append_value(ids[i]);
            match v {
                Some(x) => sc.append_value(x),
                None => sc.append_null(),
            }
            match g {
                Some(s) => gr.append_value(s),
                None => gr.append_null(),
            }
        }
        let cols = vec![
            Arc::new(id.finish()) as arrow::array::ArrayRef,
            Arc::new(sc.finish()) as arrow::array::ArrayRef,
            Arc::new(gr.finish()) as arrow::array::ArrayRef,
        ];
        ArrowBatch::try_new(Arc::new(schema(true)), cols).unwrap()
    }

    fn double_null_batch() -> ArrowBatch {
        make_batch(
            &[10, 11, 12, 13],
            &[Some(2.5), None, Some(1.0), Some(2.5)],
            &[Some("a"), Some("b"), Some("a"), None],
        )
    }

    // ---- sort tests -------------------------------------------------------

    #[test]
    fn sort_ascending_stable_with_ties() {
        let b = double_null_batch();
        let res = sort_batch(&b, "score", SortOrder::Ascending, "id").unwrap();
        // Scores: 2.5, null, 1.0, 2.5 -> ascending: 1.0, 2.5(row 10), 2.5(row 13), null(row 11)
        let ids: Vec<u64> = res.order.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![12, 10, 13, 11]);
        // Tie rows keep original relative order (stable)
        assert_eq!(res.batch.num_rows(), 4);
        let sorted_ids = res.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap();
        let extracted: Vec<u64> = (0..4).map(|i| sorted_ids.value(i)).collect();
        assert_eq!(extracted, ids);
    }

    #[test]
    fn sort_descending_stable_with_ties_and_nulls_last() {
        let b = double_null_batch();
        let res = sort_batch(&b, "score", SortOrder::Descending, "id").unwrap();
        // Descending: 2.5(row10), 2.5(row13), 1.0, null -> nulls last
        let ids: Vec<u64> = res.order.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 13, 12, 11]);
    }

    #[test]
    fn sort_stable_on_utf8_column() {
        let b = double_null_batch();
        let res = sort_batch(&b, "group", SortOrder::Ascending, "id").unwrap();
        let ids: Vec<u64> = res.order.iter().map(|r| r.0).collect();
        // groups: a(10), b(11), a(12), null(13) -> a(10), a(12), b(11), null(13)
        assert_eq!(ids, vec![10, 12, 11, 13]);
    }

    #[test]
    fn sort_empty_batch() {
        let b = make_batch(&[], &[], &[]);
        let res = sort_batch(&b, "score", SortOrder::Ascending, "id").unwrap();
        assert_eq!(res.batch.num_rows(), 0);
        assert!(res.order.is_empty());
    }

    #[test]
    fn sort_unknown_column_errors() {
        let b = double_null_batch();
        assert!(matches!(
            sort_batch(&b, "nope", SortOrder::Ascending, "id"),
            Err(QueryError::UnknownColumn(_))
        ));
    }

    // ---- row identity / no renumbering ------------------------------------

    #[test]
    fn sort_preserves_row_ids_and_no_renumbering() {
        let b = make_batch(
            &[7, 3, 9, 1, 5],
            &[Some(4.0), Some(1.0), Some(3.0), Some(1.0), Some(2.0)],
            &[Some("x"), Some("y"), Some("z"), Some("w"), Some("v")],
        );
        let res = sort_batch(&b, "score", SortOrder::Ascending, "id").unwrap();
        let out: Vec<u64> = res.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
        // Identities must be exactly the input set, no renumbering
        let mut before = vec![7u64, 3, 9, 1, 5];
        let mut after = out.clone();
        before.sort_unstable();
        after.sort_unstable();
        assert_eq!(before, after);
        // order vector equals batch ids
        let order: Vec<u64> = res.order.iter().map(|r| r.0).collect();
        assert_eq!(order, out);
    }

    // ---- filter tests -------------------------------------------------------

    #[test]
    fn filter_eq_and_ne() {
        let b = double_null_batch();
        let eq = filter_batch(
            &b,
            &[Predicate::Eq { column: "score".into(), value: ScalarValue::Float(2.5) }],
            "id",
        )
        .unwrap();
        let ids: Vec<u64> = eq.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 13]);

        let ne = filter_batch(
            &b,
            &[Predicate::Ne { column: "score".into(), value: ScalarValue::Float(2.5) }],
            "id",
        )
        .unwrap();
        // null cells never match comparison predicates; 1.0 and row 11 (null)
        // null does NOT match Ne(2.5) per comparison semantics.
        let ids: Vec<u64> = ne.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![12]);
    }

    #[test]
    fn filter_lt_lte_gt_gte() {
        let b = double_null_batch();
        // lt 2.0 -> row 12 (1.0)
        let r = filter_batch(&b, &[Predicate::Lt { column: "score".into(), value: ScalarValue::Float(2.0) }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![12]);
        // lte 1.0 -> row 12
        let r = filter_batch(&b, &[Predicate::Lte { column: "score".into(), value: ScalarValue::Float(1.0) }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![12]);
        // gt 2.0 -> rows 10, 13
        let r = filter_batch(&b, &[Predicate::Gt { column: "score".into(), value: ScalarValue::Float(2.0) }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 13]);
        // gte 2.5 -> rows 10, 13
        let r = filter_batch(&b, &[Predicate::Gte { column: "score".into(), value: ScalarValue::Float(2.5) }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 13]);
    }

    #[test]
    fn filter_in_set_and_not_null() {
        let b = double_null_batch();
        let r = filter_batch(
            &b,
            &[Predicate::InSet {
                column: "score".into(),
                values: vec![ScalarValue::Float(1.0), ScalarValue::Float(2.5)],
            }],
            "id",
        )
        .unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 12, 13]);

        let r = filter_batch(&b, &[Predicate::NotNull { column: "score".into() }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 12, 13]);

        let r = filter_batch(&b, &[Predicate::NotNull { column: "group".into() }], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 11, 12]);
    }

    #[test]
    fn filter_compound_and_preserves_order_and_identity() {
        let b = double_null_batch();
        // compound: score >= 2.0 AND group == "a"
        let r = filter_batch(
            &b,
            &[
                Predicate::Gte { column: "score".into(), value: ScalarValue::Float(2.0) },
                Predicate::Eq { column: "group".into(), value: ScalarValue::Text("a".into()) },
            ],
            "id",
        )
        .unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10]);
        // order preserved (original relative order)
        let extracted: Vec<u64> = r.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values().to_vec();
        assert_eq!(extracted, vec![10]);

        // empty filter set: everything survives, explicit full selection
        let r = filter_batch(&b, &[], "id").unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 11, 12, 13]);
        assert_eq!(r.batch.num_rows(), 4);
    }

    #[test]
    fn filter_null_scalar_eq_and_ne() {
        let b = double_null_batch();
        let r = filter_batch(
            &b,
            &[Predicate::Eq { column: "score".into(), value: ScalarValue::Null }],
            "id",
        )
        .unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![11]);

        let r = filter_batch(
            &b,
            &[Predicate::Ne { column: "score".into(), value: ScalarValue::Null }],
            "id",
        )
        .unwrap();
        let ids: Vec<u64> = r.selection.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![10, 12, 13]);
    }

    #[test]
    fn filter_unknown_column_errors() {
        let b = double_null_batch();
        assert!(matches!(
            filter_batch(
                &b,
                &[Predicate::NotNull { column: "nope".into() }],
                "id",
            ),
            Err(QueryError::UnknownColumn(_))
        ));
    }

    #[test]
    fn null_id_errors() {
        // Build a batch with a null row id by hand.
        let mut id_builder = UInt64Builder::new();
        id_builder.append_value(1);
        id_builder.append_null();
        let mut sc = Float64Builder::new();
        sc.append_value(1.0);
        sc.append_value(2.0);
        let mut gr = StringBuilder::new();
        gr.append_value("a");
        gr.append_value("b");
        let cols: Vec<arrow::array::ArrayRef> = vec![
            Arc::new(id_builder.finish()),
            Arc::new(sc.finish()),
            Arc::new(gr.finish()),
        ];
        let nullable_id_schema = Schema::new(vec![
            Field::new("id", DataType::UInt64, true),
            Field::new("score", DataType::Float64, true),
            Field::new("group", DataType::Utf8, true),
        ]);
        let batch = ArrowBatch::try_new(Arc::new(nullable_id_schema), cols).unwrap();
        assert!(matches!(
            sort_batch(&batch, "score", SortOrder::Ascending, "id"),
            Err(QueryError::NullId { .. })
        ));
    }

    #[test]
    fn sort_and_filter_nan_semantics() {
        let b = make_batch(
            &[1, 2, 3, 4],
            &[Some(2.0), Some(f64::NAN), None, Some(1.0)],
            &[Some("a"), Some("b"), Some("c"), Some("d")],
        );

        // Ascending: 1.0 (id 4), 2.0 (id 1), NaN (id 2), null (id 3)
        let asc = sort_batch(&b, "score", SortOrder::Ascending, "id").unwrap();
        let asc_ids: Vec<u64> = asc.order.iter().map(|r| r.0).collect();
        assert_eq!(asc_ids, vec![4, 1, 2, 3]);

        // Descending: NaN (id 2), 2.0 (id 1), 1.0 (id 4), null (id 3)
        let desc = sort_batch(&b, "score", SortOrder::Descending, "id").unwrap();
        let desc_ids: Vec<u64> = desc.order.iter().map(|r| r.0).collect();
        assert_eq!(desc_ids, vec![2, 1, 4, 3]);

        // NaN never matches comparison predicates (including Ne and InSet),
        // but is non-null for NotNull.
        let ne = filter_batch(
            &b,
            &[Predicate::Ne { column: "score".into(), value: ScalarValue::Float(1.0) }],
            "id",
        )
        .unwrap();
        let ne_ids: Vec<u64> = ne.selection.iter().map(|r| r.0).collect();
        assert_eq!(ne_ids, vec![1]);

        let nn = filter_batch(&b, &[Predicate::NotNull { column: "score".into() }], "id").unwrap();
        let nn_ids: Vec<u64> = nn.selection.iter().map(|r| r.0).collect();
        assert_eq!(nn_ids, vec![1, 2, 4]);
    }

    #[test]
    fn sort_and_filter_int64_uint64_and_utf8_predicates() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::UInt64, false),
            Field::new("n", DataType::Int64, true),
            Field::new("u", DataType::UInt64, true),
            Field::new("g", DataType::Utf8, true),
        ]));
        let ids = UInt64Array::from(vec![100u64, 200, 300, 400]);
        let ns = Int64Array::from(vec![Some(5), None, Some(-2), Some(5)]);
        let us = UInt64Array::from(vec![Some(50u64), Some(10), None, Some(30)]);
        let gs = StringArray::from(vec![Some("beta"), Some("alpha"), None, Some("gamma")]);
        let batch = ArrowBatch::try_new(
            schema,
            vec![Arc::new(ids), Arc::new(ns), Arc::new(us), Arc::new(gs)],
        )
        .unwrap();

        let s_int = sort_batch(&batch, "n", SortOrder::Ascending, "id").unwrap();
        let s_int_ids: Vec<u64> = s_int.order.iter().map(|r| r.0).collect();
        assert_eq!(s_int_ids, vec![300, 100, 400, 200]);

        let s_u64 = sort_batch(&batch, "u", SortOrder::Descending, "id").unwrap();
        let s_u64_ids: Vec<u64> = s_u64.order.iter().map(|r| r.0).collect();
        assert_eq!(s_u64_ids, vec![100, 400, 200, 300]);

        // Cross-type numeric filter: Float scalar against Int64 column.
        let f_int = filter_batch(
            &batch,
            &[Predicate::Gt { column: "n".into(), value: ScalarValue::Float(0.5) }],
            "id",
        )
        .unwrap();
        let f_int_ids: Vec<u64> = f_int.selection.iter().map(|r| r.0).collect();
        assert_eq!(f_int_ids, vec![100, 400]);

        // Utf8 InSet & ordering predicates (zero-clone &str comparisons).
        let f_str = filter_batch(
            &batch,
            &[Predicate::InSet {
                column: "g".into(),
                values: vec![ScalarValue::Text("alpha".into()), ScalarValue::Text("gamma".into())],
            }],
            "id",
        )
        .unwrap();
        let f_str_ids: Vec<u64> = f_str.selection.iter().map(|r| r.0).collect();
        assert_eq!(f_str_ids, vec![200, 400]);

        let f_gt = filter_batch(
            &batch,
            &[Predicate::Gt { column: "g".into(), value: ScalarValue::Text("alpha".into()) }],
            "id",
        )
        .unwrap();
        let f_gt_ids: Vec<u64> = f_gt.selection.iter().map(|r| r.0).collect();
        assert_eq!(f_gt_ids, vec![100, 400]);
    }
}
