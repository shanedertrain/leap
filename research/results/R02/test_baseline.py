"""Unittest baseline for R02 reference implementations (offline, stdlib)."""
import math
import os
import random
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from distributions import (
    normal_cdf, normal_pdf, chi_square_cdf, sample_mean_variance,
    regularized_incomplete_gamma_p,
)
from ols_qr_reference import ols_qr, designs_with_intercept


class TestNormal(unittest.TestCase):
    def test_cdf_known_values(self):
        self.assertAlmostEqual(normal_cdf(0.0), 0.5, places=12)
        self.assertAlmostEqual(normal_cdf(1.959963984540054), 0.975, places=6)
        self.assertAlmostEqual(normal_cdf(-1.959963984540054), 0.025, places=6)

    def test_pdf_peak_at_mean(self):
        self.assertAlmostEqual(normal_pdf(0.0), 1.0 / math.sqrt(2.0 * math.pi), places=12)
        self.assertLess(normal_pdf(2.0), normal_pdf(0.0))

    def test_pdf_cdf_consistent(self):
        # numerical integral of pdf approximates cdf difference
        h = 0.001
        lo, hi = -2.0, 2.0
        integ = sum(normal_pdf(lo + (i + 0.5) * h) * h for i in range(int((hi - lo) / h)))
        self.assertAlmostEqual(integ, normal_cdf(hi) - normal_cdf(lo), places=3)


class TestChiSquare(unittest.TestCase):
    def test_known_identities(self):
        # P(1/2, x) = erf(sqrt(x)) for all x >= 0 (documented identity)
        for x in [0.01, 0.5, 2.0, 9.0]:
            self.assertAlmostEqual(
                regularized_incomplete_gamma_p(0.5, x), math.erf(math.sqrt(x)), places=10)
        # P(1, x) = 1 - exp(-x)
        for x in [0.01, 1.0, 5.0]:
            self.assertAlmostEqual(regularized_incomplete_gamma_p(1.0, x), 1.0 - math.exp(-x), places=10)

    def test_chi_square_cdf_sums_to_one(self):
        self.assertAlmostEqual(chi_square_cdf(1e10, 3), 1.0, places=8)

    def test_extreme_tail_symmetry(self):
        # chi2 with 2 df is exponential(mean=2): CDF = 1 - exp(-x/2)
        for x in [0.5, 2.0, 8.0]:
            self.assertAlmostEqual(chi_square_cdf(x, 2), 1.0 - math.exp(-x / 2.0), places=10)


class TestStats(unittest.TestCase):
    def test_mean_variance(self):
        mean, var = sample_mean_variance([1.0, 2.0, 3.0, 4.0, 5.0], ddof=1)
        self.assertAlmostEqual(mean, 3.0, places=12)
        self.assertAlmostEqual(var, 2.5, places=12)


class TestOLS(unittest.TestCase):
    def test_simple_regression_matches_closed_form(self):
        random.seed(42)
        n = 30
        xs = [random.uniform(0, 1) for _ in range(n)]
        y = [2.0 + 1.5 * xi + random.gauss(0, 0.3) for xi in xs]
        X = designs_with_intercept([[xi] for xi in xs])
        res = ols_qr(y, X)
        mean_x, mean_y = sum(xs) / n, sum(y) / n
        b = sum((xi - mean_x) * (yi - mean_y) for xi, yi in zip(xs, y)) / sum((xi - mean_x) ** 2 for xi in xs)
        a = mean_y - b * mean_x
        self.assertAlmostEqual(res.beta[0], a, places=8)
        self.assertAlmostEqual(res.beta[1], b, places=8)
        # residuals orthogonal to design
        for j in range(2):
            s = sum(X[i][j] * res.residuals[i] for i in range(n))
            self.assertAlmostEqual(s, 0.0, places=6)

    def test_exact_fit_with_no_noise(self):
        xs = [0.0, 1.0, 2.0, 3.0, 4.0]
        y = [1.0 + 2.0 * xi for xi in xs]
        X = designs_with_intercept([[xi] for xi in xs])
        res = ols_qr(y, X)
        self.assertAlmostEqual(res.beta[0], 1.0, places=10)
        self.assertAlmostEqual(res.beta[1], 2.0, places=10)
        self.assertAlmostEqual(res.rss, 0.0, places=10)

    def test_rank_deficient_raises(self):
        X = [[1.0, 2.0], [1.0, 2.0], [1.0, 2.0]]
        y = [1.0, 2.0, 3.0]
        with self.assertRaises(ValueError):
            ols_qr(y, X)

    def test_dof_and_s2_consistency(self):
        random.seed(7)
        n = 20
        xs = [random.random() for _ in range(n)]
        y = [3.0 + 0.5 * xi + random.gauss(0, 1) for xi in xs]
        X = designs_with_intercept([[xi] for xi in xs])
        res = ols_qr(y, X)
        self.assertEqual(res.dof, n - 2)
        self.assertAlmostEqual(res.s2, res.rss / (n - 2), places=12)
        self.assertEqual(len(res.se), 2)
        self.assertTrue(all(se > 0 for se in res.se))


if __name__ == "__main__":
    unittest.main()
