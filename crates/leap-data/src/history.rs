//! Bounded, transactional undo/redo history over leap-core edit operations.
//!
//! The [`History`] tracks a current [`DatasetVersion`] and maintains an
//! undo stack and a redo stack of batched [`EditOp`] entries. Every
//! `apply`/`undo`/`redo` appends a [`VersionTransition`] to an audit log.
//! Applying a new batch after an undo invalidates the redo branch.

use leap_core::{CellValue, DatasetVersion, EditOp, LeapError};

/// Default bound on the number of retained undo entries.
pub const DEFAULT_MAX_DEPTH: usize = 100;

/// What kind of version transition occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    /// A batch of edits was applied (new version created).
    Apply,
    /// The most recent batch was undone (version reverted).
    Undo,
    /// An undone batch was redone (version restored).
    Redo,
}

/// A recorded DatasetVersion transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionTransition {
    pub from: DatasetVersion,
    pub to: DatasetVersion,
    pub kind: TransitionKind,
}

/// One committed unit of history: a batch of edits plus its version span.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// The batch of edits, in application order.
    pub ops: Vec<EditOp>,
    /// Version before the batch was applied.
    pub version_before: DatasetVersion,
    /// Version after the batch was applied (always `version_before + 1`).
    pub version_after: DatasetVersion,
}

/// Validates a single edit op. Returns `Err(LeapError::InvalidInput)` if the
/// op is structurally invalid.
fn validate_op(op: &EditOp) -> Result<(), LeapError> {
    let err = |msg: &str| LeapError::InvalidInput(format!("invalid edit op: {msg}"));
    match op {
        EditOp::SetCell { col, old, new, .. } => {
            if col.trim().is_empty() {
                return Err(err("SetCell: column name must not be empty"));
            }
            for v in [old.as_ref(), Some(new)].into_iter().flatten() {
                if let CellValue::Float(x) = v {
                    if !x.is_finite() {
                        return Err(err("SetCell: Float values must be finite (no NaN/inf)"));
                    }
                }
            }
        }
        EditOp::SetExcluded { old, new, .. } => {
            if old == new {
                return Err(err("SetExcluded: old and new exclusion state must differ"));
            }
        }
        EditOp::SetColumnMeta { col, old, new, .. } => {
            if col.trim().is_empty() {
                return Err(err("SetColumnMeta: column name must not be empty"));
            }
            if old.name != *col || new.name != *col {
                return Err(err("SetColumnMeta: ColumnMeta name must match the column name"));
            }
            if old == new {
                return Err(err("SetColumnMeta: old and new ColumnMeta must differ"));
            }
        }
    }
    Ok(())
}

/// Bounded undo/redo stack with version tracking.
#[derive(Debug, Clone)]
pub struct History {
    current: DatasetVersion,
    max_depth: usize,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
    transitions: Vec<VersionTransition>,
}

impl History {
    /// New history anchored at `base_version` with default depth bound.
    pub fn new(base_version: DatasetVersion) -> Self {
        Self::with_max_depth(base_version, DEFAULT_MAX_DEPTH)
    }

    /// New history anchored at `base_version` with the given undo-depth bound
    /// (minimum 1).
    pub fn with_max_depth(base_version: DatasetVersion, max_depth: usize) -> Self {
        Self {
            current: base_version,
            max_depth: max_depth.max(1),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            transitions: Vec::new(),
        }
    }

    /// Current version.
    pub fn current_version(&self) -> DatasetVersion {
        self.current
    }

    /// Number of retained undo batches.
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of retained redo batches.
    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Audit log of every version transition performed.
    pub fn transitions(&self) -> &[VersionTransition] {
        &self.transitions
    }

    /// The undo entries (oldest first).
    pub fn undo_entries(&self) -> &[HistoryEntry] {
        &self.undo_stack
    }

    /// The redo entries (oldest first, i.e. redo order is reverse).
    pub fn redo_entries(&self) -> &[HistoryEntry] {
        &self.redo_stack
    }

