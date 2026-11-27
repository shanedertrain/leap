//! Zero-copy columnar table backed directly by Arrow arrays (GPL-3.0-or-later).
//!
//! [`ColumnarTable`] holds visible dataset columns as Arrow [`ArrayRef`]s with
//! stable `u64` row identities and an O(1) sparse cell-edit overlay so edits
//! never clone multi-million-row column buffers.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, BooleanArray, Float16Array, Float32Array, Float64Array, Float64Builder,
    Int8Array, Int16Array, Int32Array, Int64Array, Int64Builder, LargeStringArray, StringArray,
    StringBuilder, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;

use leap_core::{CellValue, ColumnMeta, LeapError, ModelingType, Units};

use crate::io::{ImportOutcome, ROW_ID_COLUMN};
use crate::query::{SortOrder, cmp_f64_nan_inf, sort_array_indices};

/// Secondary stable ID column name stripped alongside `row_id`.
const STABLE_ID_COLUMN: &str = "id";

/// Borrowed or materialized view of a numeric column's `f64` values.
#[derive(Debug, Clone)]
pub enum NumericColumnRef<'a> {
    /// Zero-copy slice directly into an unedited, null-free Arrow `Float64Array`.
    Float64Slice(&'a [f64]),
    /// Owned `f64` buffer materialized from another numeric type or edited column.
    Owned(Vec<f64>),
}

impl<'a> NumericColumnRef<'a> {
    /// View the numeric values as a contiguous `&[f64]` slice.
    #[must_use]
    pub fn as_slice(&self) -> &[f64] {
        match self {
            Self::Float64Slice(slice) => slice,
            Self::Owned(vec) => vec.as_slice(),
        }
    }
}

impl AsRef<[f64]> for NumericColumnRef<'_> {
    fn as_ref(&self) -> &[f64] {
        self.as_slice()
    }
}

/// Zero-copy columnar table with sparse cell-edit overlay and cheap `Clone`.
#[derive(Debug, Clone)]
pub struct ColumnarTable {
    columns: Vec<ColumnMeta>,
    arrays: Vec<ArrayRef>,
    ids: Arc<Vec<u64>>,
    edits: BTreeMap<(usize, usize), CellValue>,
    edited_cols: BTreeSet<usize>,
    n_rows: usize,
}

impl Default for ColumnarTable {
    fn default() -> Self {
        Self::empty()
    }
}

