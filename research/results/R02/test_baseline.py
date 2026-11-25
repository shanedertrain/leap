"""Unittest baseline for R02 reference implementations (offline, stdlib)."""
import json
import math
import pathlib
import random
import sys
import unittest

# Keep sibling imports from writing __pycache__ into the research tree: compiled
# artifacts are build output, not evidence, and must never be committed.
sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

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


class TestCandidateMatrix(unittest.TestCase):
    """Structural checks on the machine-readable per-method decision matrix.

    These encode the review finding that an earlier matrix listed the identical
    crate list for every method: each method must name realistic candidates and
    explicitly defer the crates that are not relevant to it.
    """

    @classmethod
    def setUpClass(cls):
        path = pathlib.Path(__file__).resolve().parent / "candidate_matrix.json"
        cls.matrix = json.loads(path.read_text(encoding="utf-8"))

    def test_every_method_has_candidates_and_deferrals(self):
        crates = set(self.matrix["crates"])
        for name, method in self.matrix["methods"].items():
            candidates = {c["crate"] for c in method["candidates"]}
            deferred = {d["crate"] for d in method["deferred"]}
            self.assertTrue(candidates, f"{name}: no candidates")
            self.assertTrue(deferred, f"{name}: nothing deferred (candidate list is not method-specific)")
            self.assertFalse(candidates & deferred, f"{name}: crate both candidate and deferred")
            self.assertTrue(candidates <= crates, f"{name}: unknown candidate crate")
            self.assertTrue(deferred <= crates, f"{name}: unknown deferred crate")
            self.assertLess(
                len(candidates), len(crates),
                f"{name}: every crate is a candidate, so the matrix is not method-specific")

    def test_status_labels_are_from_the_declared_set(self):
        allowed = set(self.matrix["status_labels"])
        self.assertIn("documented", allowed)
        self.assertIn("needs_online_audit", allowed)
        for name, crate in self.matrix["crates"].items():
            self.assertIn(crate["status"], allowed, f"{name}: bad crate status")
            self.assertEqual(crate["audit_status"], "needs_online_audit", f"{name}: offline audit status")
        for name, method in self.matrix["methods"].items():
            self.assertIn(method["decision_status"], self.matrix["allowed_decision_status"], name)
            for cand in method["candidates"]:
                self.assertIn(cand["status"], allowed, f"{name}/{cand['crate']}: bad status")
                self.assertEqual(cand["audit_status"], "needs_online_audit",
                                 f"{name}/{cand['crate']}: claim not yet audited")
                self.assertIn(cand["fit"], self.matrix["fit_levels"])

    def test_no_version_or_license_is_invented(self):
        for name, crate in self.matrix["crates"].items():
            self.assertEqual(crate["version"], "needs_online_audit", name)
            self.assertEqual(crate["license"], "needs_online_audit", name)

    def test_every_method_states_a_decision_and_blockers(self):
        for name, method in self.matrix["methods"].items():
            self.assertEqual(method["recommended_provider"], "not_decided", name)
            self.assertTrue(method["blocking_unknowns"], f"{name}: no blocking unknowns recorded")
            self.assertTrue(method["reference_implementation"], f"{name}: no reference stated")


if __name__ == "__main__":
    unittest.main()