    /// Transactional apply of a batch of edits.
    ///
    /// All ops are validated first; if any is invalid, nothing is committed
    /// (no stack change, no version move, no transition logged). Otherwise the
    /// batch is committed as a single entry, the redo branch is invalidated,
    /// the current version advances by one, and the undo stack is bounded to
    /// `max_depth` (oldest entries discarded).
    ///
    /// Returns the new current version.
    pub fn apply(&mut self, ops: Vec<EditOp>) -> Result<DatasetVersion, LeapError> {
        if ops.is_empty() {
            return Err(LeapError::InvalidInput("cannot apply an empty batch".to_string()));
        }
        for op in &ops {
            validate_op(op)?;
        }
        let from = self.current;
        let to = DatasetVersion(from.0 + 1);
        self.undo_stack.push(HistoryEntry {
            ops,
            version_before: from,
            version_after: to,
        });
        if self.undo_stack.len() > self.max_depth {
            let overflow = self.undo_stack.len() - self.max_depth;
            self.undo_stack.drain(0..overflow);
        }
        self.redo_stack.clear();
        self.current = to;
        self.transitions.push(VersionTransition {
            from,
            to,
            kind: TransitionKind::Apply,
        });
        Ok(to)
    }

    /// Undo the most recent batch. No-op (returns `false`) when the undo
    /// stack is empty.
    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };
        let from = self.current;
        let to = entry.version_before;
        self.redo_stack.push(entry);
        self.current = to;
        self.transitions.push(VersionTransition {
            from,
            to,
            kind: TransitionKind::Undo,
        });
        true
    }

    /// Redo the most recently undone batch. No-op (returns `false`) when the
    /// redo stack is empty.
    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };
        let from = self.current;
        let to = entry.version_after;
        self.undo_stack.push(entry);
        self.current = to;
        self.transitions.push(VersionTransition {
            from,
            to,
            kind: TransitionKind::Redo,
        });
        true
    }

    /// Drop all history, keeping the current version anchor.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{ColumnMeta, ModelingType, RowId, Units};

    fn cell_op(col: &str, new_val: f64) -> EditOp {
        EditOp::SetCell {
            row_id: RowId(1),
            col: col.to_string(),
            old: Some(CellValue::Float(1.0)),
            new: CellValue::Float(new_val),
        }
    }

    fn exclude_op() -> EditOp {
        EditOp::SetExcluded {
            row_id: RowId(7),
            old: false,
            new: true,
        }
    }

    fn column_op(col: &str, mt: ModelingType) -> EditOp {
        EditOp::SetColumnMeta {
            col: col.to_string(),
            old: ColumnMeta {
                name: col.to_string(),
                modeling_type: ModelingType::Continuous,
                units: Units::new("m"),
                nullable: true,
            },
            new: ColumnMeta {
                name: col.to_string(),
                modeling_type: mt,
                units: Units::new("m"),
                nullable: true,
            },
        }
    }

    #[test]
    fn apply_returns_incremented_version_and_records_transition() {
        let mut h = History::new(DatasetVersion(0));
        let v = h.apply(vec![cell_op("x", 2.0)]).unwrap();
        assert_eq!(v, DatasetVersion(1));
        assert_eq!(h.current_version(), DatasetVersion(1));
        assert_eq!(h.undo_depth(), 1);
        assert_eq!(h.transitions().len(), 1);
        assert_eq!(h.transitions()[0].kind, TransitionKind::Apply);
        assert_eq!(h.transitions()[0].from, DatasetVersion(0));
        assert_eq!(h.transitions()[0].to, DatasetVersion(1));
    }

    #[test]
    fn multi_step_undo_redo() {
        let mut h = History::new(DatasetVersion(0));
        h.apply(vec![cell_op("x", 2.0)]).unwrap();
        h.apply(vec![exclude_op()]).unwrap();
        h.apply(vec![column_op("y", ModelingType::Nominal)]).unwrap();
        assert_eq!(h.current_version(), DatasetVersion(3));
        assert_eq!(h.undo_depth(), 3);

        assert!(h.undo());
        assert_eq!(h.current_version(), DatasetVersion(2));
        assert!(h.undo());
        assert_eq!(h.current_version(), DatasetVersion(1));
        assert!(h.redo());
        assert_eq!(h.current_version(), DatasetVersion(2));
        assert_eq!(h.undo_depth(), 2);
        assert_eq!(h.redo_depth(), 1);

        // Fully unwind and re-apply.
        assert!(h.undo());
        assert!(h.undo());
        assert_eq!(h.current_version(), DatasetVersion(0));
        assert!(h.can_redo());
        assert!(h.redo());
        assert!(h.redo());
        assert!(h.redo());
        assert_eq!(h.current_version(), DatasetVersion(3));
        assert_eq!(h.undo_depth(), 3);
        assert_eq!(h.redo_depth(), 0);

        // Transitions: 3 applies + 2 undos + 1 redo + 2 undos + 3 redos = 10
        let kinds: Vec<TransitionKind> = h.transitions().iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TransitionKind::Apply, TransitionKind::Apply, TransitionKind::Apply,
                TransitionKind::Undo, TransitionKind::Undo, TransitionKind::Redo,
                TransitionKind::Undo, TransitionKind::Undo,
                TransitionKind::Redo, TransitionKind::Redo, TransitionKind::Redo,
            ]
        );
    }

    #[test]
    fn redo_branch_invalidated_on_new_edit_after_undo() {
        let mut h = History::new(DatasetVersion(0));
        h.apply(vec![cell_op("x", 2.0)]).unwrap();
        h.apply(vec![exclude_op()]).unwrap();
        assert!(h.undo());
        assert_eq!(h.redo_depth(), 1);

        h.apply(vec![column_op("y", ModelingType::Ordinal)]).unwrap();
        assert_eq!(h.redo_depth(), 0, "redo branch must be invalidated");
        assert!(!h.can_redo());
        // New branch sits on version 1 (after one undo), so new version is 2.
        assert_eq!(h.current_version(), DatasetVersion(2));
        assert_eq!(h.transitions().last().unwrap().kind, TransitionKind::Apply);
    }

    #[test]
    fn version_monotonicity_across_apply_undo_redo() {
        let mut h = History::new(DatasetVersion(5));
        let v1 = h.apply(vec![cell_op("x", 1.0)]).unwrap();
        let v2 = h.apply(vec![cell_op("y", 2.0)]).unwrap();
        assert!(v2 > v1);
        assert_eq!(v2, DatasetVersion(7));
        assert!(h.undo());
        assert_eq!(h.current_version(), DatasetVersion(6));
        assert!(h.redo());
        assert_eq!(h.current_version(), DatasetVersion(7));
        // Applying after redo continues monotonically upward.
        let v3 = h.apply(vec![cell_op("z", 3.0)]).unwrap();
        assert_eq!(v3, DatasetVersion(8));
    }

    #[test]
    fn empty_stack_no_ops() {
        let mut h = History::new(DatasetVersion(0));
        assert!(!h.undo());
        assert!(!h.redo());
        assert!(!h.can_undo());
        assert!(!h.can_redo());
        assert_eq!(h.current_version(), DatasetVersion(0));
        assert!(h.transitions().is_empty());
    }

    #[test]
    fn batch_is_transactional_all_or_nothing() {
        let mut h = History::new(DatasetVersion(0));
        let good = cell_op("x", 2.0);
        let bad = EditOp::SetCell {
            row_id: RowId(1),
            col: "x".to_string(),
            old: None,
            new: CellValue::Float(f64::NAN),
        };
        let before = h.current_version();
        let err = h.apply(vec![good.clone(), bad]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        assert_eq!(h.current_version(), before, "version must not move on failed apply");
        assert_eq!(h.undo_depth(), 0);
        assert!(h.transitions().is_empty());

        // All-valid batch commits atomically.
        h.apply(vec![good.clone(), exclude_op()]).unwrap();
        assert_eq!(h.undo_depth(), 1);
        assert_eq!(h.current_version(), DatasetVersion(1));
        assert_eq!(h.undo_entries()[0].ops.len(), 2);
    }

    #[test]
    fn empty_batch_rejected() {
        let mut h = History::new(DatasetVersion(0));
        assert!(h.apply(vec![]).is_err());
        assert_eq!(h.current_version(), DatasetVersion(0));
    }

    #[test]
    fn history_is_bounded_and_drops_oldest() {
        let mut h = History::with_max_depth(DatasetVersion(0), 3);
        for i in 0..5 {
            h.apply(vec![cell_op("x", i as f64)]).unwrap();
        }
        assert_eq!(h.undo_depth(), 3);
        // Oldest two were dropped: remaining entries cover versions 2..5.
        assert_eq!(h.undo_entries()[0].version_before, DatasetVersion(2));
        assert_eq!(h.undo_entries()[2].version_after, DatasetVersion(5));
        // Undo drains only the retained entries.
        assert!(h.undo());
        assert!(h.undo());
        assert!(h.undo());
        assert!(!h.undo());
    }

    #[test]
    fn new_edit_after_trim_and_undo_clears_redo() {
        let mut h = History::with_max_depth(DatasetVersion(0), 2);
        h.apply(vec![cell_op("x", 1.0)]).unwrap();
        h.apply(vec![cell_op("y", 2.0)]).unwrap();
        h.apply(vec![cell_op("z", 3.0)]).unwrap(); // drops oldest
        assert!(h.undo());
        assert_eq!(h.redo_depth(), 1);
        h.apply(vec![cell_op("w", 4.0)]).unwrap();
        assert_eq!(h.redo_depth(), 0);
        assert_eq!(h.undo_depth(), 2); // bounded at 2
    }

    #[test]
    fn invalid_ops_rejected_individually() {
        let mut h = History::new(DatasetVersion(0));
        // Empty column name.
        assert!(h.apply(vec![EditOp::SetCell {
            row_id: RowId(1), col: " ".into(), old: None, new: CellValue::Int(1),
        }]).is_err());
        // SetExcluded with no-op old==new.
        assert!(h.apply(vec![EditOp::SetExcluded { row_id: RowId(1), old: true, new: true }]).is_err());
        // SetColumnMeta name mismatch.
        assert!(h.apply(vec![EditOp::SetColumnMeta {
            col: "x".into(),
            old: ColumnMeta { name: "y".into(), modeling_type: ModelingType::Continuous, units: Units::none(), nullable: true },
            new: ColumnMeta { name: "x".into(), modeling_type: ModelingType::Continuous, units: Units::none(), nullable: true },
        }]).is_err());
        // SetColumnMeta no-op.
        let m = ColumnMeta { name: "x".into(), modeling_type: ModelingType::Continuous, units: Units::none(), nullable: true };
        assert!(h.apply(vec![EditOp::SetColumnMeta { col: "x".into(), old: m.clone(), new: m }]).is_err());
        // Non-finite old value.
        assert!(h.apply(vec![EditOp::SetCell {
            row_id: RowId(1), col: "x".into(), old: Some(CellValue::Float(f64::INFINITY)), new: CellValue::Int(1),
        }]).is_err());
        assert_eq!(h.current_version(), DatasetVersion(0));
        assert!(h.transitions().is_empty());
    }

    #[test]
    fn transitions_audit_log_records_every_op() {
        let mut h = History::new(DatasetVersion(0));
        h.apply(vec![cell_op("x", 1.0)]).unwrap();
        h.apply(vec![cell_op("y", 2.0)]).unwrap();
        h.undo();
        h.redo();
        let kinds: Vec<TransitionKind> = h.transitions().iter().map(|t| t.kind).collect();
        assert_eq!(kinds, vec![
            TransitionKind::Apply, TransitionKind::Apply,
            TransitionKind::Undo, TransitionKind::Redo,
        ]);
        // Each transition is internally consistent from == previous to.
        let mut expected = DatasetVersion(0);
        for t in h.transitions() {
            assert_eq!(t.from, expected);
            expected = t.to;
        }
    }

    #[test]
    fn clear_drops_stacks_but_keeps_version() {
        let mut h = History::new(DatasetVersion(0));
        h.apply(vec![cell_op("x", 1.0)]).unwrap();
        h.undo();
        h.clear();
        assert_eq!(h.undo_depth(), 0);
        assert_eq!(h.redo_depth(), 0);
        assert_eq!(h.current_version(), DatasetVersion(0));
    }
}
