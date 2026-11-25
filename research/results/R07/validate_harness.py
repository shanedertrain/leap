#!/usr/bin/env python3
"""Offline statistical validation harness for R07 (pure stdlib, no network).

Provides:
  - summary statistics oracle
  - small OLS oracle (normal equations + partial pivoting, documented as
    prototype-only, NOT a production estimator)
  - tolerance checking (abs(a-e) <= atol + rtol*abs(e))
  - embedded analytic/documented fixtures (labeled; no invented NIST values)

Fixtures marked "analytic_documented" are hand-derivable closed-form values.
Fixtures marked "prototype_tested" were computed by this harness only and are
NOT independently verified. NIST StRD certified values require online fetch
and are explicitly DEFERRED (see report.md).
"""
from __future__ import annotations

import math
from dataclasses import dataclass, field
from typing import Sequence


class NotEstimable(Exception):
    """Raised when an estimate cannot be produced (rank deficiency, empty, etc.)."""


class InvalidInput(ValueError):
    """Raised for NaN/Inf/malformed inputs."""


def _check_finite_scalars(values: Sequence[float], name: str) -> None:
    for v in values:
        if isinstance(v, bool) or not isinstance(v, (int, float)):
            raise InvalidInput(f"{name}: non-numeric value {v!r}")
        if math.isnan(v) or math.isinf(v):
            raise InvalidInput(f"{name}: non-finite value {v!r}")


def within(actual: float, expected: float, atol: float, rtol: float) -> bool:
    if math.isnan(actual) or math.isnan(expected):
        return False
    return abs(actual - expected) <= atol + rtol * abs(expected)


@dataclass(frozen=True)
class SummaryStats:
    n: int
    mean: float
    variance_sample: float
    variance_population: float
    std_sample: float
    median: float
    min: float
    max: float


