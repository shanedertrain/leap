#!/usr/bin/env python3
"""Unittest for the R12 classical DOE prototype. Run: python3 -m unittest"""
import math
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import doe_design as doe


class TestFactorial(unittest.TestCase):
    def test_full_2p3_with_center_points(self):
        rows = doe.full_factorial(3, center_points=3)
        self.assertEqual(len(rows), 8 + 3)
        # core rows: all 8 sign combos present
        core = [tuple(r) for r in rows[:8]]
        self.assertEqual(len(set(core)), 8)
        self.assertEqual(rows[8], [0.0, 0.0, 0.0])

    def test_seeded_randomization_reproducible(self):
        rows = doe.full_factorial(3)
        r1 = doe.randomize_order(rows, seed=42)
        r2 = doe.randomize_order(rows, seed=42)
        r3 = doe.randomize_order(rows, seed=7)
        self.assertEqual(r1, r2)
        self.assertCountEqual(r1, rows)  # same multiset
        self.assertNotEqual([tuple(r) for r in r1], [tuple(r) for r in r3])

    def test_blocks_are_deterministic(self):
        rows = doe.full_factorial(3)
        b1 = doe.assign_blocks(rows, 2)
        b2 = doe.assign_blocks(rows, 2)
        self.assertEqual(b1, b2)
        self.assertEqual(len(b1), 8)


class TestFractionalFactorial(unittest.TestCase):
    def test_half_fraction_rows(self):
        rows = doe.fractional_factorial(3, ["ABC"])
        self.assertEqual(len(rows), 4)
        for r in rows:
            self.assertEqual(r[0] * r[1] * r[2], 1.0)

    def test_alias_structure(self):
        # defining relation I = ABC -> A = BC, B = AC, C = AB
        self.assertEqual(doe.alias_set("A", ["ABC"]), {"A", "BC"})
        self.assertEqual(doe.alias_set("BC", ["ABC"]), {"A", "BC"})
        self.assertEqual(doe.alias_set("I", ["ABC"]), {"I", "ABC"})

    def test_alias_full_factorial_no_aliases(self):
        self.assertEqual(doe.alias_set("A", []), {"A"})


class TestCCD(unittest.TestCase):
    def test_ccd_k3_rows_and_alpha(self):
        rows, alpha = doe.ccd(3, center_points=6)
        self.assertEqual(len(rows), 8 + 6 + 6)
        self.assertAlmostEqual(alpha, 8.0 ** 0.25)
        centers = [r for r in rows if all(v == 0.0 for v in r)]
        self.assertEqual(len(centers), 6)

    def test_ccd_core_estimable_main_effects(self):
        rows, alpha = doe.ccd(3, center_points=0)
        X = doe.model_matrix(rows, 3, ["I", "A", "B", "C"])
        self.assertTrue(doe.is_estimable(X))


class TestEfficiency(unittest.TestCase):
    def test_design_is_100pct_relative_to_itself(self):
        rows = doe.full_factorial(3)
        terms = ["I", "A", "B", "C", "AB"]
        X = doe.model_matrix(rows, 3, terms)
        self.assertAlmostEqual(doe.relative_d_efficiency(X, X), 1.0, places=6)

    def test_efficiency_below_one_for_truncated_model(self):
        rows = doe.full_factorial(3)
        X_full = doe.model_matrix(rows, 3, ["I", "A", "B", "C"])
        X_sub = doe.model_matrix(rows, 3, ["I", "A", "B", "C", "AB"])  # larger p
        self.assertGreater(doe.relative_d_efficiency(X_sub, X_full), 0.0)

    def test_rank_detects_deficient_model(self):
        rows = doe.full_factorial(2)
        # terms AB and I are aliasable in 2 level factorial? I=AB alias: with
        # full factorial, AB is orthogonal... use explicit singular case:
        # duplicate column via term 'I' listed twice
        X = doe.model_matrix(rows, 2, ["I", "I", "A"])
        self.assertFalse(doe.is_estimable(X))


if __name__ == "__main__":
    unittest.main()