impl ColumnarTable {
    /// Construct an empty table with zero columns and zero rows.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            columns: Vec::new(),
            arrays: Vec::new(),
            ids: Arc::new(Vec::new()),
            edits: BTreeMap::new(),
            edited_cols: BTreeSet::new(),
            n_rows: 0,
        }
    }

    /// Build a [`ColumnarTable`] directly from an [`ImportOutcome`] without
    /// cloning visible column buffers.
    ///
    /// Extracts `row_id` (or `id` if `row_id` is absent) into `ids` and strips
    /// both `row_id` and `id` from visible columns.
    ///
    /// # Errors
    /// Returns [`LeapError::Schema`] if the ID column has an unsupported type
    /// or contains nulls/negative values.
    pub fn from_import_outcome(outcome: ImportOutcome) -> Result<Self, LeapError> {
        let batch = outcome.batch;
        let schema = batch.schema();
        let n_rows = batch.num_rows();

        let id_col_idx = schema
            .fields()
            .iter()
            .position(|f| f.name() == ROW_ID_COLUMN)
            .or_else(|| {
                schema
                    .fields()
                    .iter()
                    .position(|f| f.name() == STABLE_ID_COLUMN)
            });

        let ids = match id_col_idx {
            Some(idx) => extract_ids_from_array(batch.column(idx), schema.field(idx).name())?,
            None => (0..n_rows as u64).collect(),
        };

        let mut columns = Vec::with_capacity(batch.num_columns());
        let mut arrays = Vec::with_capacity(batch.num_columns());

        for (i, field) in schema.fields().iter().enumerate() {
            let name = field.name();
            if name == ROW_ID_COLUMN || name == STABLE_ID_COLUMN {
                continue;
            }
            let meta = outcome
                .columns
                .get(i)
                .filter(|c| c.name == *name)
                .cloned()
                .or_else(|| outcome.columns.iter().find(|c| c.name == *name).cloned())
                .unwrap_or_else(|| ColumnMeta {
                    name: name.clone(),
                    modeling_type: modeling_type_from_arrow(field.data_type()),
                    units: Units::none(),
                    nullable: field.is_nullable(),
                });
            columns.push(meta);
            arrays.push(batch.column(i).clone());
        }

        Ok(Self {
            columns,
            arrays,
            ids: Arc::new(ids),
            edits: BTreeMap::new(),
            edited_cols: BTreeSet::new(),
            n_rows,
        })
    }

    /// Build a [`ColumnarTable`] from materialized row-major [`CellValue`] rows.
    ///
    /// Intended for small tables, generated designs, demos, and tests.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `ids.len() != rows.len()` or any
    /// row's cell count disagrees with `columns.len()`.
    pub fn from_rows(
        columns: Vec<ColumnMeta>,
        rows: &[Vec<CellValue>],
        ids: Vec<u64>,
    ) -> Result<Self, LeapError> {
        let n_rows = rows.len();
        let n_cols = columns.len();
        if ids.len() != n_rows {
            return Err(LeapError::InvalidInput(format!(
                "ids length {} does not match row count {}",
                ids.len(),
                n_rows
            )));
        }
        for (r, row) in rows.iter().enumerate() {
            if row.len() != n_cols {
                return Err(LeapError::InvalidInput(format!(
                    "row {r} has {} cells, expected {n_cols}",
                    row.len()
                )));
            }
        }

        let mut arrays = Vec::with_capacity(n_cols);
        for (c, meta) in columns.iter().enumerate() {
            let mut has_float = false;
            let mut has_int = false;
            let mut has_text = false;
            for row in rows {
                match &row[c] {
                    CellValue::Float(_) => has_float = true,
                    CellValue::Int(_) => has_int = true,
                    CellValue::Text(_) => has_text = true,
                    CellValue::Null => {}
                }
            }

            let arr: ArrayRef = if has_text {
                let mut builder = StringBuilder::with_capacity(n_rows, n_rows * 8);
                for row in rows {
                    match &row[c] {
                        CellValue::Text(s) => builder.append_value(s),
                        CellValue::Float(v) => builder.append_value(format!("{v}")),
                        CellValue::Int(v) => builder.append_value(format!("{v}")),
                        CellValue::Null => builder.append_null(),
                    }
                }
                Arc::new(builder.finish())
            } else if has_float {
                let mut builder = Float64Builder::with_capacity(n_rows);
                for row in rows {
                    match &row[c] {
                        CellValue::Float(v) => builder.append_value(*v),
                        CellValue::Int(v) => builder.append_value(*v as f64),
                        CellValue::Null | CellValue::Text(_) => builder.append_null(),
                    }
                }
                Arc::new(builder.finish())
            } else if has_int {
                let mut builder = Int64Builder::with_capacity(n_rows);
                for row in rows {
                    match &row[c] {
                        CellValue::Int(v) => builder.append_value(*v),
                        CellValue::Null | CellValue::Float(_) | CellValue::Text(_) => {
                            builder.append_null();
                        }
                    }
                }
                Arc::new(builder.finish())
            } else {
                // All null or empty table: pick a sensible Arrow storage type from modeling type.
                match meta.modeling_type {
                    ModelingType::Continuous => {
                        let mut b = Float64Builder::with_capacity(n_rows);
                        b.append_nulls(n_rows);
                        Arc::new(b.finish())
                    }
                    ModelingType::Ordinal => {
                        let mut b = Int64Builder::with_capacity(n_rows);
                        b.append_nulls(n_rows);
                        Arc::new(b.finish())
                    }
                    ModelingType::Nominal => {
                        let mut b = StringBuilder::with_capacity(n_rows, 0);
                        for _ in 0..n_rows {
                            b.append_null();
                        }
                        Arc::new(b.finish())
                    }
                }
            };
            arrays.push(arr);
        }

        Ok(Self {
            columns,
            arrays,
            ids: Arc::new(ids),
            edits: BTreeMap::new(),
            edited_cols: BTreeSet::new(),
            n_rows,
        })
    }

    /// Number of rows in the table.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.n_rows
    }

    /// Number of visible columns in the table.
    #[must_use]
    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// Slice of visible column metadata.
    #[must_use]
    pub fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    /// Mutable slice of visible column metadata.
    pub fn columns_mut(&mut self) -> &mut [ColumnMeta] {
        &mut self.columns
    }

    /// Slice of stable row IDs (length equals `row_count()`).
    #[must_use]
    pub fn ids(&self) -> &[u64] {
        &self.ids
    }

    /// Find the visible column index matching `name`.
    #[must_use]
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    /// Read a single cell as a [`CellValue`] in O(1).
    ///
    /// Returns [`CellValue::Null`] when out of bounds or null.
    #[must_use]
    pub fn cell(&self, row: usize, col: usize) -> CellValue {
        if row >= self.n_rows || col >= self.arrays.len() {
            return CellValue::Null;
        }
        if self.edited_cols.contains(&col)
            && let Some(edited) = self.edits.get(&(row, col))
        {
            return edited.clone();
        }
        array_cell_value(&self.arrays[col], row)
    }

    /// Read a numeric cell as `Option<f64>` in O(1), checking sparse edits only
    /// when `col` has been edited.
    #[must_use]
    pub fn cell_f64(&self, row: usize, col: usize) -> Option<f64> {
        if row >= self.n_rows || col >= self.arrays.len() {
            return None;
        }
        if self.edited_cols.contains(&col)
            && let Some(edited) = self.edits.get(&(row, col))
        {
            return match edited {
                CellValue::Float(v) => Some(*v),
                CellValue::Int(v) => Some(*v as f64),
                CellValue::Text(_) | CellValue::Null => None,
            };
        }
        array_cell_f64(&self.arrays[col], row)
    }

    /// Read a cell as text (`Option<String>`) for categorical, color, or wrap roles.
    #[must_use]
    pub fn cell_text(&self, row: usize, col: usize) -> Option<String> {
        if row >= self.n_rows || col >= self.arrays.len() {
            return None;
        }
        if self.edited_cols.contains(&col)
            && let Some(edited) = self.edits.get(&(row, col))
        {
            return match edited {
                CellValue::Text(s) => Some(s.clone()),
                CellValue::Int(v) => Some(v.to_string()),
                CellValue::Float(v) => Some(format!("{v}")),
                CellValue::Null => None,
            };
        }
        array_cell_text(&self.arrays[col], row)
    }

    /// Formatted display string for UI cells.
    #[must_use]
    pub fn cell_display(&self, row: usize, col: usize) -> String {
        if row >= self.n_rows || col >= self.arrays.len() {
            return "<out of range>".to_string();
        }
        match self.cell(row, col) {
            CellValue::Float(v) => format!("{v:.4}"),
            CellValue::Int(v) => format!("{v}"),
            CellValue::Text(s) => s,
            CellValue::Null => "<null>".to_string(),
        }
    }

    /// Unformatted raw string form used to seed cell editors.
    #[must_use]
    pub fn cell_raw(&self, row: usize, col: usize) -> String {
        if row >= self.n_rows || col >= self.arrays.len() {
            return String::new();
        }
        match self.cell(row, col) {
            CellValue::Float(v) => format!("{v}"),
            CellValue::Int(v) => format!("{v}"),
            CellValue::Text(s) => s,
            CellValue::Null => String::new(),
        }
    }

    /// Record a sparse cell edit in O(log |edits|), returning the previous cell
    /// value for delta undo.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `row` or `col` is out of bounds,
    /// or if `value` is `CellValue::Float(NaN)`.
    pub fn set_cell(
        &mut self,
        row: usize,
        col: usize,
        value: CellValue,
    ) -> Result<CellValue, LeapError> {
        if row >= self.n_rows {
            return Err(LeapError::InvalidInput(format!(
                "row {row} out of range (len {})",
                self.n_rows
            )));
        }
        if col >= self.arrays.len() {
            return Err(LeapError::InvalidInput(format!(
                "column {col} out of range (len {})",
                self.arrays.len()
            )));
        }
        if let CellValue::Float(v) = value
            && v.is_nan()
        {
            return Err(LeapError::InvalidInput(
                "NaN is not permitted in CellValue::Float; use CellValue::Null".to_string(),
            ));
        }
        let previous = self.cell(row, col);
        self.edits.insert((row, col), value);
        self.edited_cols.insert(col);
        Ok(previous)
    }

    /// Replace metadata for column `col`, returning the previous metadata if `col` exists.
    pub fn set_column_meta(&mut self, col: usize, meta: ColumnMeta) -> Option<ColumnMeta> {
        let slot = self.columns.get_mut(col)?;
        Some(std::mem::replace(slot, meta))
    }

    /// Append a new `Float64` column of length `row_count()`.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `values.len() != self.row_count()`.
    pub fn add_numeric_column(
        &mut self,
        meta: ColumnMeta,
        values: Vec<Option<f64>>,
    ) -> Result<(), LeapError> {
        if values.len() != self.n_rows {
            return Err(LeapError::InvalidInput(format!(
                "column {:?} length {} does not match table row count {}",
                meta.name,
                values.len(),
                self.n_rows
            )));
        }
        let arr: Float64Array = if values.iter().all(Option::is_some) {
            Float64Array::from_iter_values(values.into_iter().map(|v| v.expect("checked Some")))
        } else {
            Float64Array::from(values)
        };
        self.columns.push(meta);
        self.arrays.push(Arc::new(arr) as ArrayRef);
        Ok(())
    }

    /// Remove and return the last visible column, cleaning up any sparse edits in it.
    pub fn remove_last_column(&mut self) -> Option<ColumnMeta> {
        let col_idx = self.columns.len().checked_sub(1)?;
        let meta = self.columns.pop()?;
        self.arrays.pop();
        if self.edited_cols.remove(&col_idx) {
            self.edits.retain(|&(_, c), _| c != col_idx);
        }
        Some(meta)
    }

    // -----------------------------------------------------------------------
    // Zero-copy & fast bulk numeric access
    // -----------------------------------------------------------------------

    /// Borrow an unedited, null-free `Float64Array` column as a zero-copy `&[f64]` slice.
    #[must_use]
    pub fn f64_slice_if_dense(&self, col: usize) -> Option<&[f64]> {
        if col >= self.arrays.len() || self.edited_cols.contains(&col) {
            return None;
        }
        let arr = self.arrays[col].as_any().downcast_ref::<Float64Array>()?;
        if arr.null_count() == 0 {
            Some(arr.values().as_ref())
        } else {
            None
        }
    }

    /// Borrow an unedited, null-free `Int64Array` column as `&[i64]`.
    fn i64_slice_if_dense(&self, col: usize) -> Option<&[i64]> {
        if col >= self.arrays.len() || self.edited_cols.contains(&col) {
            return None;
        }
        let arr = self.arrays[col].as_any().downcast_ref::<Int64Array>()?;
        if arr.null_count() == 0 {
            Some(arr.values().as_ref())
        } else {
            None
        }
    }

    /// Visit every non-hidden row where both `x_col` and `y_col` are finite numbers.
    ///
    /// Specializes dense `Float64Array` and `Int64Array` column pairs to tight
    /// slice loops with zero per-row enum allocation.
    pub fn for_each_finite_xy(
        &self,
        x_col: usize,
        y_col: usize,
        hidden_words: Option<&[u64]>,
        mut f: impl FnMut(usize, f64, f64),
    ) {
        if x_col >= self.arrays.len() || y_col >= self.arrays.len() || self.n_rows == 0 {
            return;
        }

        let x_f64 = self.f64_slice_if_dense(x_col);
        let y_f64 = self.f64_slice_if_dense(y_col);

        if let (Some(xs), Some(ys)) = (x_f64, y_f64) {
            match hidden_words {
                None => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if x.is_finite() && y.is_finite() {
                            f(i, x, y);
                        }
                    }
                }
                Some(hw) => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if !is_word_bit_set(hw, i) && x.is_finite() && y.is_finite() {
                            f(i, x, y);
                        }
                    }
                }
            }
            return;
        }

        let x_i64 = self.i64_slice_if_dense(x_col);
        let y_i64 = self.i64_slice_if_dense(y_col);

        match (x_f64, x_i64, y_f64, y_i64) {
            (_, Some(xs), _, Some(ys)) => match hidden_words {
                None => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        f(i, x as f64, y as f64);
                    }
                }
                Some(hw) => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if !is_word_bit_set(hw, i) {
                            f(i, x as f64, y as f64);
                        }
                    }
                }
            },
            (Some(xs), _, _, Some(ys)) => match hidden_words {
                None => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if x.is_finite() {
                            f(i, x, y as f64);
                        }
                    }
                }
                Some(hw) => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if !is_word_bit_set(hw, i) && x.is_finite() {
                            f(i, x, y as f64);
                        }
                    }
                }
            },
            (_, Some(xs), Some(ys), _) => match hidden_words {
                None => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if y.is_finite() {
                            f(i, x as f64, y);
                        }
                    }
                }
                Some(hw) => {
                    for (i, (&x, &y)) in xs.iter().zip(ys.iter()).enumerate() {
                        if !is_word_bit_set(hw, i) && y.is_finite() {
                            f(i, x as f64, y);
                        }
                    }
                }
            },
            _ => {
                for i in 0..self.n_rows {
                    if let Some(hw) = hidden_words
                        && is_word_bit_set(hw, i)
                    {
                        continue;
                    }
                    if let (Some(x), Some(y)) = (self.cell_f64(i, x_col), self.cell_f64(i, y_col))
                        && x.is_finite()
                        && y.is_finite()
                    {
                        f(i, x, y);
                    }
                }
            }
        }
    }

    /// Extract finite `f64` values from `col` at the specified row `indices`.
    #[must_use]
    pub fn extract_f64_column(&self, col: usize, indices: &[usize]) -> Vec<f64> {
        if col >= self.arrays.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(indices.len());
        if let Some(slice) = self.f64_slice_if_dense(col) {
            for &idx in indices {
                if let Some(&v) = slice.get(idx)
                    && v.is_finite()
                {
                    out.push(v);
                }
            }
            return out;
        }
        if let Some(slice) = self.i64_slice_if_dense(col) {
            for &idx in indices {
                if let Some(&v) = slice.get(idx) {
                    out.push(v as f64);
                }
            }
            return out;
        }
        for &idx in indices {
            if let Some(v) = self.cell_f64(idx, col)
                && v.is_finite()
            {
                out.push(v);
            }
        }
        out
    }

    /// Extract paired finite `(x, y)` vectors across all rows.
    #[must_use]
    pub fn extract_f64_pair_all(&self, x_col: usize, y_col: usize) -> (Vec<f64>, Vec<f64>) {
        if x_col >= self.arrays.len() || y_col >= self.arrays.len() {
            return (Vec::new(), Vec::new());
        }
        let mut xs = Vec::with_capacity(self.n_rows);
        let mut ys = Vec::with_capacity(self.n_rows);
        self.for_each_finite_xy(x_col, y_col, None, |_, x, y| {
            xs.push(x);
            ys.push(y);
        });
        (xs, ys)
    }

    // -----------------------------------------------------------------------
    // Fast typed sort & numeric filter
    // -----------------------------------------------------------------------

    /// Return row indices stably sorted by column `col` (nulls always last).
    #[must_use]
    pub fn sorted_row_indices(&self, col: usize, order: SortOrder) -> Vec<usize> {
        if col >= self.arrays.len() || self.n_rows == 0 {
            return (0..self.n_rows).collect();
        }
        if !self.edited_cols.contains(&col) {
            if let Ok(indices) = sort_array_indices(&self.arrays[col], order) {
                return indices;
            }
            // Handle additional Arrow types not covered by `query::sort_array_indices`.
            if let Some(indices) = sort_extra_arrow_types(&self.arrays[col], order) {
                return indices;
            }
        }

        // Edited column or uncommon Arrow type: partition nulls last and sort non-nulls stably.
        let mut non_null = Vec::with_capacity(self.n_rows);
        let mut nulls = Vec::new();
        for i in 0..self.n_rows {
            if matches!(self.cell(i, col), CellValue::Null) {
                nulls.push(i);
            } else {
                non_null.push(i);
            }
        }
        non_null.sort_by(|&a, &b| {
            let ord = cmp_cell_values(&self.cell(a, col), &self.cell(b, col));
            match order {
                SortOrder::Ascending => ord,
                SortOrder::Descending => ord.reverse(),
            }
        });
        non_null.extend_from_slice(&nulls);
        non_null
    }

    /// Return row indices in original order whose numeric value in `col` is
    /// non-null, non-NaN, and satisfies `pred`.
    #[must_use]
    pub fn filter_row_indices_numeric(&self, col: usize, pred: impl Fn(f64) -> bool) -> Vec<usize> {
        if col >= self.arrays.len() || self.n_rows == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.edited_cols.contains(&col) {
            let arr = &self.arrays[col];
            match arr.data_type() {
                DataType::Float64 => {
                    let a = arr.as_any().downcast_ref::<Float64Array>().expect("float64");
                    if a.null_count() == 0 {
                        for (i, &v) in a.values().iter().enumerate() {
                            if !v.is_nan() && pred(v) {
                                out.push(i);
                            }
                        }
                    } else {
                        for i in 0..self.n_rows {
                            if !a.is_null(i) {
                                let v = a.value(i);
                                if !v.is_nan() && pred(v) {
                                    out.push(i);
                                }
                            }
                        }
                    }
                    return out;
                }
                DataType::Int64 => {
                    let a = arr.as_any().downcast_ref::<Int64Array>().expect("int64");
                    if a.null_count() == 0 {
                        for (i, &v) in a.values().iter().enumerate() {
                            if pred(v as f64) {
                                out.push(i);
                            }
                        }
                    } else {
                        for i in 0..self.n_rows {
                            if !a.is_null(i) && pred(a.value(i) as f64) {
                                out.push(i);
                            }
                        }
                    }
                    return out;
                }
                DataType::UInt64 => {
                    let a = arr.as_any().downcast_ref::<UInt64Array>().expect("uint64");
                    if a.null_count() == 0 {
                        for (i, &v) in a.values().iter().enumerate() {
                            if pred(v as f64) {
                                out.push(i);
                            }
                        }
                    } else {
                        for i in 0..self.n_rows {
                            if !a.is_null(i) && pred(a.value(i) as f64) {
                                out.push(i);
                            }
                        }
                    }
                    return out;
                }
                _ => {}
            }
        }

        for row in 0..self.n_rows {
            if let Some(v) = self.cell_f64(row, col)
                && !v.is_nan()
                && pred(v)
            {
                out.push(row);
            }
        }
        out
    }

    // -----------------------------------------------------------------------
    // Materialization & memory inspection
    // -----------------------------------------------------------------------

    /// Materialize row-major [`CellValue`] rows (for small tables and tests).
    #[must_use]
    pub fn to_rows(&self) -> Vec<Vec<CellValue>> {
        let mut rows = Vec::with_capacity(self.n_rows);
        for r in 0..self.n_rows {
            let mut row = Vec::with_capacity(self.columns.len());
            for c in 0..self.columns.len() {
                row.push(self.cell(r, c));
            }
            rows.push(row);
        }
        rows
    }

    /// Materialize an Arrow [`RecordBatch`] containing all visible columns
    /// (with sparse edits applied) plus a non-null `UInt64` ID column named
    /// `id_col_name`.
    ///
    /// Unedited columns are zero-copy shared via `Arc::clone`.
    ///
    /// # Errors
    /// Returns [`LeapError::Schema`] if Arrow batch construction fails.
    pub fn to_record_batch(&self, id_col_name: &str) -> Result<RecordBatch, LeapError> {
        let mut fields: Vec<Arc<Field>> = Vec::with_capacity(self.columns.len() + 1);
        let mut cols: Vec<ArrayRef> = Vec::with_capacity(self.columns.len() + 1);

        for (c, meta) in self.columns.iter().enumerate() {
            let arr = if self.edited_cols.contains(&c) {
                self.materialize_edited_column(c)
            } else {
                self.arrays[c].clone()
            };
            let nullable = meta.nullable || arr.null_count() > 0;
            fields.push(Arc::new(Field::new(
                &meta.name,
                arr.data_type().clone(),
                nullable,
            )));
            cols.push(arr);
        }

        let id_arr = Arc::new(UInt64Array::from_iter_values(self.ids.iter().copied())) as ArrayRef;
        fields.push(Arc::new(Field::new(id_col_name, DataType::UInt64, false)));
        cols.push(id_arr);

        let schema = Arc::new(Schema::new(fields));
        RecordBatch::try_new(schema, cols)
            .map_err(|e| LeapError::Schema(format!("failed to materialize RecordBatch: {e}")))
    }

    /// Estimated heap memory consumption in bytes (Arrow buffers + IDs + edits).
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> usize {
        let arrow_bytes: usize = self
            .arrays
            .iter()
            .map(|a| a.get_array_memory_size())
            .sum();
        let ids_bytes = self.ids.capacity() * size_of::<u64>();
        let edits_bytes: usize = self
            .edits
            .values()
            .map(|v| {
                let extra = match v {
                    CellValue::Text(s) => s.capacity(),
                    _ => 0,
                };
                size_of::<((usize, usize), CellValue)>() + 16 + extra
            })
            .sum();
        let meta_bytes: usize = self
            .columns
            .iter()
            .map(|c| {
                size_of::<ColumnMeta>()
                    + c.name.capacity()
                    + c.units.0.as_ref().map_or(0, String::capacity)
            })
            .sum();
        arrow_bytes + ids_bytes + edits_bytes + meta_bytes
    }

    fn materialize_edited_column(&self, col: usize) -> ArrayRef {
        let base_dt = self.arrays[col].data_type();
        let mut any_text = false;
        let mut any_float = false;
        for (&(_, c), val) in &self.edits {
            if c == col {
                match val {
                    CellValue::Text(_) => any_text = true,
                    CellValue::Float(_) => any_float = true,
                    CellValue::Int(_) | CellValue::Null => {}
                }
            }
        }

        let target_is_utf8 = any_text
            || matches!(
                base_dt,
                DataType::Utf8 | DataType::LargeUtf8 | DataType::Boolean
            );

        if target_is_utf8 {
            let mut builder = StringBuilder::with_capacity(self.n_rows, self.n_rows * 8);
            for row in 0..self.n_rows {
                match self.cell_text(row, col) {
                    Some(s) => builder.append_value(s),
                    None => builder.append_null(),
                }
            }
            return Arc::new(builder.finish());
        }

        let target_is_i64 = !any_float
            && matches!(
                base_dt,
                DataType::Int8
                    | DataType::Int16
                    | DataType::Int32
                    | DataType::Int64
                    | DataType::UInt8
                    | DataType::UInt16
                    | DataType::UInt32
            );

        if target_is_i64 {
            let mut builder = Int64Builder::with_capacity(self.n_rows);
            for row in 0..self.n_rows {
                match self.cell(row, col) {
                    CellValue::Int(v) => builder.append_value(v),
                    CellValue::Float(v) => builder.append_value(v as i64),
                    CellValue::Null | CellValue::Text(_) => builder.append_null(),
                }
            }
            return Arc::new(builder.finish());
        }

        let mut builder = Float64Builder::with_capacity(self.n_rows);
        for row in 0..self.n_rows {
            match self.cell_f64(row, col) {
                Some(v) => builder.append_value(v),
                None => builder.append_null(),
            }
        }
        Arc::new(builder.finish())
    }
}

