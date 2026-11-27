//! Compact bitset-backed row state storage (GPL-3.0-or-later).
//!
//! Stores per-row boolean flags (`selected`, `excluded`, `hidden`, `labeled`)
//! as dense 64-bit bitsets (0.5 bytes/row total, ~5 MB at 10M rows) and
//! optional per-row RGB color and marker glyph annotations in sparse maps.
//!
//! Enforces the ADR-0006 invariant on every mutation: a row is never both
//! `selected` and `excluded`.

use std::collections::{BTreeMap, HashSet};
use std::mem::size_of;

use crate::{LeapError, RowId, RowStateFlags, SelectionSet};

/// Compact bitset-backed storage for per-row state flags and sparse annotations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactRowStates {
    len: usize,
    selected: Vec<u64>,
    excluded: Vec<u64>,
    hidden: Vec<u64>,
    labeled: Vec<u64>,
    colors: BTreeMap<usize, [u8; 3]>,
    markers: BTreeMap<usize, u8>,
    generation: u64,
}

#[inline]
fn word_count(len: usize) -> usize {
    len.div_ceil(64)
}

#[inline]
fn get_bit(words: &[u64], idx: usize) -> bool {
    ((words[idx >> 6] >> (idx & 63)) & 1) != 0
}

#[inline]
fn set_bit(words: &mut [u64], idx: usize, value: bool) {
    let w = idx >> 6;
    let mask = 1u64 << (idx & 63);
    if value {
        words[w] |= mask;
    } else {
        words[w] &= !mask;
    }
}

#[inline]
fn mask_tail(words: &mut [u64], len: usize) {
    let rem = len & 63;
    if rem != 0
        && let Some(last) = words.last_mut()
    {
        *last &= (1u64 << rem) - 1;
    }
}

impl CompactRowStates {
    /// Create a fresh row-state store for `len` rows with all flags cleared.
    #[must_use]
    pub fn new(len: usize) -> Self {
        let words = word_count(len);
        Self {
            len,
            selected: vec![0u64; words],
            excluded: vec![0u64; words],
            hidden: vec![0u64; words],
            labeled: vec![0u64; words],
            colors: BTreeMap::new(),
            markers: BTreeMap::new(),
            generation: 0,
        }
    }

    /// Number of rows tracked.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no rows are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Monotonic counter incremented on every mutating operation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Resize the row-state store to `new_len` rows.
    ///
    /// Trailing bits above `new_len` are zero-masked and any sparse colors or
    /// markers at indices `>= new_len` are discarded.
    pub fn resize(&mut self, new_len: usize) {
        let new_words = word_count(new_len);
        self.selected.resize(new_words, 0);
        self.excluded.resize(new_words, 0);
        self.hidden.resize(new_words, 0);
        self.labeled.resize(new_words, 0);

        mask_tail(&mut self.selected, new_len);
        mask_tail(&mut self.excluded, new_len);
        mask_tail(&mut self.hidden, new_len);
        mask_tail(&mut self.labeled, new_len);

        if new_len < self.len {
            let _ = self.colors.split_off(&new_len);
            let _ = self.markers.split_off(&new_len);
        }

        self.len = new_len;
        self.bump_generation();
    }

    /// Materialize [`RowStateFlags`] for `idx` (defaults if out of bounds).
    #[must_use]
    pub fn get(&self, idx: usize) -> RowStateFlags {
        if idx >= self.len {
            return RowStateFlags::default();
        }
        RowStateFlags::new(
            get_bit(&self.selected, idx),
            get_bit(&self.excluded, idx),
            get_bit(&self.hidden, idx),
            get_bit(&self.labeled, idx),
            self.colors.get(&idx).copied(),
            self.markers.get(&idx).copied(),
        )
        .expect("CompactRowStates maintains the selected/excluded invariant")
    }

    /// Returns whether row `idx` is selected (`false` if out of bounds).
    #[must_use]
    #[inline]
    pub fn is_selected(&self, idx: usize) -> bool {
        idx < self.len && get_bit(&self.selected, idx)
    }

    /// Returns whether row `idx` is excluded (`false` if out of bounds).
    #[must_use]
    #[inline]
    pub fn is_excluded(&self, idx: usize) -> bool {
        idx < self.len && get_bit(&self.excluded, idx)
    }

