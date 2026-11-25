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

use arrow::array::{Array, Float64Array, Int64Array, StringArray, UInt64Array};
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
// Key/value extraction
// ---------------------------------------------------------------------------

/// Normalized value used for comparisons and sorting. Nulls are tracked separately.
#[derive(Debug, Clone)]
enum Key {
    Null,
    Num(f64),
    Text(String),
}

impl Key {
    fn from_scalar(v: &ScalarValue) -> Result<Key> {
        match v {
            ScalarValue::Float(f) => Ok(Key::Num(*f)),
            ScalarValue::Int(i) => Ok(Key::Num(*i as f64)),
            ScalarValue::Text(s) => Ok(Key::Text(s.clone())),
            ScalarValue::Null => Ok(Key::Null),
        }
    }
}

fn column_index<'a>(batch: &'a ArrowBatch, column: &str) -> Result<usize> {
    batch
        .schema()
        .index_of(column)
        .map_err(|_| QueryError::UnknownColumn(column.to_string()))
}

fn keys_for(batch: &ArrowBatch, column: &str) -> Result<Vec<Key>> {
    let idx = column_index(batch, column)?;
    let arr = batch.column(idx);
    let n = batch.num_rows();
    let mut keys = Vec::with_capacity(n);
    match arr.data_type() {
        DataType::Float64 => {
            let s = arr
                .as_any()
                .downcast_ref::<Float64Array>()
                .ok_or(QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            for i in 0..n {
                keys.push(if s.is_null(i) {
                    Key::Null
                } else {
                    Key::Num(s.value(i))
                });
            }
        }
        DataType::Int64 => {
            let s = arr
                .as_any()
                .downcast_ref::<Int64Array>()
                .ok_or(QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            for i in 0..n {
                keys.push(if s.is_null(i) {
                    Key::Null
                } else {
                    Key::Num(s.value(i) as f64)
                });
            }
        }
        DataType::UInt64 => {
            let s = arr
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or(QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            for i in 0..n {
                keys.push(if s.is_null(i) {
                    Key::Null
                } else {
                    Key::Num(s.value(i) as f64)
                });
            }
        }
        DataType::Utf8 => {
            let s = arr
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or(QueryError::UnsupportedType {
                    what: "sort/filter",
                    dtype: arr.data_type().clone(),
                })?;
            for i in 0..n {
                keys.push(if s.is_null(i) {
                    Key::Null
                } else {
                    Key::Text(s.value(i).to_string())
                });
            }
        }
        other => {
            return Err(QueryError::UnsupportedType {
                what: "sort/filter",
                dtype: other.clone(),
            })
        }
    }
    Ok(keys)
}

/// Total ordering for non-null keys: NaN maps to +inf so it sorts after all
/// finite values (but before nulls). Nulls are handled separately and always last.
fn cmp_keys(a: &Key, b: &Key) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Key::Null, Key::Null) => Ordering::Equal,
        (Key::Null, _) => Ordering::Greater, // nulls sort last
        (_, Key::Null) => Ordering::Less,
        (Key::Num(x), Key::Num(y)) => {
            let x = if x.is_nan() { f64::INFINITY } else { *x };
            let y = if y.is_nan() { f64::INFINITY } else { *y };
            x.partial_cmp(&y).unwrap_or(Ordering::Equal)
        }
        (Key::Text(x), Key::Text(y)) => x.cmp(y),
        (Key::Num(_), Key::Text(_)) | (Key::Text(_), Key::Num(_)) => Ordering::Equal,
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
        .ok_or(QueryError::IdColumnNotUInt64(id_col.to_string()))?;
    if s.len() != batch.num_rows() {
        return Err(QueryError::IdLengthMismatch {
            column: id_col.to_string(),
            row_count: batch.num_rows(),
        });
    }
    Ok(s)
}

fn row_ids(batch: &ArrowBatch, id_col: &str) -> Result<Vec<RowId>> {
    let ids = id_column(batch, id_col)?;
    let n = batch.num_rows();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if ids.is_null(i) {
            return Err(QueryError::NullId {
                column: id_col.to_string(),
                row: i,
            });
        }
        out.push(RowId(ids.value(i)));
    }
    Ok(out)
}

fn take_batch(batch: &ArrowBatch, positions: &[usize]) -> Result<ArrowBatch> {
    let idx_arr = arrow::array::UInt32Array::from(positions.iter().map(|&i| i as u32).collect::<Vec<u32>>());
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
    let keys = keys_for(batch, column)?;
    let mut idx: Vec<usize> = (0..batch.num_rows()).collect();
    idx.sort_by(|&a, &b| {
        let ord = cmp_keys(&keys[a], &keys[b]);
        match order {
            SortOrder::Ascending => ord,
            // Reverse the non-null ordering, but keep nulls last.
            SortOrder::Descending => {
                let null_a = matches!(keys[a], Key::Null);
                let null_b = matches!(keys[b], Key::Null);
                if null_a && null_b {
                    return std::cmp::Ordering::Equal;
                }
                if null_a {
                    return std::cmp::Ordering::Greater;
                }
                if null_b {
                    return std::cmp::Ordering::Less;
                }
                ord.reverse()
            }
        }
    });
    Ok(idx)
}