// ---------------------------------------------------------------------------
// Internal Arrow helpers
// ---------------------------------------------------------------------------

#[inline]
fn is_word_bit_set(words: &[u64], idx: usize) -> bool {
    let w = idx >> 6;
    w < words.len() && ((words[w] >> (idx & 63)) & 1) != 0
}

fn extract_ids_from_array(arr: &ArrayRef, col_name: &str) -> Result<Vec<u64>, LeapError> {
    if arr.null_count() > 0 {
        return Err(LeapError::Schema(format!(
            "ID column '{col_name}' contains null values"
        )));
    }
    match arr.data_type() {
        DataType::UInt64 => {
            let a = arr.as_any().downcast_ref::<UInt64Array>().expect("uint64");
            Ok(a.values().to_vec())
        }
        DataType::Int64 => {
            let a = arr.as_any().downcast_ref::<Int64Array>().expect("int64");
            let mut ids = Vec::with_capacity(a.len());
            for &v in a.values().iter() {
                if v < 0 {
                    return Err(LeapError::Schema(format!(
                        "ID column '{col_name}' contains negative value {v}"
                    )));
                }
                ids.push(v as u64);
            }
            Ok(ids)
        }
        other => Err(LeapError::Schema(format!(
            "ID column '{col_name}' must be UInt64 or Int64, found {other:?}"
        ))),
    }
}

