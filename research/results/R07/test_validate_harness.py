#!/usr/bin/env python3
"""Unittest suite for the R07 offline validation harness."""
import math
import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import validate_harness as vh


class TestTolerance(unittest.TestCase):
    def test_within_abs(self):
        self.assertTrue(vh.within(1.0, 1.0 + 1e-12, 1e-9, 0.0))
        self.assertFalse(vh.within(1.0, 2.0, 1e-9, 0.0))

    def test_within_nan_fails(self):
        self.assertFalse(vh.within(float("nan"), 1.0, 1.0, 1.0))


class TestSummaryStats(unittest.TestCase):
    def test_known_values(self):
        s = vh.summary_stats([1.0, 2.0, 3.0, 4.0, 5.0])
        self.assertEqual(s.n, 5)
        self.assertAlmostEqual(s.mean, 3.0, places=12)
        self.assertAlmostEqual(s.variance_population, 2.0, places=12)
        self.assertAlmostEqual(s.variance_sample, 2.5, places=12)
        self.assertEqual(s.median, 3.0)

    def test_empty_raises(self):
        with self.assertRaises(vh.NotEstimable):
            vh.summary_stats([])

    def test_nan_raises(self):
        with self.assertRaises(vh.InvalidInput):
            vh.summary_stats([1.0, float("nan")])

    def test_inf_raises(self):
        with self.assertRaises(vh.InvalidInput):
            vh.summary_stats([1.0, math.inf])


class TestOLS(unittest.TestCase):
    def test_exact_line(self):
        res = vh.ols_fit([[1.0], [2.0], [3.0]], [2.0, 4.0, 6.0])
        self.assertAlmostEqual(res.coefficients[0], 0.0, places=9)
        self.assertAlmostEqual(res.coefficients[1], 2.0, places=9)
        self.assertAlmostEqual(res.r_squared, 1.0, places=9)

    def test_collinear_columns_not_estimable(self):
        x = [[1.0, 2.0], [2.0, 4.0], [3.0, 6.0], [4.0, 8.0]]
        y = [1.0, 2.0, 3.0, 4.0]
        with self.assertRaises(vh.NotEstimable):
            vh.ols_fit(x, y)

    def test_constant_column_not_estimable(self):
        x = [[1.0, 5.0], [2.0, 5.0], [3.0, 5.0], [4.0, 5.0]]
        y = [1.0, 2.0, 3.0, 4.0]
        with self.assertRaises(vh.NotEstimable):
            vh.ols_fit(x, y)

    def test_nan_y_raises(self):
        with self.assertRaises(vh.InvalidInput):
            vh.ols_fit([[1.0], [2.0], [3.0]], [1.0, float("nan"), 3.0])

    def test_inf_x_raises(self):
        with self.assertRaises(vh.InvalidInput):
            vh.ols_fit([[1.0], [math.inf], [3.0]], [1.0, 2.0, 3.0])

    def test_shape_mismatch_raises(self):
        with self.assertRaises(vh.InvalidInput):
            vh.ols_fit([[1.0], [2.0]], [1.0, 2.0, 3.0])

    def test_empty_raises(self):
        with self.assertRaises(vh.NotEstimable):
            vh.ols_fit([], [])

    def test_extreme_scale_offset(self):
        res = vh.ols_fit(
            [[1e12 + 1.0], [1e12 + 2.0], [1e12 + 3.0]],
            [2.0, 4.0, 6.0],
        )
        self.assertAlmostEqual(res.coefficients[1], 2.0, places=6)
        self.assertAlmostEqual(res.r_squared, 1.0, places=6)

    def test_extreme_scale_naive_uncentered_demo(self):
        # Raw artifact for report.md/evidence: uncentered normal equations on the
        # same 1e12-offset data. The demo is not used for harness estimates.
        coef = vh.uncentered_ols_demo(
            [[1e12 + 1.0], [1e12 + 2.0], [1e12 + 3.0]],
            [2.0, 4.0, 6.0],
        )
        self.assertGreater(abs(coef[1] - 2.0), 1.0)

    def test_rank_computed_for_full_rank_design(self):
        x = [[1.0, 0.0], [2.0, 1.0], [3.0, 0.0], [4.0, 1.0]]
        y = [1.0, 2.0, 3.0, 4.5]
        res = vh.ols_fit(x, y)
        self.assertEqual(res.rank, 3)  # intercept + two independent predictors

    def test_more_predictors_than_rows(self):
        with self.assertRaises(vh.NotEstimable):
            vh.ols_fit([[1.0, 2.0], [3.0, 4.0]], [1.0, 2.0])


class TestFixtures(unittest.TestCase):
    def test_all_fixtures_pass(self):
        for r in vh.run_all():
            self.assertTrue(r["passed"], f"fixture {r['name']} failed: {r['details']}")


class TestRepoHygiene(unittest.TestCase):
    """Guard the R07 research deliverable against committed Python bytecode.

    Regression for the gate finding where __pycache__/*.pyc was tracked even
    though .gitignore listed __pycache__/ and *.py[cod]. Skipped when the test
    tree is not a git checkout (for example a source tarball).
    """

    def test_no_tracked_bytecode(self):
        repo_root = Path(__file__).resolve().parents[3]
        try:
            listed = subprocess.run(
                [
                    "git",
                    "-C",
                    str(repo_root),
                    "ls-files",
                    "--",
                    "research/results/R07/__pycache__",
                ],
                check=True,
                capture_output=True,
                text=True,
            ).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            self.skipTest("git unavailable or not a git checkout")
        self.assertEqual(listed, "", f"tracked Python bytecode: {listed}")


if __name__ == "__main__":
    unittest.main()
