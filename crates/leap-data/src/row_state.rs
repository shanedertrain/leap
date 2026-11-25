//! Explicit per-row state table (ADR-0006, G4 Alpha).
//!
//! Row states are non-coupled by default. The only hard invariant is the one
//! enforced by [`leap_core::RowStateFlags`]: a row may not be both `selected`
//! and `excluded`. Consequently, selecting rows NEVER implicitly excludes or
//! hides them, and excluding a selected row is refused rather than silently
//! deselecting it.
//!
//! The table is keyed by stable [`RowId`] and is serializable for persistence.
//!
//! GPL-3.0-or-later.

use std::collections::BTreeMap;

use leap_core::{LeapError, RowId, RowStateFlags};
use serde::{Deserialize, Serialize};

/// Explicit per-row state table keyed by stable [`RowId`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowStateTable {
    rows: BTreeMap<RowId, RowStateFlags>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RowStateEntry {
    id: RowId,
    flags: RowStateFlags,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RowStateTableRepr {
    rows: Vec<RowStateEntry>,
}

impl Serialize for RowStateTable {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        let repr = RowStateTableRepr {
            rows: self
                .rows
                .iter()
                .map(|(id, flags)| RowStateEntry { id: *id, flags: flags.clone() })
                .collect(),
        };
        repr.serialize(ser)
    }
}

impl<'de> Deserialize<'de> for RowStateTable {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let repr = RowStateTableRepr::deserialize(de)?;
        let mut rows = BTreeMap::new();
        for entry in repr.rows {
            if rows.insert(entry.id, entry.flags).is_some() {
                return Err(serde::de::Error::custom(format!(
                    "duplicate row state for RowId {}",
                    entry.id
                )));
            }
        }
        Ok(Self { rows })
    }
}

/// Mutable access helper: fetch flags or a fresh default.
fn entry_mut<'a>(table: &'a mut RowStateTable, id: RowId) -> &'a mut RowStateFlags {
    table.rows.entry(id).or_insert_with(RowStateFlags::default)
}