def summary_stats(values: Sequence[float]) -> SummaryStats:
    if len(values) == 0:
        raise NotEstimable("empty dataset")
    _check_finite_scalars(values, "values")
    n = len(values)
    mean = math.fsum(values) / n
    var_pop = math.fsum((v - mean) ** 2 for v in values) / n
    var_sample = (math.fsum((v - mean) ** 2 for v in values) / (n - 1)) if n > 1 else float("nan")
    sv = sorted(values)
    if n % 2 == 1:
        median = sv[n // 2]
    else:
        median = (sv[n // 2 - 1] + sv[n // 2]) / 2.0
    return SummaryStats(
        n=n,
        mean=mean,
        variance_sample=var_sample,
        variance_population=var_pop,
        std_sample=math.sqrt(var_sample) if n > 1 else float("nan"),
        median=median,
        min=sv[0],
        max=sv[-1],
    )


def _solve_linear(a: list[list[float]], b: list[float]) -> list[float]:
    """Gaussian elimination with partial pivoting. Raises NotEstimable on singular."""
    n = len(a)
    m = [row[:] + [b[i]] for i, row in enumerate(a)]
    for col in range(n):
        pivot = max(range(col, n), key=lambda r: abs(m[r][col]))
        if abs(m[pivot][col]) < 1e-300:
            raise NotEstimable("singular matrix (rank deficient)")
        if pivot != col:
            m[col], m[pivot] = m[pivot], m[col]
        for row in range(col + 1, n):
            factor = m[row][col] / m[col][col]
            for j in range(col, n + 1):
                m[row][j] -= factor * m[col][j]
    x = [0.0] * n
    for i in range(n - 1, -1, -1):
        s = m[i][n] - sum(m[i][j] * x[j] for j in range(i + 1, n))
        x[i] = s / m[i][i]
    return x


@dataclass(frozen=True)
class OLSResult:
    coefficients: list[float]  # [intercept, slope1, ...]
    residuals: list[float]
    r_squared: float
    n: int
    rank: int


def ols_fit(x: Sequence[Sequence[float]], y: Sequence[float]) -> OLSResult:
    """Ordinary least squares with intercept, design matrix [1, x1, x2, ...].

    Prototype-grade: normal equations with partial pivoting. NOT a production
    estimator (no SVD/QR; see report.md limitations). Raises NotEstimable for
    rank deficiency and InvalidInput for non-finite or shape-mismatched data.
    """
    n = len(y)
    if n == 0:
        raise NotEstimable("empty dataset")
    _check_finite_scalars(y, "y")
    if len(x) != n:
        raise InvalidInput("x and y length mismatch")
    k = len(x[0])
    if k == 0:
        raise InvalidInput("need at least one predictor")
    for row in x:
        if len(row) != k:
            raise InvalidInput("ragged design matrix")
        _check_finite_scalars(row, "x")
    if n <= k:
        raise NotEstimable("not enough rows for predictors")
    # constant/zero-variance predictor columns make normal equations singular
    for j in range(k):
        col = [row[j] for row in x]
        if math.fsum(col) == 0.0 and math.fsum(c * c for c in col) == 0.0:
            pass  # zero column; singular check below will catch it
        if max(col) == min(col):
            raise NotEstimable(f"constant predictor column {j}")
    # Stable centering: fit on demeaned predictors (documented convention;
    # normal equations on uncentered large-offset data lose precision).
    col_means = [math.fsum(row[j] for row in x) / n for j in range(k)]
    y_mean = math.fsum(y) / n
    xc = [[row[j] - col_means[j] for j in range(k)] for row in x]
    yc = [v - y_mean for v in y]
    xtx = [[0.0] * k for _ in range(k)]
    xty = [0.0] * k
    for i in range(n):
        for a in range(k):
            xty[a] += xc[i][a] * yc[i]
            for b in range(k):
                xtx[a][b] += xc[i][a] * xc[i][b]
    slopes = _solve_linear(xtx, xty)
    intercept = y_mean - sum(slopes[j] * col_means[j] for j in range(k))
    coef = [intercept] + slopes
    residuals = [y[i] - (intercept + sum(slopes[j] * x[i][j] for j in range(k))) for i in range(n)]
    ss_tot = math.fsum((v - y_mean) ** 2 for v in y)
    ss_res = math.fsum(r * r for r in residuals)
    r_squared = 1.0 - ss_res / ss_tot if ss_tot > 0 else 1.0
    return OLSResult(coefficients=coef, residuals=residuals, r_squared=r_squared, n=n, rank=k + 1)


# ------------------------- embedded fixtures -------------------------
# Analytic expectations were hand-derived from closed-form definitions; they are
# documented analytic values, not NIST StRD certified numbers.

FIXTURES = [
    {
        "name": "exact_line_3pt",
        "provenance": "analytic_documented",
        "kind": "ols",
        "x": [[1.0], [2.0], [3.0]],
        "y": [2.0, 4.0, 6.0],
        "expected": {"coefficients": [0.0, 2.0], "r_squared": 1.0},
        "atol": 1e-12,
        "rtol": 1e-9,
    },
    {
        "name": "exact_line_4pt_offset",
        "provenance": "analytic_documented",
        "kind": "ols",
        "x": [[1.0], [2.0], [3.0], [4.0]],
        "y": [5.0, 7.0, 9.0, 11.0],
        "expected": {"coefficients": [3.0, 2.0], "r_squared": 1.0},
        "atol": 1e-12,
        "rtol": 1e-9,
    },
    {
        "name": "extreme_scale_offset",
        "provenance": "analytic_documented",
        "kind": "ols",
        "x": [[1e12 + 1.0], [1e12 + 2.0], [1e12 + 3.0]],
        "y": [2.0, 4.0, 6.0],
        "expected": {"coefficients": [-2e12, 2.0], "r_squared": 1.0},
        "atol": 1e-6,
        "rtol": 1e-9,
    },
    {
        "name": "summary_stats_1_to_5",
        "provenance": "analytic_documented",
        "kind": "summary",
        "values": [1.0, 2.0, 3.0, 4.0, 5.0],
        "expected": {
            "n": 5,
            "mean": 3.0,
            "variance_population": 2.0,
            "variance_sample": 2.5,
            "median": 3.0,
            "min": 1.0,
            "max": 5.0,
        },
        "atol": 1e-12,
        "rtol": 1e-9,
    },
]


def run_fixture(fixture: dict) -> dict:
    """Run one fixture; returns {passed, details}. Never raises on tolerance mismatch."""
    atol, rtol = fixture["atol"], fixture["rtol"]
    details = {}
    ok = True
    if fixture["kind"] == "ols":
        res = ols_fit(fixture["x"], fixture["y"])
        exp = fixture["expected"]
        for i, (a, e) in enumerate(zip(res.coefficients, exp["coefficients"])):
            passed = within(a, e, atol, rtol)
            details[f"coefficients[{i}]"] = {"actual": a, "expected": e, "passed": passed}
            ok = ok and passed
        passed = within(res.r_squared, exp["r_squared"], atol, rtol)
        details["r_squared"] = {"actual": res.r_squared, "expected": exp["r_squared"], "passed": passed}
        ok = ok and passed
    elif fixture["kind"] == "summary":
        res = summary_stats(fixture["values"])
        exp = fixture["expected"]
        for key, e in exp.items():
            a = getattr(res, key)
            if key == "n":
                passed = a == e  # counts/IDs: exact
            else:
                passed = within(a, e, atol, rtol)
            details[key] = {"actual": a, "expected": e, "passed": passed}
            ok = ok and passed
    else:
        raise ValueError(f"unknown fixture kind {fixture['kind']!r}")
    return {"name": fixture["name"], "passed": ok, "provenance": fixture["provenance"], "details": details}


def run_all() -> list[dict]:
    return [run_fixture(f) for f in FIXTURES]


if __name__ == "__main__":
    results = run_all()
    all_ok = True
    for r in results:
        print(f"[{'PASS' if r['passed'] else 'FAIL'}] {r['name']} ({r['provenance']})")
        for k, v in r["details"].items():
            if not v["passed"]:
                print(f"   mismatch {k}: actual={v['actual']} expected={v['expected']}")
        all_ok = all_ok and r["passed"]
    raise SystemExit(0 if all_ok else 1)