fn modeling_type_from_arrow(dt: &DataType) -> ModelingType {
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

fn array_cell_value(arr: &ArrayRef, row: usize) -> CellValue {
    if arr.is_null(row) {
        return CellValue::Null;
    }
    match arr.data_type() {
        DataType::Float64 => {
            let v = arr
                .as_any()
                .downcast_ref::<Float64Array>()
                .expect("float64")
                .value(row);
            if v.is_nan() {
                CellValue::Null
            } else {
                CellValue::Float(v)
            }
        }
        DataType::Float32 => {
            let v = arr
                .as_any()
                .downcast_ref::<Float32Array>()
                .expect("float32")
                .value(row) as f64;
            if v.is_nan() {
                CellValue::Null
            } else {
                CellValue::Float(v)
            }
        }
        DataType::Float16 => {
            let v = f64::from(
                arr.as_any()
                    .downcast_ref::<Float16Array>()
                    .expect("float16")
                    .value(row),
            );
            if v.is_nan() {
                CellValue::Null
            } else {
                CellValue::Float(v)
            }
        }
        DataType::Int64 => CellValue::Int(
            arr.as_any()
                .downcast_ref::<Int64Array>()
                .expect("int64")
                .value(row),
        ),
        DataType::Int32 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<Int32Array>()
                .expect("int32")
                .value(row),
        )),
        DataType::Int16 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<Int16Array>()
                .expect("int16")
                .value(row),
        )),
        DataType::Int8 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<Int8Array>()
                .expect("int8")
                .value(row),
        )),
        DataType::UInt64 => {
            let v = arr
                .as_any()
                .downcast_ref::<UInt64Array>()
                .expect("uint64")
                .value(row);
            i64::try_from(v)
                .map(CellValue::Int)
                .unwrap_or_else(|_| CellValue::Float(v as f64))
        }
        DataType::UInt32 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<UInt32Array>()
                .expect("uint32")
                .value(row),
        )),
        DataType::UInt16 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<UInt16Array>()
                .expect("uint16")
                .value(row),
        )),
        DataType::UInt8 => CellValue::Int(i64::from(
            arr.as_any()
                .downcast_ref::<UInt8Array>()
                .expect("uint8")
                .value(row),
        )),
        DataType::Boolean => {
            let b = arr
                .as_any()
                .downcast_ref::<BooleanArray>()
                .expect("boolean")
                .value(row);
            CellValue::Text(if b { "true" } else { "false" }.to_string())
        }
        DataType::Utf8 => CellValue::Text(
            arr.as_any()
                .downcast_ref::<StringArray>()
                .expect("utf8")
                .value(row)
                .to_string(),
        ),
        DataType::LargeUtf8 => CellValue::Text(
            arr.as_any()
                .downcast_ref::<LargeStringArray>()
                .expect("largeutf8")
                .value(row)
                .to_string(),
        ),
        _ => arrow::util::display::array_value_to_string(arr, row)
            .map(CellValue::Text)
            .unwrap_or(CellValue::Null),
    }
}