impl RowStateTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Flags for `id`, or default flags if the row is unknown.
    pub fn get(&self, id: RowId) -> RowStateFlags {
        self.rows.get(&id).cloned().unwrap_or_default()
    }

    /// Borrowed flags for `id`, if present.
    pub fn flags(&self, id: RowId) -> Option<&RowStateFlags> {
        self.rows.get(&id)
    }

    pub fn contains(&self, id: RowId) -> bool {
        self.rows.contains_key(&id)
    }

    pub fn remove(&mut self, id: RowId) -> bool {
        self.rows.remove(&id).is_some()
    }

    /// Iterate all tracked row ids in stable order.
    pub fn iter(&self) -> impl Iterator<Item = RowId> + '_ {
        self.rows.keys().copied()
    }

    // ------------------------------------------------------------------
    // Boolean flags
    // ------------------------------------------------------------------

    /// Set the `selected` flag. Selecting never excludes or hides the row.
    /// Fails if the row is already excluded (selection may never imply exclusion).
    pub fn set_selected(&mut self, id: RowId, selected: bool) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        if selected && flags.is_excluded() {
            return Err(LeapError::InvalidInput(format!(
                "row {id} is excluded; unexclude it before selecting"
            )));
        }
        let next = RowStateFlags::new(selected, flags.is_excluded(), flags.is_hidden(), flags.is_labeled(), flags.color(), flags.marker())?;
        self.rows.insert(id, next);
        Ok(())
    }

    pub fn toggle_selected(&mut self, id: RowId) -> Result<bool, LeapError> {
        let current = self.get(id).is_selected();
        self.set_selected(id, !current)?;
        Ok(!current)
    }

    pub fn clear_selected(&mut self, id: RowId) {
        let _ = self.set_selected(id, false);
    }

    /// Invert the `selected` flag (same operation as [`toggle_selected`]).
    pub fn invert_selected(&mut self, id: RowId) -> Result<bool, LeapError> {
        self.toggle_selected(id)
    }

    /// Set the `excluded` flag. Setting exclusion on a selected row is refused
    /// (selection and exclusion are non-coupled, but the flags invariant forbids both).
    pub fn set_excluded(&mut self, id: RowId, excluded: bool) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        if excluded && flags.is_selected() {
            return Err(LeapError::InvalidInput(format!(
                "row {id} is selected; deselect it before excluding"
            )));
        }
        let next = RowStateFlags::new(flags.is_selected(), excluded, flags.is_hidden(), flags.is_labeled(), flags.color(), flags.marker())?;
        self.rows.insert(id, next);
        Ok(())
    }

    pub fn toggle_excluded(&mut self, id: RowId) -> Result<bool, LeapError> {
        let current = self.get(id).is_excluded();
        self.set_excluded(id, !current)?;
        Ok(!current)
    }

    pub fn clear_excluded(&mut self, id: RowId) {
        let _ = self.set_excluded(id, false);
    }

    pub fn invert_excluded(&mut self, id: RowId) -> Result<bool, LeapError> {
        self.toggle_excluded(id)
    }

    pub fn set_hidden(&mut self, id: RowId, hidden: bool) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        let next = RowStateFlags::new(flags.is_selected(), flags.is_excluded(), hidden, flags.is_labeled(), flags.color(), flags.marker())?;
        self.rows.insert(id, next);
        Ok(())
    }

    pub fn toggle_hidden(&mut self, id: RowId) -> Result<bool, LeapError> {
        let current = self.get(id).is_hidden();
        self.set_hidden(id, !current)?;
        Ok(!current)
    }

    pub fn clear_hidden(&mut self, id: RowId) {
        let _ = self.set_hidden(id, false);
    }

    pub fn invert_hidden(&mut self, id: RowId) -> Result<bool, LeapError> {
        self.toggle_hidden(id)
    }

    pub fn set_labeled(&mut self, id: RowId, labeled: bool) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        let next = RowStateFlags::new(flags.is_selected(), flags.is_excluded(), flags.is_hidden(), labeled, flags.color(), flags.marker())?;
        self.rows.insert(id, next);
        Ok(())
    }

    pub fn toggle_labeled(&mut self, id: RowId) -> Result<bool, LeapError> {
        let current = self.get(id).is_labeled();
        self.set_labeled(id, !current)?;
        Ok(!current)
    }

    pub fn clear_labeled(&mut self, id: RowId) {
        let _ = self.set_labeled(id, false);
    }

    pub fn invert_labeled(&mut self, id: RowId) -> Result<bool, LeapError> {
        self.toggle_labeled(id)
    }

    // ------------------------------------------------------------------
    // Optional annotations
    // ------------------------------------------------------------------

    /// Set the optional RGB color annotation (or clear it with `None`).
    pub fn set_color(&mut self, id: RowId, color: Option<[u8; 3]>) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        let next = RowStateFlags::new(flags.is_selected(), flags.is_excluded(), flags.is_hidden(), flags.is_labeled(), color, flags.marker())?;
        self.rows.insert(id, next);
        Ok(())
    }

    /// Toggle the color annotation against a probe value: if the row is already
    /// colored exactly `probe`, clear it; otherwise set it to `probe`.
    pub fn toggle_color(&mut self, id: RowId, probe: [u8; 3]) -> Result<bool, LeapError> {
        let currently = self.get(id).color();
        if currently == Some(probe) {
            self.set_color(id, None)?;
            Ok(false)
        } else {
            self.set_color(id, Some(probe))?;
            Ok(true)
        }
    }

    pub fn clear_color(&mut self, id: RowId) {
        let _ = self.set_color(id, None);
    }

    /// Invert color presence: present -> cleared; absent -> set to `fallback`.
    pub fn invert_color(&mut self, id: RowId, fallback: [u8; 3]) -> Result<bool, LeapError> {
        let current = self.get(id).color();
        if current.is_some() {
            self.set_color(id, None)?;
            Ok(false)
        } else {
            self.set_color(id, Some(fallback))?;
            Ok(true)
        }
    }

    /// Set the optional marker glyph index (or clear it with `None`).
    pub fn set_marker(&mut self, id: RowId, marker: Option<u8>) -> Result<(), LeapError> {
        let flags = entry_mut(self, id);
        let next = RowStateFlags::new(flags.is_selected(), flags.is_excluded(), flags.is_hidden(), flags.is_labeled(), flags.color(), marker)?;
        self.rows.insert(id, next);
        Ok(())
    }

    /// Toggle the marker against a probe value: if the row is already exactly
    /// `probe`, clear it; otherwise set it to `probe`.
    pub fn toggle_marker(&mut self, id: RowId, probe: u8) -> Result<bool, LeapError> {
        let currently = self.get(id).marker();
        if currently == Some(probe) {
            self.set_marker(id, None)?;
            Ok(false)
        } else {
            self.set_marker(id, Some(probe))?;
            Ok(true)
        }
    }

    pub fn clear_marker(&mut self, id: RowId) {
        let _ = self.set_marker(id, None);
    }

    /// Invert marker presence: present -> cleared; absent -> set to `fallback`.
    pub fn invert_marker(&mut self, id: RowId, fallback: u8) -> Result<bool, LeapError> {
        let current = self.get(id).marker();
        if current.is_some() {
            self.set_marker(id, None)?;
            Ok(false)
        } else {
            self.set_marker(id, Some(fallback))?;
            Ok(true)
        }
    }

    // ------------------------------------------------------------------
    // Summary counts
    // ------------------------------------------------------------------

    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn selected_count(&self) -> usize {
        self.rows.values().filter(|f| f.is_selected()).count()
    }

    pub fn excluded_count(&self) -> usize {
        self.rows.values().filter(|f| f.is_excluded()).count()
    }

    pub fn hidden_count(&self) -> usize {
        self.rows.values().filter(|f| f.is_hidden()).count()
    }

    pub fn labeled_count(&self) -> usize {
        self.rows.values().filter(|f| f.is_labeled()).count()
    }

    // ------------------------------------------------------------------
    // Iterators
    // ------------------------------------------------------------------

    /// Rows eligible for analysis: everything not excluded (selection is
    /// deliberately irrelevant — selected rows still count in analyses).
    pub fn active_analysis_rows(&self) -> impl Iterator<Item = RowId> + '_ {
        self.rows.iter().filter(|(_, f)| !f.is_excluded()).map(|(id, _)| *id)
    }

    /// Rows eligible for plotting: everything not hidden (selection, exclusion
    /// and label are deliberately irrelevant).
    pub fn visible_plot_rows(&self) -> impl Iterator<Item = RowId> + '_ {
        self.rows.iter().filter(|(_, f)| !f.is_hidden()).map(|(id, _)| *id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_str, to_string};

    #[test]
    fn selection_does_not_exclude_or_hide() {
        let mut t = RowStateTable::new();
        let id = RowId(1);
        // Row begins hidden and excluded.
        t.set_excluded(id, true).unwrap();
        t.set_hidden(id, true).unwrap();
        // Selecting an excluded row must be refused, never silently excluding/hiding.
        assert!(t.set_selected(id, true).is_err());

        // Independent in the other direction: hidden + selected is fine.
        let mut t = RowStateTable::new();
        t.set_hidden(RowId(2), true).unwrap();
        t.set_selected(RowId(2), true).unwrap();
        let f = t.get(RowId(2));
        assert!(f.is_selected());
        assert!(f.is_hidden());
        assert!(!f.is_excluded());
        assert_eq!(t.selected_count(), 1);
        assert_eq!(t.hidden_count(), 1);
    }

    #[test]
    fn selected_excluded_cannot_coexist() {
        let mut t = RowStateTable::new();
        t.set_selected(RowId(3), true).unwrap();
        assert!(t.set_excluded(RowId(3), true).is_err());
        let f = t.get(RowId(3));
        assert!(f.is_selected());
        assert!(!f.is_excluded());
    }

    #[test]
    fn toggle_clear_invert_booleans() {
        let mut t = RowStateTable::new();
        let id = RowId(10);

        assert!(t.toggle_selected(id).unwrap());
        assert!(t.get(id).is_selected());
        assert!(!t.toggle_selected(id).unwrap());
        assert!(!t.get(id).is_selected());

        t.set_hidden(id, true).unwrap();
        t.toggle_hidden(id).unwrap();
        assert!(!t.get(id).is_hidden());
        t.invert_hidden(id).unwrap();
        assert!(t.get(id).is_hidden());
        t.clear_hidden(id);
        assert!(!t.get(id).is_hidden());

        assert!(t.invert_labeled(id).unwrap());
        assert!(t.get(id).is_labeled());
        t.clear_labeled(id);
        assert!(!t.get(id).is_labeled());

        t.toggle_excluded(id).unwrap();
        assert!(t.get(id).is_excluded());
        t.clear_excluded(id);
        assert!(!t.get(id).is_excluded());
    }

    #[test]
    fn color_and_marker_set_toggle_clear_invert() {
        let mut t = RowStateTable::new();
        let id = RowId(20);

        t.set_color(id, Some([1, 2, 3])).unwrap();
        assert_eq!(t.get(id).color(), Some([1, 2, 3]));
        // Toggle against same probe clears; against a different probe replaces.
        assert!(!t.toggle_color(id, [1, 2, 3]).unwrap());
        assert_eq!(t.get(id).color(), None);
        assert!(t.toggle_color(id, [9, 9, 9]).unwrap());
        assert_eq!(t.get(id).color(), Some([9, 9, 9]));
        assert!(!t.invert_color(id, [0, 0, 0]).unwrap());
        assert_eq!(t.get(id).color(), None);
        assert!(t.invert_color(id, [7, 7, 7]).unwrap());
        assert_eq!(t.get(id).color(), Some([7, 7, 7]));
        t.clear_color(id);
        assert_eq!(t.get(id).color(), None);

        t.set_marker(id, Some(5)).unwrap();
        assert!(!t.toggle_marker(id, 5).unwrap());
        assert_eq!(t.get(id).marker(), None);
        assert!(t.invert_marker(id, 3).unwrap());
        assert_eq!(t.get(id).marker(), Some(3));
        assert!(!t.invert_marker(id, 9).unwrap());
        assert_eq!(t.get(id).marker(), None);
        t.clear_marker(id);
    }

    #[test]
    fn counts_and_iterators() {
        let mut t = RowStateTable::new();
        // Row 1: selected only. Row 2: excluded + hidden. Row 3: labeled + selected. Row 4: plain.
        t.set_selected(RowId(1), true).unwrap();
        t.set_excluded(RowId(2), true).unwrap();
        t.set_hidden(RowId(2), true).unwrap();
        t.set_labeled(RowId(3), true).unwrap();
        t.set_selected(RowId(3), true).unwrap();
        t.set_hidden(RowId(4), false).unwrap();

        assert_eq!(t.total(), 4);
        assert_eq!(t.selected_count(), 2);
        assert_eq!(t.excluded_count(), 1);
        assert_eq!(t.hidden_count(), 1);
        assert_eq!(t.labeled_count(), 1);

        let active: Vec<RowId> = t.active_analysis_rows().collect();
        assert_eq!(active, vec![RowId(1), RowId(3), RowId(4)]);

        let visible: Vec<RowId> = t.visible_plot_rows().collect();
        assert_eq!(visible, vec![RowId(1), RowId(3), RowId(4)]);
    }

    #[test]
    fn selection_does_not_change_analysis_set() {
        let mut t = RowStateTable::new();
        t.set_selected(RowId(1), true).unwrap();
        t.set_selected(RowId(2), true).unwrap();
        t.set_excluded(RowId(3), true).unwrap();
        // Selecting is irrelevant to the analysis set — only exclusion removes rows.
        let active: Vec<RowId> = t.active_analysis_rows().collect();
        assert_eq!(active, vec![RowId(1), RowId(2)]);
    }

    #[test]
    fn serde_round_trip() {
        let mut t = RowStateTable::new();
        t.set_selected(RowId(1), true).unwrap();
        t.set_excluded(RowId(2), true).unwrap();
        t.set_hidden(RowId(2), true).unwrap();
        t.set_labeled(RowId(3), true).unwrap();
        t.set_color(RowId(4), Some([10, 20, 30])).unwrap();
        t.set_marker(RowId(4), Some(7)).unwrap();

        let json = to_string(&t).unwrap();
        let back: RowStateTable = from_str(&json).unwrap();
        assert_eq!(t, back);
        assert_eq!(back.get(RowId(4)).color(), Some([10, 20, 30]));
        assert_eq!(back.get(RowId(4)).marker(), Some(7));
    }

    #[test]
    fn serde_rejects_invariant_violation() {
        // Hand-crafted payload with selected + excluded.
        let json = r#"{"rows":[{"id":1,"flags":{"selected":true,"excluded":true,"hidden":false,"labeled":false,"color":null,"marker":null}}]}"#;
        assert!(from_str::<RowStateTable>(json).is_err());
    }
}
