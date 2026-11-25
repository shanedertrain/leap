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
from dataclasses import dataclass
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


def _numerical_rank(matrix: Sequence[Sequence[float]], rel_tol: float = 1e-10) -> int:
    """Prototype numerical rank (Gaussian elimination, partial pivoting).

    Columns are normalized to unit maximum magnitude so the answer is not
    dominated by column scale. A pivot is treated as zero at or below
    rel_tol * max(rows, cols). This is a harness heuristic, not a production
    rank-revealing decomposition; it is used only to reject numerically rank-
    deficient designs before the normal-equation solve.
    """
    rows = len(matrix)
    if rows == 0 or not matrix[0]:
        return 0
    cols = len(matrix[0])
    a = [list(row) for row in matrix]
    for col in range(cols):
        scale = max(abs(a[r][col]) for r in range(rows))
        if scale == 0.0:
            continue
        for r in range(rows):
            a[r][col] /= scale
    rank = 0
    tol = rel_tol * max(rows, cols)
    for col in range(cols):
        if rank == rows:
            break
        pivot = max(range(rank, rows), key=lambda r: abs(a[r][col]))
        if abs(a[pivot][col]) <= tol:
            continue
        a[rank], a[pivot] = a[pivot], a[rank]
        for r in range(rank + 1, rows):
            factor = a[r][col] / a[rank][col]
            if factor != 0.0:
                for c in range(col, cols):
                    a[r][c] -= factor * a[rank][c]
        rank += 1
    return rank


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
    # Constant/zero-variance predictor columns make normal equations singular.
    for j in range(k):
        col = [row[j] for row in x]
        if max(col) == min(col):
            raise NotEstimable(f"constant predictor column {j}")
    # Stable centering: fit on demeaned predictors (documented convention;
    # normal equations on uncentered large-offset data lose precision).
    col_means = [math.fsum(row[j] for row in x) / n for j in range(k)]
    y_mean = math.fsum(y) / n
    xc = [[row[j] - col_means[j] for j in range(k)] for row in x]
    yc = [v - y_mean for v in y]
    rank_predictors = _numerical_rank(xc)
    if rank_predictors < k:
        raise NotEstimable("rank-deficient design matrix")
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
    return OLSResult(
        coefficients=coef,
        residuals=residuals,
        r_squared=r_squared,
        n=n,
        rank=rank_predictors + 1,  # intercept plus computed predictor rank
    )


def uncentered_ols_demo(x: Sequence[Sequence[float]], y: Sequence[float]) -> list[float]:
    """Demonstration only: uncentered normal-equation fit for one predictor.

    Returns ``[intercept, slope]``. This exists so the extreme-scale precision
    loss recorded in report.md and evidence/extreme_scale_naive.txt has a
    reproducible raw artifact. It is NOT used for harness estimates; ols_fit
    always demeans first.
    """
    if len(x) != len(y) or len(y) == 0:
        raise InvalidInput("x and y length mismatch or empty")
    if any(len(row) != 1 for row in x):
        raise InvalidInput("expects exactly one predictor column")
    xv = [row[0] for row in x]
    _check_finite_scalars(xv, "x")
    _check_finite_scalars(y, "y")
    n = len(y)
    sx = math.fsum(xv)
    sy = math.fsum(y)
    sxx = math.fsum(v * v for v in xv)
    sxy = math.fsum(a * b for a, b in zip(xv, y))
    return _solve_linear([[float(n), sx], [sx, sxx]], [sy, sxy])


# ------------------------- embedded fixtures -------------------------
# Analytic expectations were hand-derived from closed-form definitions; they are
# documented analytic values, not NIST StRD certified numbers. The Longley
# fixture is a classic public dataset embedded as a prototype_tested regression
# check (R-squared only); it is not an independent certified-value comparison.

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
        # Classic Longley (1967) public dataset (16 observations, 6 predictors;
        # standard tabulation, response in the 60.323-unit scale). This is a
        # regression fixture, not an independent NIST certification: public
        # transcriptions are rounded and the model is ill-conditioned, so only
        # R-squared is asserted. NIST certified coefficients are deferred.
        "name": "longley_1967_classic_r2",
        "provenance": "prototype_tested",
        "kind": "ols",
        "x": [
            [83.0, 234.289, 235.6, 159.0, 107.608, 1947],
            [88.5, 259.426, 232.5, 145.6, 108.632, 1948],
            [88.2, 258.054, 368.2, 161.6, 109.773, 1949],
            [89.5, 284.599, 335.1, 165.0, 110.929, 1950],
            [96.2, 328.975, 209.9, 309.9, 112.075, 1951],
            [98.1, 346.999, 193.2, 359.4, 113.270, 1952],
            [99.0, 365.385, 187.0, 354.7, 115.094, 1953],
            [100.0, 363.112, 357.8, 335.0, 116.219, 1954],
            [101.2, 397.469, 290.4, 304.8, 117.388, 1955],
            [104.6, 419.180, 282.2, 285.7, 118.734, 1956],
            [108.4, 442.769, 293.6, 279.8, 120.445, 1957],
            [110.8, 444.546, 468.1, 263.7, 121.950, 1958],
            [112.6, 482.704, 381.3, 255.2, 123.366, 1959],
            [114.2, 502.601, 393.1, 251.4, 125.235, 1960],
            [115.7, 518.173, 480.6, 257.2, 126.512, 1961],
            [116.9, 554.894, 400.7, 282.7, 128.004, 1962],
        ],
        "y": [
            60.323, 61.122, 60.171, 61.187, 63.221, 63.639, 64.989, 63.761,
            66.019, 67.857, 68.169, 66.513, 68.655, 69.564, 69.331, 70.551,
        ],
        "expected": {"r_squared": 0.9954803975824451},
        "atol": 1e-12,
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
        for i, e in enumerate(exp.get("coefficients", [])):
            a = res.coefficients[i]
            passed = within(a, e, atol, rtol)
            details[f"coefficients[{i}]"] = {"actual": a, "expected": e, "passed": passed}
            ok = ok and passed
        if "r_squared" in exp:
            e = exp["r_squared"]
            passed = within(res.r_squared, e, atol, rtol)
            details["r_squared"] = {"actual": res.r_squared, "expected": e, "passed": passed}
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
