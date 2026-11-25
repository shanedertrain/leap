//! Exact full-data rectangular brushing and f64-origin precision transform.
//!
//! Screen projection never uses raw values directly: large offsets
//! (e.g. `1e9 + 1e-6` or epoch-scale ns timestamps) are re-centered in f64
//! before any f32 cast so no precision collapse occurs. Brushing is exact
//! against the full f64 dataset and returns sorted, deduplicated [`RowId`]s.
//!
//! Contract:
//! - Selection is computed against original f64 coordinates, never f32.
//! - `tolerance` is a half-width expansion of the rectangle (a positive
//!   value widens each edge by `tolerance`).
//! - Rectangle edges are inclusive on both sides.

use leap_core::RowId;

/// A single data point in original f64 coordinates. Never stored as f32.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataPoint {
    pub row_id: RowId,
    pub x: f64,
    pub y: f64,
}

// ---------------------------------------------------------------------------
// f64-origin precision transform
// ---------------------------------------------------------------------------

/// Re-centers large offsets before f32 screen projection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OriginTransform {
    pub origin_x: f64,
    pub origin_y: f64,
}

impl OriginTransform {
    pub fn new(origin_x: f64, origin_y: f64) -> Self {
        Self {
            origin_x,
            origin_y,
        }
    }

    /// Subtract the x origin (f64 subtraction is exact for nearby values)
    /// then cast to f32.
    pub fn project_x_f32(&self, x: f64) -> f32 {
        (x - self.origin_x) as f32
    }

    /// Subtract the y origin (f64 subtraction is exact for nearby values)
    /// then cast to f32.
    pub fn project_y_f32(&self, y: f64) -> f32 {
        (y - self.origin_y) as f32
    }

    /// Subtract `origin_ns` from epoch-scale ns timestamps using integer
    /// subtraction (exact even beyond f64's 53-bit mantissa), then cast to f32.
    pub fn project_ns_timestamp_f32(ns: i64, origin_ns: i64) -> f32 {
        (ns - origin_ns) as f32
    }
}

// ---------------------------------------------------------------------------
// Exact rectangular brushing
// ---------------------------------------------------------------------------

/// Axis-aligned rectangle in original f64 coordinates. Edges inclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushRect {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

impl BrushRect {
    /// Construct a rectangle, normalizing inverted edges.
    pub fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        Self {
            x_min: x_min.min(x_max),
            x_max: x_min.max(x_max),
            y_min: y_min.min(y_max),
            y_max: y_min.max(y_max),
        }
    }
}

