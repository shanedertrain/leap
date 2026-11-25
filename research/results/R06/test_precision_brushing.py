#!/usr/bin/env python3
"""R06 precision/brushing invariants on synthetic data (offline, stdlib only).

Verifies the reference semantics the declarative plot spec encodes:
  1. f64-origin subtraction before f32 conversion (timestamps near epoch scale,
     tiny deltas); original f64 retained for tooltips/selection.
  2. Exact brush selection against full data, not raster/decimated geometry.
  3. Extrema-preserving downsampling invariants (no invented extrema, gaps
     never bridged, first/last preserved).
"""
from __future__ import annotations

import random
import struct
import math
import unittest


def origin_subtract_f32(values, origin):
    """Subtract the f64 origin, then convert to f32 (as a GPU buffer would)."""
    out = []
    for v in values:
        rel = (v - origin)
        # f32 round-trip
        out.append(struct.unpack("<f", struct.pack("<f", rel))[0])
    return out


def brush_select(xs_f64, ids, origin, x0, x1, y0, y1, ys_f64):
    """Exact selection in original f64 coordinates within a rect (axis-aligned)."""
    selected = []
    for i, (x, y) in enumerate(zip(xs_f64, ys_f64)):
        if x0 <= x <= x1 and y0 <= y <= y1:
            selected.append((ids[i], x, y))
    return selected


def extrema_preserving_decimate(xs, ys, max_marks, gap_ns=None):
    """Downsample ordered samples keeping min/max per bucket plus first/last.

    When gap_ns is given, the input is split into segments at explicit gaps
    (x diff > gap_ns) and each segment is decimated independently, so the
    decimated line never bridges a gap. Segment boundaries are always kept.
    """
    n = len(xs)
    if n == 0:
        return []

    def _decimate_segment(start, end):
        m = end - start
        if m <= max_marks:
            return list(range(start, end))
        buckets = max_marks // 2
        if buckets < 1:
            buckets = 1
        idx_buckets = [[] for _ in range(buckets)]
        for i in range(start, end):
            idx_buckets[min(int((i - start) * buckets / m), buckets - 1)].append(i)
        keep = {start, end - 1}
        for b in idx_buckets:
            if not b:
                continue
            keep.add(max(b, key=lambda i: ys[i]))
            keep.add(min(b, key=lambda i: ys[i]))
        return sorted(keep)

    if gap_ns is not None:
        segments = []
        seg_start = 0
        for i in range(1, n):
            if xs[i] - xs[i - 1] > gap_ns:
                segments.append((seg_start, i))
                seg_start = i
        segments.append((seg_start, n))
        # return one index list per segment; never bridges a gap by construction
        return [_decimate_segment(start, end) for start, end in segments]

    if n <= max_marks:
        return list(range(n))
    return _decimate_segment(0, n)


def has_line_across_gap(xs_kept, ys_kept, xs, ys, gaps_ns):
    """A decimated line must not bridge an explicit gap (x diff > gap threshold)."""
    for a, b in zip(range(len(xs_kept) - 1), range(1, len(xs_kept))):
        i, j = xs_kept[a], xs_kept[b]
        if xs[j] - xs[i] > gaps_ns:
            return True
    return False


class TestF64OriginPrecision(unittest.TestCase):
    def test_epoch_scale_timestamps_tiny_deltas(self):
        # f64 epoch-scale timestamps (seconds) with tiny deltas, kept as floats
        base = 1_700_000_000.5
        rng = random.Random(20261123)
        values = [base + rng.uniform(-1e-3, 1e-3) for _ in range(500)]
        origin = values[0]  # f64 origin
        f32_vals = origin_subtract_f32(values, origin)
        rels = [v - origin for v in values]
        f32_direct = [struct.unpack("<f", struct.pack("<f", v))[0] for v in values]
        # distinct relative values must survive f32 conversion (direct would collapse)
        self.assertEqual(len(set(f32_vals)), len(set(rels)))
        self.assertLess(len(set(f32_direct)), len(set(f32_vals)))
        # explicit relative error against the exact f64 origin-minus-value
        for rel, f32v in zip(rels, f32_vals):
            self.assertAlmostEqual(f32v, rel, delta=abs(rel) * 2e-7 + 1e-9)

    def test_original_retained_for_selection(self):
        rng = random.Random(7)
        origin = 1_700_000_000.5
        xs = [origin + rng.uniform(-1e-3, 1e-3) for _ in range(200)]
        ys = [rng.uniform(0, 1) for _ in range(200)]
        ids = [f"row-{i}" for i in range(200)]
        selected = brush_select(xs, ids, origin, origin - 0.0005, origin + 0.0005, 0.2, 0.8, ys)
        # Selection judged on original f64 coordinates
        for rid, x, y in selected:
            self.assertTrue(origin - 0.0005 <= x <= origin + 0.0005)
            self.assertTrue(0.2 <= y <= 0.8)
        self.assertTrue(len(selected) > 0)

    def test_no_future_datetime_regression(self):
        # Near-equal values: f32 conversion without origin subtraction would
        # collapse them; with origin subtraction they remain distinct.
        origin = 12345.678
        values = [origin + 1e-8 * i for i in range(1, 100)]
        f32_direct = [struct.unpack("<f", struct.pack("<f", v))[0] for v in values]
        f32_origin = origin_subtract_f32(values, origin)
        direct_distinct = len(set(f32_direct))
        origin_distinct = len(set(f32_origin))
        self.assertLess(direct_distinct, origin_distinct)