fn array_cell_f64(arr: &ArrayRef, row: usize) -> Option<f64> {
    if arr.is_null(row) {
        return None;
    }
    match arr.data_type() {
        DataType::Float64 => Some(
            arr.as_any()
                .downcast_ref::<Float64Array>()
                .expect("float64")
                .value(row),
        ),
        DataType::Float32 => Some(
            arr.as_any()
                .downcast_ref::<Float32Array>()
                .expect("float32")
                .value(row) as f64,
        ),
        DataType::Float16 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<Float16Array>()
                .expect("float16")
                .value(row),
        )),
        DataType::Int64 => Some(
            arr.as_any()
                .downcast_ref::<Int64Array>()
                .expect("int64")
                .value(row) as f64,
        ),
        DataType::Int32 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<Int32Array>()
                .expect("int32")
                .value(row),
        )),
        DataType::Int16 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<Int16Array>()
                .expect("int16")
                .value(row),
        )),
        DataType::Int8 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<Int8Array>()
                .expect("int8")
                .value(row),
        )),
        DataType::UInt64 => Some(
            arr.as_any()
                .downcast_ref::<UInt64Array>()
                .expect("uint64")
                .value(row) as f64,
        ),
        DataType::UInt32 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<UInt32Array>()
                .expect("uint32")
                .value(row),
        )),
        DataType::UInt16 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<UInt16Array>()
                .expect("uint16")
                .value(row),
        )),
        DataType::UInt8 => Some(f64::from(
            arr.as_any()
                .downcast_ref::<UInt8Array>()
                .expect("uint8")
                .value(row),
        )),
        _ => None,
    }
}