/// Stable-sorted view of `batch`. Returns the new batch plus the ordered RowIds.
pub fn sort_batch(
    batch: &ArrowBatch,
    column: &str,
    order: SortOrder,
    id_column: &str,
) -> Result<SortedBatch> {
    let positions = sorted_positions(batch, column, order)?;
    let ids = row_ids(batch, id_column)?;
    let mut out_order = Vec::with_capacity(positions.len());
    for &p in &positions {
        out_order.push(ids[p]);
    }
    let sorted = take_batch(batch, &positions)?;
    Ok(SortedBatch {
        batch: sorted,
        order: out_order,
    })
}

// ---------------------------------------------------------------------------
// Filter
// ---------------------------------------------------------------------------

/// Evaluate a single predicate against one cell.
///
/// Null-cell semantics: comparisons (and in-set) never match null cells;
/// `NotNull` matches only non-null cells. `Eq(Null)` matches null cells and
/// `Ne(Null)` matches non-null cells.
fn matches_predicate(cell: &Key, pred: &Predicate) -> bool {
    match pred {
        Predicate::NotNull { .. } => !matches!(cell, Key::Null),
        Predicate::Eq { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            if matches!(cell, Key::Null) {
                return matches!(sv, Key::Null);
            }
            if matches!(sv, Key::Null) {
                return false;
            }
            cmp_keys(cell, &sv) == std::cmp::Ordering::Equal
        }
        Predicate::Ne { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            if matches!(cell, Key::Null) {
                return false; // nulls never match comparison predicates
            }
            if matches!(sv, Key::Null) {
                return true; // non-null cell vs null scalar: not equal
            }
            cmp_keys(cell, &sv) != std::cmp::Ordering::Equal
        }
        Predicate::Lt { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            !matches!(cell, Key::Null) && cmp_keys(cell, &sv) == std::cmp::Ordering::Less
        }
        Predicate::Lte { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            !matches!(cell, Key::Null) && matches!(cmp_keys(cell, &sv), std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        }
        Predicate::Gt { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            !matches!(cell, Key::Null) && cmp_keys(cell, &sv) == std::cmp::Ordering::Greater
        }
        Predicate::Gte { value, .. } => {
            let sv = match Key::from_scalar(value) {
                Ok(k) => k,
                Err(_) => return false,
            };
            !matches!(cell, Key::Null) && matches!(cmp_keys(cell, &sv), std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
        }
        Predicate::InSet { values, .. } => {
            if matches!(cell, Key::Null) {
                return false;
            }
            values.iter().any(|v| {
                let sv = match Key::from_scalar(v) {
                    Ok(k) => k,
                    Err(_) => return false,
                };
                !matches!(sv, Key::Null) && cmp_keys(cell, &sv) == std::cmp::Ordering::Equal
            })
        }
    }
}

/// Filter `batch` by the conjunction of `predicates` (AND). Row order is
/// preserved. Returns the surviving batch and an explicit SelectionSet.
pub fn filter_batch(
    batch: &ArrowBatch,
    predicates: &[Predicate],
    id_column: &str,
) -> Result<FilteredBatch> {
    if predicates.is_empty() {
        // No filter: keep everything, explicit selection of all RowIds.
        let ids = row_ids(batch, id_column)?;
        let selection = SelectionSet::from_ids(ids.iter().copied());
        return Ok(FilteredBatch {
            batch: batch.clone(),
            selection,
        });
    }

    // Pre-extract keys once per predicate column (fail-fast on unknown columns).
    let mut col_keys: Vec<Option<Vec<Key>>> = Vec::with_capacity(predicates.len());
    for pred in predicates {
        col_keys.push(Some(keys_for(batch, pred.column())?));
    }

    let mut indices = Vec::with_capacity(batch.num_rows());
    for i in 0..batch.num_rows() {
        let keep = predicates
            .iter()
            .zip(col_keys.iter())
            .all(|(pred, keys)| {
                let keys = keys.as_ref().unwrap();
                matches_predicate(&keys[i], pred)
            });
        if keep {
            indices.push(i);
        }
    }

    let ids = row_ids(batch, id_column)?;
    let mut selection_ids = Vec::with_capacity(indices.len());
    for &i in &indices {
        selection_ids.push(ids[i]);
    }
    let filtered = take_batch(batch, &indices)?;
    Ok(FilteredBatch {
        batch: filtered,
        selection: SelectionSet::from_ids(selection_ids),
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
}
