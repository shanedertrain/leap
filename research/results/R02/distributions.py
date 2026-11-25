"""Standard-library reference distribution functions for R02 baseline.

- Normal pdf/cdf via math.erf (documented identity: Phi(x) = 0.5*(1+erf(x/sqrt(2)))).
- Regularized lower incomplete gamma P(a, x) and upper Q(a, x) via series / continued fraction
  (Numerical Recipes style; documented algorithm, independent of any library).
- Chi-square CDF via P(k/2, x/2) (documented identity: chi2 CDF with k df = P(k/2, x/2)).
"""
from __future__ import annotations

import math

MAX_ITER = 5000
EPS = 1e-15


def normal_pdf(x, mu=0.0, sigma=1.0):
    return math.exp(-0.5 * ((x - mu) / sigma) ** 2) / (sigma * math.sqrt(2.0 * math.pi))


def normal_cdf(x, mu=0.0, sigma=1.0):
    return 0.5 * (1.0 + math.erf((x - mu) / (sigma * math.sqrt(2.0))))


def _gammp_series(a, x):
    # Series representation for x < a+1 (Numerical Recipes 6.2)
    ap = a
    total = 1.0 / a
    delta = total
    for _ in range(MAX_ITER):
        ap += 1.0
        delta *= x / ap
        total += delta
        if abs(delta) < abs(total) * EPS:
            break
    return total * math.exp(-x + a * math.log(x) - math.lgamma(a))


def _gammq_cf(a, x):
    # Continued fraction for x >= a+1 (Numerical Recipes 6.2)
    b = x + 1.0 - a
    c = 1.0 / 1e-300
    d = 1.0 / b
    h = d
    for i in range(1, MAX_ITER + 1):
        an = -i * (i - a)
        b += 2.0
        d = an * d + b
        if abs(d) < 1e-300:
            d = 1e-300
        c = b + an / c
        if abs(c) < 1e-300:
            c = 1e-300
        d = 1.0 / d
        delta = d * c
        h *= delta
        if abs(delta - 1.0) < EPS:
            break
    return math.exp(-x + a * math.log(x) - math.lgamma(a)) * h


def regularized_incomplete_gamma_p(a, x):
    """Regularized lower incomplete gamma P(a, x) for a > 0, x >= 0."""
    if x < 0.0:
        raise ValueError("x must be >= 0")
    if a <= 0.0:
        raise ValueError("a must be > 0")
    if x == 0.0:
        return 0.0
    if x < a + 1.0:
        return _gammp_series(a, x)
    return 1.0 - _gammq_cf(a, x)


def chi_square_cdf(x, df):
    """Chi-square CDF with df degrees of freedom (x >= 0)."""
    if df <= 0:
        raise ValueError("df must be > 0")
    if x < 0.0:
        return 0.0
    return regularized_incomplete_gamma_p(df / 2.0, x / 2.0)


def sample_mean_variance(values, ddof=1):
    """Mean and variance with given Bessel correction (ddof >= 0)."""
    n = len(values)
    if n == 0:
        raise ValueError("empty")
    mean = sum(values) / n
    if n - ddof <= 0:
        raise ValueError("ddof must be < n")
    var = sum((v - mean) ** 2 for v in values) / (n - ddof)
    return mean, var