fn array_cell_text(arr: &ArrayRef, row: usize) -> Option<String> {
    if arr.is_null(row) {
        return None;
    }
    match arr.data_type() {
        DataType::Utf8 => Some(
            arr.as_any()
                .downcast_ref::<StringArray>()
                .expect("utf8")
                .value(row)
                .to_string(),
        ),
        DataType::LargeUtf8 => Some(
            arr.as_any()
                .downcast_ref::<LargeStringArray>()
                .expect("largeutf8")
                .value(row)
                .to_string(),
        ),
        DataType::Boolean => {
            let b = arr
                .as_any()
                .downcast_ref::<BooleanArray>()
                .expect("boolean")
                .value(row);
            Some(if b { "true" } else { "false" }.to_string())
        }
        _ => arrow::util::display::array_value_to_string(arr, row).ok(),
    }
}

fn sort_extra_arrow_types(arr: &ArrayRef, order: SortOrder) -> Option<Vec<usize>> {
    let n = arr.len();
    let partition = |arr: &ArrayRef| {
        let mut non_null = Vec::with_capacity(n);
        let mut nulls = Vec::new();
        if arr.null_count() == 0 {
            non_null.extend(0..n);
        } else {
            for i in 0..n {
                if arr.is_null(i) {
                    nulls.push(i);
                } else {
                    non_null.push(i);
                }
            }
        }
        (non_null, nulls)
    };

    match arr.data_type() {
        DataType::Float32 => {
            let a = arr.as_any().downcast_ref::<Float32Array>()?;
            let vals = a.values();
            let (mut idx, nulls) = partition(arr);
            match order {
                SortOrder::Ascending => {
                    idx.sort_by(|&x, &y| cmp_f64_nan_inf(vals[x] as f64, vals[y] as f64));
                }
                SortOrder::Descending => {
                    idx.sort_by(|&x, &y| cmp_f64_nan_inf(vals[y] as f64, vals[x] as f64));
                }
            }
            idx.extend_from_slice(&nulls);
            Some(idx)
        }
        DataType::Int32 => {
            let a = arr.as_any().downcast_ref::<Int32Array>()?;
            let vals = a.values();
            let (mut idx, nulls) = partition(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&x, &y| vals[x].cmp(&vals[y])),
                SortOrder::Descending => idx.sort_by(|&x, &y| vals[y].cmp(&vals[x])),
            }
            idx.extend_from_slice(&nulls);
            Some(idx)
        }
        DataType::UInt32 => {
            let a = arr.as_any().downcast_ref::<UInt32Array>()?;
            let vals = a.values();
            let (mut idx, nulls) = partition(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&x, &y| vals[x].cmp(&vals[y])),
                SortOrder::Descending => idx.sort_by(|&x, &y| vals[y].cmp(&vals[x])),
            }
            idx.extend_from_slice(&nulls);
            Some(idx)
        }
        DataType::LargeUtf8 => {
            let a = arr.as_any().downcast_ref::<LargeStringArray>()?;
            let (mut idx, nulls) = partition(arr);
            match order {
                SortOrder::Ascending => idx.sort_by(|&x, &y| a.value(x).cmp(a.value(y))),
                SortOrder::Descending => idx.sort_by(|&x, &y| a.value(y).cmp(a.value(x))),
            }
            idx.extend_from_slice(&nulls);
            Some(idx)
        }
        DataType::Boolean => {
            let a = arr.as_any().downcast_ref::<BooleanArray>()?;
            let (mut idx, nulls) = partition(arr);
            match order {
                SortOrder::Ascending => idx.sort_by_key(|&x| a.value(x)),
                SortOrder::Descending => idx.sort_by_key(|&x| std::cmp::Reverse(a.value(x))),
            }
            idx.extend_from_slice(&nulls);
            Some(idx)
        }
        _ => None,
    }
}