    /// Returns whether row `idx` is hidden (`false` if out of bounds).
    #[must_use]
    #[inline]
    pub fn is_hidden(&self, idx: usize) -> bool {
        idx < self.len && get_bit(&self.hidden, idx)
    }

    /// Returns whether row `idx` is labeled (`false` if out of bounds).
    #[must_use]
    #[inline]
    pub fn is_labeled(&self, idx: usize) -> bool {
        idx < self.len && get_bit(&self.labeled, idx)
    }

    /// Optional RGB color annotation for row `idx`.
    #[must_use]
    #[inline]
    pub fn color(&self, idx: usize) -> Option<[u8; 3]> {
        if idx >= self.len {
            return None;
        }
        self.colors.get(&idx).copied()
    }

    /// Optional marker glyph index for row `idx`.
    #[must_use]
    #[inline]
    pub fn marker(&self, idx: usize) -> Option<u8> {
        if idx >= self.len {
            return None;
        }
        self.markers.get(&idx).copied()
    }

    /// Set the `selected` flag for `idx`.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `idx >= self.len()` or if `v` is
    /// `true` while row `idx` is excluded.
    pub fn set_selected(&mut self, idx: usize, v: bool) -> Result<(), LeapError> {
        if idx >= self.len {
            return Err(LeapError::InvalidInput(format!(
                "row index {idx} out of bounds (len {})",
                self.len
            )));
        }
        if v && get_bit(&self.excluded, idx) {
            return Err(LeapError::InvalidInput(format!(
                "row {idx} is excluded; unexclude it before selecting"
            )));
        }
        set_bit(&mut self.selected, idx, v);
        self.bump_generation();
        Ok(())
    }

    /// Set the `excluded` flag for `idx`.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `idx >= self.len()` or if `v` is
    /// `true` while row `idx` is selected.
    pub fn set_excluded(&mut self, idx: usize, v: bool) -> Result<(), LeapError> {
        if idx >= self.len {
            return Err(LeapError::InvalidInput(format!(
                "row index {idx} out of bounds (len {})",
                self.len
            )));
        }
        if v && get_bit(&self.selected, idx) {
            return Err(LeapError::InvalidInput(format!(
                "row {idx} is selected; deselect it before excluding"
            )));
        }
        set_bit(&mut self.excluded, idx, v);
        self.bump_generation();
        Ok(())
    }

    /// Set the `hidden` flag for `idx` (no-op if out of bounds).
    pub fn set_hidden(&mut self, idx: usize, v: bool) {
        if idx >= self.len {
            return;
        }
        set_bit(&mut self.hidden, idx, v);
        self.bump_generation();
    }

    /// Set the `labeled` flag for `idx` (no-op if out of bounds).
    pub fn set_labeled(&mut self, idx: usize, v: bool) {
        if idx >= self.len {
            return;
        }
        set_bit(&mut self.labeled, idx, v);
        self.bump_generation();
    }

    /// Set or clear the optional RGB color annotation for `idx` (no-op if out of bounds).
    pub fn set_color(&mut self, idx: usize, c: Option<[u8; 3]>) {
        if idx >= self.len {
            return;
        }
        match c {
            Some(rgb) => {
                self.colors.insert(idx, rgb);
            }
            None => {
                self.colors.remove(&idx);
            }
        }
        self.bump_generation();
    }

    /// Set or clear the optional marker glyph index for `idx` (no-op if out of bounds).
    pub fn set_marker(&mut self, idx: usize, m: Option<u8>) {
        if idx >= self.len {
            return;
        }
        match m {
            Some(glyph) => {
                self.markers.insert(idx, glyph);
            }
            None => {
                self.markers.remove(&idx);
            }
        }
        self.bump_generation();
    }