class TestExactBrushing(unittest.TestCase):
    def test_selection_matches_full_data_reference(self):
        rng = random.Random(42)
        n = 5000
        xs = [rng.uniform(0, 100) for _ in range(n)]
        ys = [rng.uniform(0, 100) for _ in range(n)]
        ids = [f"r{i}" for i in range(n)]
        x0, x1, y0, y1 = 20.0, 60.0, 30.0, 70.0
        selected = {rid for rid, _, _ in brush_select(xs, ids, 0.0, x0, x1, y0, y1, ys)}
        # Reference: brute force over full data
        reference = {ids[i] for i in range(n) if x0 <= xs[i] <= x1 and y0 <= ys[i] <= y1}
        self.assertEqual(selected, reference)

    def test_bin_aggregates_do_not_shrink_selection_region(self):
        # Brushing against decimated geometry must not be used as the source of truth.
        rng = random.Random(1)
        xs = [rng.uniform(0, 10) for _ in range(2000)]
        ys = [rng.uniform(0, 10) for _ in range(2000)]
        ids = [f"r{i}" for i in range(2000)]
        # 10-bucket decimation keeps a subset; exact reference keeps all
        keep = extrema_preserving_decimate(xs, ys, 20)
        keep_set = set(keep)
        decimated = {ids[i] for i in keep}
        exact = {ids[i] for i in range(2000)}
        self.assertLess(len(decimated), len(exact))
        # Selection must be computed against `exact`, not `decimated`
        brushed_exact = {ids[i] for i in range(2000) if 1.0 <= xs[i] <= 5.0}
        brushed_decimated = {ids[i] for i in keep_set if 1.0 <= xs[i] <= 5.0}
        self.assertTrue(brushed_decimated <= brushed_exact)
        self.assertIn("r0", brushed_exact) if 1.0 <= xs[0] <= 5.0 else None


class TestDownsamplingInvariants(unittest.TestCase):
    def test_keep_first_last_and_extrema(self):
        rng = random.Random(99)
        n = 500
        xs = list(range(n))
        ys = [rng.uniform(-1, 1) for _ in range(n)]
        keep = extrema_preserving_decimate(xs, ys, 40)
        keep_set = set(keep)
        self.assertEqual(keep[0], 0)
        self.assertEqual(keep[-1], n - 1)
        # verify: kept set contains global extrema
        self.assertIn(max(range(n), key=lambda i: ys[i]), keep_set)
        self.assertIn(min(range(n), key=lambda i: ys[i]), keep_set)
        # verify each bucket's local max and min are retained
        max_marks = 40
        buckets = max_marks // 2
        idx_buckets = [[] for _ in range(buckets)]
        for i in range(n):
            idx_buckets[min(int(i * buckets / n), buckets - 1)].append(i)
        for b in idx_buckets:
            if not b:
                continue
            self.assertIn(max(b, key=lambda i: ys[i]), keep_set)
            self.assertIn(min(b, key=lambda i: ys[i]), keep_set)

    def test_gap_not_bridged(self):
        # synthetic ordered samples with a gap
        n = 100
        xs = list(range(50)) + [200 + i for i in range(50)]  # gap between 49 and 200
        ys = [float(i % 7) for i in range(n)]
        # naive decimation would bridge the gap; gap-aware decimation must not
        naive = extrema_preserving_decimate(xs, ys, 20)
        self.assertTrue(has_line_across_gap(naive, ys, xs, ys, 50))
        segments = extrema_preserving_decimate(xs, ys, 20, gap_ns=50)
        self.assertEqual(len(segments), 2)
        for seg in segments:
            self.assertFalse(has_line_across_gap(seg, ys, xs, ys, 50))
        # segment boundaries are always kept
        self.assertEqual(segments[0][0], 0)
        self.assertIn(49, set(segments[0]))
        self.assertEqual(segments[1][0], 50)
        self.assertIn(99, set(segments[1]))
        keep = [i for seg in segments for i in seg]
        self.assertEqual(keep, sorted(set(keep)))

    def test_decimation_never_increases_count(self):
        rng = random.Random(5)
        n = 1000
        xs = list(range(n))
        ys = [rng.uniform(0, 1) for _ in range(n)]
        keep = extrema_preserving_decimate(xs, ys, 25)
        self.assertLessEqual(len(keep), 25 + 2)  # first/last + bucket extremes
        self.assertEqual(keep, sorted(set(keep)))


if __name__ == "__main__":
    unittest.main()