fn cmp_cell_values(a: &CellValue, b: &CellValue) -> Ordering {
    match (a, b) {
        (CellValue::Null, CellValue::Null) => Ordering::Equal,
        (CellValue::Null, _) => Ordering::Greater,
        (_, CellValue::Null) => Ordering::Less,
        (CellValue::Float(x), CellValue::Float(y)) => cmp_f64_nan_inf(*x, *y),
        (CellValue::Int(x), CellValue::Int(y)) => x.cmp(y),
        (CellValue::Float(x), CellValue::Int(y)) => cmp_f64_nan_inf(*x, *y as f64),
        (CellValue::Int(x), CellValue::Float(y)) => cmp_f64_nan_inf(*x as f64, *y),
        (CellValue::Text(x), CellValue::Text(y)) => x.cmp(y),
        (CellValue::Text(_), _) | (_, CellValue::Text(_)) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{export_parquet, import_csv, import_parquet};
    use tempfile::tempdir;

    fn sample_meta(name: &str, modeling_type: ModelingType) -> ColumnMeta {
        ColumnMeta {
            name: name.to_string(),
            modeling_type,
            units: Units::none(),
            nullable: true,
        }
    }

    #[test]
    fn from_import_outcome_zero_copy_slice_and_strip_ids() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sample.csv");
        std::fs::write(&path, "x,y,grp\n1.5,10,a\n2.5,20,b\n3.5,30,a\n").unwrap();

        let outcome = import_csv(&path).unwrap();
        let table = ColumnarTable::from_import_outcome(outcome).unwrap();

        assert_eq!(table.row_count(), 3);
        assert_eq!(table.column_count(), 3);
        assert_eq!(table.ids(), &[0, 1, 2]);
        assert_eq!(table.column_index("x"), Some(0));
        assert_eq!(table.column_index("row_id"), None);

        // Dense unedited Float64 column yields a true zero-copy slice.
        let slice = table.f64_slice_if_dense(0).expect("dense float64 slice");
        assert_eq!(slice, &[1.5, 2.5, 3.5]);
        let col_ref = NumericColumnRef::Float64Slice(slice);
        assert_eq!(col_ref.as_slice(), &[1.5, 2.5, 3.5]);

        assert_eq!(table.cell_display(0, 0), "1.5000");
        assert_eq!(table.cell_display(0, 1), "10");
        assert_eq!(table.cell_display(0, 2), "a");
        assert_eq!(table.cell_raw(0, 0), "1.5");
        assert_eq!(table.cell_text(1, 2).as_deref(), Some("b"));
    }

    #[test]
    fn sparse_edit_undo_and_parquet_roundtrip() {
        let dir = tempdir().unwrap();
        let cols = vec![
            sample_meta("x", ModelingType::Continuous),
            sample_meta("y", ModelingType::Ordinal),
            sample_meta("label", ModelingType::Nominal),
        ];
        let rows = vec![
            vec![CellValue::Float(1.0), CellValue::Int(10), CellValue::Text("a".into())],
            vec![CellValue::Float(2.0), CellValue::Int(20), CellValue::Null],
            vec![CellValue::Float(3.0), CellValue::Int(30), CellValue::Text("c".into())],
        ];
        let mut table = ColumnarTable::from_rows(cols, &rows, vec![100, 200, 300]).unwrap();
        assert!(table.f64_slice_if_dense(0).is_some());
        assert_eq!(table.to_rows(), rows);

        // Sparse edit disables dense slice on edited column only and returns previous value.
        let prev = table.set_cell(1, 0, CellValue::Float(22.5)).unwrap();
        assert_eq!(prev, CellValue::Float(2.0));
        assert!(table.f64_slice_if_dense(0).is_none());
        assert_eq!(table.cell_f64(1, 0), Some(22.5));
        assert_eq!(table.cell_display(1, 2), "<null>");
        assert_eq!(table.cell_raw(1, 2), "");

        // Reject NaN cell edit.
        assert!(table.set_cell(0, 0, CellValue::Float(f64::NAN)).is_err());

        // Materialize to RecordBatch -> Parquet -> re-import -> ColumnarTable.
        let batch = table.to_record_batch(ROW_ID_COLUMN).unwrap();
        let pq_path = dir.path().join("edited.parquet");
        export_parquet(&batch, &pq_path).unwrap();
        let reimported = import_parquet(&pq_path).unwrap();
        let table2 = ColumnarTable::from_import_outcome(reimported).unwrap();

        assert_eq!(table2.ids(), &[100, 200, 300]);
        assert_eq!(table2.cell_f64(1, 0), Some(22.5));
        assert_eq!(table2.cell(1, 2), CellValue::Null);
        assert_eq!(table2.cell_text(2, 2).as_deref(), Some("c"));

        // Delta undo restores previous cell.
        table.set_cell(1, 0, prev).unwrap();
        assert_eq!(table.cell_f64(1, 0), Some(2.0));
    }

    #[test]
    fn add_remove_column_and_bulk_extractors() {
        let cols = vec![
            sample_meta("x", ModelingType::Continuous),
            sample_meta("y", ModelingType::Continuous),
        ];
        let rows = vec![
            vec![CellValue::Float(1.0), CellValue::Int(10)],
            vec![CellValue::Float(2.0), CellValue::Int(20)],
            vec![CellValue::Float(3.0), CellValue::Int(30)],
            vec![CellValue::Float(4.0), CellValue::Int(40)],
        ];
        let mut table = ColumnarTable::from_rows(cols, &rows, vec![0, 1, 2, 3]).unwrap();

        table
            .add_numeric_column(
                sample_meta("z", ModelingType::Continuous),
                vec![Some(100.0), Some(200.0), Some(300.0), Some(400.0)],
            )
            .unwrap();
        assert_eq!(table.column_count(), 3);
        assert_eq!(table.f64_slice_if_dense(2), Some(&[100.0, 200.0, 300.0, 400.0][..]));

        // for_each_finite_xy with hidden bitmap masking row 1 and row 3
        let hidden = [0b1010u64];
        let mut visited = Vec::new();
        table.for_each_finite_xy(0, 2, Some(&hidden), |idx, x, y| visited.push((idx, x, y)));
        assert_eq!(visited, vec![(0, 1.0, 100.0), (2, 3.0, 300.0)]);

        // extract_f64_column and extract_f64_pair_all
        assert_eq!(table.extract_f64_column(0, &[3, 1, 0]), vec![4.0, 2.0, 1.0]);
        let (xs, ys) = table.extract_f64_pair_all(0, 1);
        assert_eq!(xs, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(ys, vec![10.0, 20.0, 30.0, 40.0]);

        // Edit last column then remove it -> edits cleaned up.
        table.set_cell(0, 2, CellValue::Float(999.0)).unwrap();
        let removed = table.remove_last_column().unwrap();
        assert_eq!(removed.name, "z");
        assert_eq!(table.column_count(), 2);
        assert!(table.edits.is_empty());
        assert!(table.edited_cols.is_empty());
    }

    #[test]
    fn sort_and_filter_typed_and_edited() {
        let cols = vec![
            sample_meta("val", ModelingType::Continuous),
            sample_meta("tag", ModelingType::Nominal),
        ];
        let rows = vec![
            vec![CellValue::Float(3.0), CellValue::Text("b".into())],
            vec![CellValue::Null, CellValue::Text("a".into())],
            vec![CellValue::Float(1.0), CellValue::Null],
            vec![CellValue::Float(3.0), CellValue::Text("a".into())],
        ];
        let mut table = ColumnarTable::from_rows(cols, &rows, vec![10, 20, 30, 40]).unwrap();

        // Ascending: 1.0 (row 2), 3.0 (row 0), 3.0 (row 3), null (row 1)
        assert_eq!(table.sorted_row_indices(0, SortOrder::Ascending), vec![2, 0, 3, 1]);
        // Descending: 3.0 (row 0), 3.0 (row 3), 1.0 (row 2), null (row 1)
        assert_eq!(table.sorted_row_indices(0, SortOrder::Descending), vec![0, 3, 2, 1]);
        // String ascending: a (row 1), a (row 3), b (row 0), null (row 2)
        assert_eq!(table.sorted_row_indices(1, SortOrder::Ascending), vec![1, 3, 0, 2]);

        // Numeric filter
        assert_eq!(table.filter_row_indices_numeric(0, |v| v >= 2.0), vec![0, 3]);

        // Sparse edit updates sort & filter immediately
        table.set_cell(1, 0, CellValue::Float(5.0)).unwrap();
        assert_eq!(table.sorted_row_indices(0, SortOrder::Descending), vec![1, 0, 3, 2]);
        assert_eq!(table.filter_row_indices_numeric(0, |v| v > 3.0), vec![1]);

        assert!(table.estimated_heap_bytes() > 0);
    }
}