/// Exact full-data rectangular brush. Returns the sorted, deduplicated stable
/// [`RowId`]s whose original f64 coordinates fall inside the rectangle
/// (expanded by `tolerance` on each side). Non-finite coordinates never match.
pub fn brush_rows(points: &[DataPoint], rect: &BrushRect, tolerance: f64) -> Vec<RowId> {
    let tol = tolerance.max(0.0);
    let mut ids: Vec<RowId> = points
        .iter()
        .filter(|p| {
            p.x.is_finite()
                && p.y.is_finite()
                && p.x >= rect.x_min - tol
                && p.x <= rect.x_max + tol
                && p.y >= rect.y_min - tol
                && p.y <= rect.y_max + tol
        })
        .map(|p| p.row_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_points(n: usize, epoch_ns: i64, value_origin: f64) -> Vec<DataPoint> {
        // Deterministic LCG-derived synthetic data (no rand crate).
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        (0..n)
            .map(|i| {
                let frac = next();
                let ts = epoch_ns + (i as f64 * 1_000_000.0) as i64; // 1ms apart
                let x = ts as f64;
                let y = value_origin + 1e-6 + frac * 2e-6;
                DataPoint {
                    row_id: RowId(i as u64),
                    x,
                    y,
                }
            })
            .collect()
    }

    #[test]
    fn transform_keeps_tiny_deltas_at_1e9_offset() {
        let origin = 1e9;
        let t = OriginTransform::new(origin, origin);
        let a = t.project_x_f32(origin);
        let b = t.project_x_f32(origin + 1e-6);
        assert_eq!(a, 0.0);
        assert!(b > 0.0, "1e-6 delta at 1e9 origin must survive f32 projection");

        // Raw f32 cast would collapse the delta.
        assert_eq!(origin as f32, (origin + 1e-6) as f32);
    }

    #[test]
    fn transform_keeps_epoch_ns_deltas_precise() {
        let ns0 = 1_700_000_000_000_000_000i64;
        let f0 = OriginTransform::project_ns_timestamp_f32(ns0, ns0);
        let f1 = OriginTransform::project_ns_timestamp_f32(ns0 + 1, ns0);
        assert_eq!(f0, 0.0);
        assert_eq!(f1, 1.0);
        assert_eq!(ns0 as f32, (ns0 + 1) as f32); // raw f32 loses 1ns
    }

    #[test]
    fn brush_includes_boundary_points() {
        let rect = BrushRect::new(1.0, 2.0, 10.0, 20.0);
        let points = vec![
            DataPoint { row_id: RowId(1), x: 1.0, y: 10.0 }, // corner
            DataPoint { row_id: RowId(2), x: 2.0, y: 20.0 }, // corner
            DataPoint { row_id: RowId(3), x: 1.0, y: 20.0 }, // corner
            DataPoint { row_id: RowId(4), x: 2.0, y: 10.0 }, // corner
            DataPoint { row_id: RowId(5), x: 1.5, y: 15.0 }, // interior
            DataPoint { row_id: RowId(6), x: 0.999_999_999, y: 15.0 }, // outside
            DataPoint { row_id: RowId(7), x: 2.000_000_001, y: 15.0 }, // outside
        ];
        let ids = brush_rows(&points, &rect, 0.0);
        assert_eq!(ids, vec![RowId(1), RowId(2), RowId(3), RowId(4), RowId(5)]);
    }

    #[test]
    fn brush_normalizes_inverted_rect() {
        let rect = BrushRect::new(2.0, 1.0, 20.0, 10.0);
        assert_eq!(rect, BrushRect::new(1.0, 2.0, 10.0, 20.0));
        let points = vec![
            DataPoint { row_id: RowId(1), x: 1.5, y: 15.0 },
            DataPoint { row_id: RowId(2), x: 0.5, y: 15.0 },
        ];
        assert_eq!(brush_rows(&points, &rect, 0.0), vec![RowId(1)]);
    }

    #[test]
    fn brush_sorts_and_deduplicates() {
        let rect = BrushRect::new(0.0, 10.0, 0.0, 10.0);
        let points = vec![
            DataPoint { row_id: RowId(7), x: 1.0, y: 1.0 },
            DataPoint { row_id: RowId(3), x: 2.0, y: 2.0 },
            DataPoint { row_id: RowId(3), x: 3.0, y: 3.0 }, // duplicate id
            DataPoint { row_id: RowId(5), x: 4.0, y: 4.0 },
        ];
        assert_eq!(brush_rows(&points, &rect, 0.0), vec![RowId(3), RowId(5), RowId(7)]);
    }

    #[test]
    fn brush_excludes_non_finite_coordinates() {
        let rect = BrushRect::new(-1.0, 1.0, -1.0, 1.0);
        let points = vec![
            DataPoint { row_id: RowId(1), x: f64::NAN, y: 0.0 },
            DataPoint { row_id: RowId(2), x: f64::INFINITY, y: 0.0 },
            DataPoint { row_id: RowId(3), x: 0.0, y: f64::NEG_INFINITY },
            DataPoint { row_id: RowId(4), x: 0.0, y: 0.0 },
        ];
        assert_eq!(brush_rows(&points, &rect, 0.0), vec![RowId(4)]);
    }

    #[test]
    fn brush_applies_tolerance_expansion() {
        let rect = BrushRect::new(1.0, 2.0, 1.0, 2.0);
        let points = vec![
            DataPoint { row_id: RowId(1), x: 0.999_5, y: 1.5 },
            DataPoint { row_id: RowId(2), x: 2.000_5, y: 1.5 },
        ];
        assert!(brush_rows(&points, &rect, 0.0).is_empty());
        assert_eq!(
            brush_rows(&points, &rect, 1e-3),
            vec![RowId(1), RowId(2)]
        );
    }

    #[test]
    fn brush_100k_exact_match_vs_brute_force() {
        let n = 100_000;
        let points = synthetic_points(n, 1_700_000_000_000_000_000, 1e9);
        let rect = BrushRect::new(
            1_700_000_020_000_000_000.0,
            1_700_000_050_000_000_000.0,
            1e9 + 1.2e-6,
            1e9 + 1.8e-6,
        );
        let tol = 1e-12;
        let selected = brush_rows(&points, &rect, tol);

        let mut expected: Vec<RowId> = points
            .iter()
            .filter(|p| {
                p.x >= rect.x_min - tol
                    && p.x <= rect.x_max + tol
                    && p.y >= rect.y_min - tol
                    && p.y <= rect.y_max + tol
            })
            .map(|p| p.row_id)
            .collect();
        expected.sort_unstable();
        expected.dedup();

        assert_eq!(selected, expected);
        assert!(!selected.is_empty());
        let mut sorted = selected.clone();
        sorted.sort_unstable();
        assert_eq!(selected, sorted);
        let mut deduped = selected.clone();
        deduped.dedup();
        assert_eq!(selected, deduped);
    }
}