    /// Replace all flags and annotations for `idx`.
    ///
    /// # Errors
    /// Returns [`LeapError::InvalidInput`] if `idx >= self.len()` or if `f`
    /// violates the selected/excluded invariant.
    pub fn set_flags(&mut self, idx: usize, f: RowStateFlags) -> Result<(), LeapError> {
        f.validate()?;
        if idx >= self.len {
            return Err(LeapError::InvalidInput(format!(
                "row index {idx} out of bounds (len {})",
                self.len
            )));
        }
        set_bit(&mut self.selected, idx, f.is_selected());
        set_bit(&mut self.excluded, idx, f.is_excluded());
        set_bit(&mut self.hidden, idx, f.is_hidden());
        set_bit(&mut self.labeled, idx, f.is_labeled());
        match f.color() {
            Some(rgb) => {
                self.colors.insert(idx, rgb);
            }
            None => {
                self.colors.remove(&idx);
            }
        }
        match f.marker() {
            Some(glyph) => {
                self.markers.insert(idx, glyph);
            }
            None => {
                self.markers.remove(&idx);
            }
        }
        self.bump_generation();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Fast population-count aggregates
    // -----------------------------------------------------------------------

    /// Count of selected rows using hardware `POPCNT` across 64-bit words.
    #[must_use]
    pub fn selected_count(&self) -> usize {
        self.selected.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Count of excluded rows using hardware `POPCNT` across 64-bit words.
    #[must_use]
    pub fn excluded_count(&self) -> usize {
        self.excluded.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Count of hidden rows using hardware `POPCNT` across 64-bit words.
    #[must_use]
    pub fn hidden_count(&self) -> usize {
        self.hidden.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Count of labeled rows using hardware `POPCNT` across 64-bit words.
    #[must_use]
    pub fn labeled_count(&self) -> usize {
        self.labeled.iter().map(|w| w.count_ones() as usize).sum()
    }

    // -----------------------------------------------------------------------
    // Bulk bitwise operations — O(N / 64)
    // -----------------------------------------------------------------------

    /// Clear `selected` across all rows.
    pub fn clear_selected(&mut self) {
        self.selected.fill(0);
        self.bump_generation();
    }

    /// Clear `excluded` across all rows.
    pub fn clear_excluded(&mut self) {
        self.excluded.fill(0);
        self.bump_generation();
    }

    /// Clear `hidden` across all rows.
    pub fn clear_hidden(&mut self) {
        self.hidden.fill(0);
        self.bump_generation();
    }

    /// Clear `labeled` across all rows.
    pub fn clear_labeled(&mut self) {
        self.labeled.fill(0);
        self.bump_generation();
    }

    /// Clear all boolean flags and sparse annotations across all rows.
    pub fn clear_all(&mut self) {
        self.selected.fill(0);
        self.excluded.fill(0);
        self.hidden.fill(0);
        self.labeled.fill(0);
        self.colors.clear();
        self.markers.clear();
        self.bump_generation();
    }

    /// Exclude all currently selected rows and clear their selection bits so
    /// the selected/excluded invariant holds.
    pub fn exclude_selected(&mut self) {
        for (ex, sel) in self.excluded.iter_mut().zip(self.selected.iter_mut()) {
            *ex |= *sel;
            *sel = 0;
        }
        self.bump_generation();
    }

    /// Mark all currently selected rows as hidden.
    pub fn hide_selected(&mut self) {
        for (hid, sel) in self.hidden.iter_mut().zip(self.selected.iter()) {
            *hid |= *sel;
        }
        self.bump_generation();
    }

    /// Mark all currently selected rows as labeled.
    pub fn label_selected(&mut self) {
        for (lab, sel) in self.labeled.iter_mut().zip(self.selected.iter()) {
            *lab |= *sel;
        }
        self.bump_generation();
    }

    /// Invert the selection among all non-excluded rows, masking trailing bits.
    pub fn invert_selected(&mut self) {
        for (sel, &ex) in self.selected.iter_mut().zip(self.excluded.iter()) {
            *sel = (!*sel) & (!ex);
        }
        mask_tail(&mut self.selected, self.len);
        self.bump_generation();
    }

    /// Select all non-excluded rows in the inclusive range `[min(from, to)..=max(from, to)]`.
    pub fn select_range(&mut self, from: usize, to: usize) {
        if self.len == 0 {
            return;
        }
        let lo = from.min(to);
        if lo >= self.len {
            return;
        }
        let hi = from.max(to).min(self.len - 1);
        let first_word = lo >> 6;
        let last_word = hi >> 6;
        let first_mask = !0u64 << (lo & 63);
        let last_mask = !0u64 >> (63 - (hi & 63));

        if first_word == last_word {
            let mask = first_mask & last_mask;
            self.selected[first_word] |= mask & !self.excluded[first_word];
        } else {
            self.selected[first_word] |= first_mask & !self.excluded[first_word];
            for w in (first_word + 1)..last_word {
                self.selected[w] |= !self.excluded[w];
            }
            self.selected[last_word] |= last_mask & !self.excluded[last_word];
        }
        self.bump_generation();
    }

    // -----------------------------------------------------------------------
    // SelectionSet / Vec interop & low-level accessors
    // -----------------------------------------------------------------------

    /// Replace the `selected` bitset from a [`SelectionSet`] given per-row IDs.
    ///
    /// Excluded rows are never selected. When `ids[i] == i as u64` for all
    /// rows, uses an O(|sel|) lookup path instead of scanning with O(log |sel|)
    /// lookups per row.
    pub fn apply_selection_set(&mut self, sel: &SelectionSet, ids: &[u64]) {
        self.selected.fill(0);
        let n = self.len.min(ids.len());
        if sel.is_empty() || n == 0 {
            self.bump_generation();
            return;
        }

        let is_identity = ids[0] == 0
            && ids[n - 1] == (n - 1) as u64
            && ids[..n].iter().enumerate().all(|(i, &id)| id == i as u64);

        if is_identity {
            for RowId(id) in sel.iter() {
                if let Ok(idx) = usize::try_from(id)
                    && idx < n
                    && !get_bit(&self.excluded, idx)
                {
                    set_bit(&mut self.selected, idx, true);
                }
            }
        } else if sel.len() <= 16 {
            for (idx, &id) in ids[..n].iter().enumerate() {
                if sel.contains(RowId(id)) && !get_bit(&self.excluded, idx) {
                    set_bit(&mut self.selected, idx, true);
                }
            }
        } else {
            let lookup: HashSet<u64> = sel.iter().map(|r| r.0).collect();
            for (idx, &id) in ids[..n].iter().enumerate() {
                if lookup.contains(&id) && !get_bit(&self.excluded, idx) {
                    set_bit(&mut self.selected, idx, true);
                }
            }
        }

        self.bump_generation();
    }

    /// Build a [`SelectionSet`] from the `selected` bitset and per-row IDs.
    ///
    /// Iterates set bits via `trailing_zeros()`, taking O(N/64 + |sel|) time.
    #[must_use]
    pub fn to_selection_set(&self, ids: &[u64]) -> SelectionSet {
        let n = self.len.min(ids.len());
        if n == 0 {
            return SelectionSet::new();
        }
        let full_words = n / 64;
        let rem = n & 63;
        let words_to_scan = word_count(n);
        let mut selected_ids = Vec::new();

        for (w_idx, &word) in self.selected.iter().enumerate().take(words_to_scan) {
            let mut w = word;
            if w_idx == full_words && rem != 0 {
                w &= (1u64 << rem) - 1;
            }
            let base = w_idx << 6;
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                selected_ids.push(RowId(ids[base + tz]));
                w &= w - 1;
            }
        }

        SelectionSet::from_ids(selected_ids)
    }

    /// Construct a [`CompactRowStates`] from a slice of [`RowStateFlags`].
    #[must_use]
    pub fn from_vec(flags: &[RowStateFlags]) -> Self {
        let mut out = Self::new(flags.len());
        for (idx, f) in flags.iter().enumerate() {
            let excl = f.is_excluded();
            let sel = f.is_selected() && !excl;
            if sel {
                set_bit(&mut out.selected, idx, true);
            }
            if excl {
                set_bit(&mut out.excluded, idx, true);
            }
            if f.is_hidden() {
                set_bit(&mut out.hidden, idx, true);
            }
            if f.is_labeled() {
                set_bit(&mut out.labeled, idx, true);
            }
            if let Some(c) = f.color() {
                out.colors.insert(idx, c);
            }
            if let Some(m) = f.marker() {
                out.markers.insert(idx, m);
            }
        }
        out
    }

    /// Materialize a `Vec<RowStateFlags>` of length `self.len()`.
    #[must_use]
    pub fn to_vec(&self) -> Vec<RowStateFlags> {
        (0..self.len).map(|idx| self.get(idx)).collect()
    }

    /// Raw 64-bit word slice for the `selected` bitset.
    #[must_use]
    pub fn selected_words(&self) -> &[u64] {
        &self.selected
    }

    /// Raw 64-bit word slice for the `excluded` bitset.
    #[must_use]
    pub fn excluded_words(&self) -> &[u64] {
        &self.excluded
    }

    /// Raw 64-bit word slice for the `hidden` bitset.
    #[must_use]
    pub fn hidden_words(&self) -> &[u64] {
        &self.hidden
    }

    /// Raw 64-bit word slice for the `labeled` bitset.
    #[must_use]
    pub fn labeled_words(&self) -> &[u64] {
        &self.labeled
    }

    /// Borrow the sparse per-row RGB color map.
    #[must_use]
    pub fn sparse_colors(&self) -> &BTreeMap<usize, [u8; 3]> {
        &self.colors
    }

    /// Borrow the sparse per-row marker glyph map.
    #[must_use]
    pub fn sparse_markers(&self) -> &BTreeMap<usize, u8> {
        &self.markers
    }

    /// Estimated heap memory consumption in bytes.
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> usize {
        let bitsets = (self.selected.capacity()
            + self.excluded.capacity()
            + self.hidden.capacity()
            + self.labeled.capacity())
            * size_of::<u64>();
        let colors = self.colors.len() * (size_of::<usize>() + size_of::<[u8; 3]>() + 16);
        let markers = self.markers.len() * (size_of::<usize>() + size_of::<u8>() + 16);
        bitsets + colors + markers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invariant_enforced_on_setters() {
        let mut s = CompactRowStates::new(10);
        assert_eq!(s.generation(), 0);

        s.set_selected(3, true).unwrap();
        assert!(s.is_selected(3));
        assert!(!s.is_excluded(3));
        assert!(s.set_excluded(3, true).is_err());
        assert!(s.is_selected(3));
        assert!(!s.is_excluded(3));

        s.set_excluded(5, true).unwrap();
        assert!(s.set_selected(5, true).is_err());
        assert!(s.is_excluded(5));
        assert!(!s.is_selected(5));

        // Out-of-bounds fallible setters return Err.
        assert!(s.set_selected(10, true).is_err());
        assert!(s.set_excluded(10, true).is_err());
        assert!(s.set_flags(10, RowStateFlags::default()).is_err());
    }

    #[test]
    fn resize_masks_trailing_bits_and_prunes_sparse_maps() {
        let mut s = CompactRowStates::new(130);
        s.select_range(0, 129);
        assert_eq!(s.selected_count(), 130);
        s.set_color(10, Some([1, 2, 3]));
        s.set_color(100, Some([4, 5, 6]));
        s.set_marker(10, Some(1));
        s.set_marker(129, Some(7));

        // Shrink inside a 64-bit word boundary (70 leaves 58 trailing bits in word 1).
        s.resize(70);
        assert_eq!(s.len(), 70);
        assert_eq!(s.selected_count(), 70);
        assert_eq!(s.color(10), Some([1, 2, 3]));
        assert_eq!(s.color(100), None);
        assert_eq!(s.sparse_colors().len(), 1);
        assert_eq!(s.marker(10), Some(1));
        assert_eq!(s.marker(129), None);
        assert_eq!(s.sparse_markers().len(), 1);

        // Grow back: previously masked trailing bits must stay 0!
        s.resize(130);
        assert_eq!(s.selected_count(), 70);
        assert!(!s.is_selected(70));
        assert!(!s.is_selected(129));
    }

    #[test]
    fn bulk_operations_and_popcount() {
        let mut s = CompactRowStates::new(200);
        s.set_excluded(0, true).unwrap();
        s.set_excluded(64, true).unwrap();
        s.set_excluded(199, true).unwrap();

        // select_range across multiple words skips excluded rows.
        s.select_range(150, 0);
        assert_eq!(s.selected_count(), 149); // 0..=150 is 151 rows minus rows 0 and 64
        assert!(!s.is_selected(0));
        assert!(!s.is_selected(64));
        assert!(s.is_selected(1));
        assert!(s.is_selected(150));
        assert!(!s.is_selected(151));

        // hide_selected & label_selected
        s.hide_selected();
        s.label_selected();
        assert_eq!(s.hidden_count(), 149);
        assert_eq!(s.labeled_count(), 149);

        // invert_selected skips excluded rows and masks trailing bits above 200
        s.invert_selected();
        // Rows 151..=198 (48 rows) should now be selected; 199 is excluded.
        assert_eq!(s.selected_count(), 48);
        assert!(!s.is_selected(1));
        assert!(s.is_selected(151));
        assert!(s.is_selected(198));
        assert!(!s.is_selected(199));

        // exclude_selected moves selected -> excluded and clears selected
        s.exclude_selected();
        assert_eq!(s.selected_count(), 0);
        assert_eq!(s.excluded_count(), 3 + 48);

        // Verify invariant globally: no word has overlapping bits.
        for (&sel, &ex) in s.selected_words().iter().zip(s.excluded_words().iter()) {
            assert_eq!(sel & ex, 0);
        }

        s.clear_hidden();
        assert_eq!(s.hidden_count(), 0);
        s.clear_labeled();
        assert_eq!(s.labeled_count(), 0);
        s.clear_excluded();
        assert_eq!(s.excluded_count(), 0);

        s.set_color(5, Some([9, 8, 7]));
        s.set_marker(5, Some(2));
        s.select_range(10, 20);
        s.clear_all();
        assert_eq!(s.selected_count(), 0);
        assert!(s.sparse_colors().is_empty());
        assert!(s.sparse_markers().is_empty());
    }

    #[test]
    fn selection_set_interop_identity_and_non_identity() {
        let n = 500;
        let identity_ids: Vec<u64> = (0..n as u64).collect();
        let mut s = CompactRowStates::new(n);
        s.set_excluded(10, true).unwrap();

        let sel = SelectionSet::from_ids([RowId(0), RowId(10), RowId(63), RowId(64), RowId(499), RowId(9999)]);
        s.apply_selection_set(&sel, &identity_ids);
        // Row 10 is excluded, 9999 is out of range -> 4 selected.
        assert_eq!(s.selected_count(), 4);
        assert!(!s.is_selected(10));
        let back = s.to_selection_set(&identity_ids);
        assert_eq!(
            back,
            SelectionSet::from_ids([RowId(0), RowId(63), RowId(64), RowId(499)])
        );

        // Non-identity IDs (both small <= 16 and large > 16 SelectionSets)
        let custom_ids: Vec<u64> = (0..n as u64).map(|i| 1000 + i * 3).collect();
        let big_sel = SelectionSet::from_ids((0..50u64).map(|i| RowId(1000 + i * 3)));
        s.apply_selection_set(&big_sel, &custom_ids);
        assert_eq!(s.selected_count(), 49); // row 10 is excluded
        assert!(!s.is_selected(10));
        let back_custom = s.to_selection_set(&custom_ids);
        assert_eq!(back_custom.len(), 49);
        assert!(!back_custom.contains(RowId(custom_ids[10])));
        assert!(back_custom.contains(RowId(custom_ids[0])));
        assert!(back_custom.contains(RowId(custom_ids[49])));
    }

    #[test]
    fn from_vec_to_vec_roundtrip_and_memory_budget() {
        let flags = vec![
            RowStateFlags::new(true, false, false, true, Some([10, 20, 30]), Some(4)).unwrap(),
            RowStateFlags::new(false, true, true, false, None, None).unwrap(),
            RowStateFlags::default(),
        ];
        let compact = CompactRowStates::from_vec(&flags);
        assert_eq!(compact.to_vec(), flags);
        assert_eq!(compact.selected_count(), 1);
        assert_eq!(compact.excluded_count(), 1);
        assert_eq!(compact.hidden_count(), 1);
        assert_eq!(compact.labeled_count(), 1);

        // Memory footprint check: 1M rows should use ~500 KB (~0.5 bytes/row).
        let big = CompactRowStates::new(1_000_000);
        let bytes = big.estimated_heap_bytes();
        assert!(
            bytes <= 600_000,
            "expected ~500 KB for 1M rows, got {bytes} bytes"
        );
    }

    #[test]
    fn generation_increments_on_mutations() {
        let mut s = CompactRowStates::new(8);
        let mut g = s.generation();
        s.set_selected(0, true).unwrap();
        assert!(s.generation() > g);
        g = s.generation();
        s.set_hidden(1, true);
        assert!(s.generation() > g);
        g = s.generation();
        s.set_labeled(2, true);
        assert!(s.generation() > g);
        g = s.generation();
        s.set_color(3, Some([1, 2, 3]));
        assert!(s.generation() > g);
        g = s.generation();
        s.set_marker(3, Some(5));
        assert!(s.generation() > g);
        g = s.generation();
        s.clear_selected();
        assert!(s.generation() > g);
    }
}
