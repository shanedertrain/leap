"""Independent OLS reference implementation using Householder QR (stdlib only).

Reference conventions (deliberately minimal):
- Caller appends a column of ones for the intercept.
- Standard errors from residual variance s2 = RSS / (n - p).
- No weighted/robust variance. Rank-deficient input raises.
"""
from __future__ import annotations

import math
from dataclasses import dataclass


@dataclass
class OLSResult:
    beta: list[float]
    residuals: list[float]
    fitted: list[float]
    rss: float
    dof: int
    s2: float
    se: list[float]


def _householder_qr(A):
    """Explicit Householder QR of a list of rows (n x m), n >= m.

    Returns (Q, R) with Q n x n, R n x m upper triangular.
    """
    n = len(A)
    m = len(A[0])
    R = [row[:] for row in A]
    Q = [[1.0 if i == j else 0.0 for j in range(n)] for i in range(n)]
    for k in range(m):
        col = [R[i][k] for i in range(k, n)]
        norm_col = math.sqrt(sum(v * v for v in col))
        if norm_col == 0.0:
            continue
        alpha = -math.copysign(norm_col, col[0]) if col[0] != 0.0 else -norm_col
        v = list(col)
        v[0] = col[0] - alpha
        norm_v = math.sqrt(sum(vv * vv for vv in v))
        if norm_v == 0.0:
            continue
        v = [vv / norm_v for vv in v]
        beta = 2.0
        # Apply H to trailing columns of R and to Q
        for j in range(k, m):
            s = sum(v[l - k] * R[l][j] for l in range(k, n))
            for i in range(k, n):
                R[i][j] = R[i][j] - beta * v[i - k] * s
        for j in range(n):
            s = sum(v[l - k] * Q[l][j] for l in range(k, n))
            for i in range(k, n):
                Q[i][j] = Q[i][j] - beta * v[i - k] * s
    return Q, R


def _invert_upper_triangular(R):
    """Invert the m x m upper-triangular matrix R (reference helper)."""
    m = len(R)
    Minv = [[0.0] * m for _ in range(m)]
    for j in range(m):
        b = [1.0 if k == j else 0.0 for k in range(m)]
        x = [0.0] * m
        for i in range(m - 1, -1, -1):
            s = b[i] - sum(R[i][k] * x[k] for k in range(i + 1, m))
            if abs(R[i][i]) < 1e-16:
                raise ValueError("singular R")
            x[i] = s / R[i][i]
        for i in range(m):
            Minv[i][j] = x[i]
    return Minv


def ols_qr(y, X):
    """OLS via Householder QR. X is list of rows (n x m); y is list of length n."""
    n = len(y)
    m = len(X[0]) if X else 0
    if len(X) != n:
        raise ValueError("X and y length mismatch")
    if n <= m:
        raise ValueError("need n > p")
    Q, R = _householder_qr([row[:] for row in X])
    Qy = [sum(Q[i][j] * y[j] for j in range(n)) for i in range(m)]
    beta = [0.0] * m
    for i in range(m - 1, -1, -1):
        s = sum(R[i][j] * beta[j] for j in range(i + 1, m))
        if abs(R[i][i]) < 1e-14:
            raise ValueError("rank deficient or numerically singular")
        beta[i] = (Qy[i] - s) / R[i][i]
    fitted = [sum(X[i][j] * beta[j] for j in range(m)) for i in range(n)]
    residuals = [y[i] - fitted[i] for i in range(n)]
    rss = sum(r * r for r in residuals)
    dof = n - m
    s2 = rss / dof if dof > 0 else float("nan")
    Rsmall = [row[:m] for row in R[:m]]
    Minv = _invert_upper_triangular(Rsmall)
    cov = [[sum(Minv[i][k] * Minv[j][k] for k in range(m)) for j in range(m)] for i in range(m)]
    se = [math.sqrt(max(0.0, cov[i][i] * s2)) for i in range(m)]
    return OLSResult(beta=beta, residuals=residuals, fitted=fitted, rss=rss,
                     dof=dof, s2=s2, se=se)


def designs_with_intercept(xs):
    """Build intercept-augmented design matrix for scalar predictor(s)."""
    return [[1.0] + list(x) for x in xs]
