#!/usr/bin/env python3
"""Offline classical DOE design-generation and verification prototype.

Scope (G1 research R12): classical designs only (full/fractional factorial,
central composite), coded units, seeded randomization, alias structure,
rank/estimability, column-orthogonality and relative D-efficiency verification.
Not a production library; findings feed R11 synthesis.

Conventions (documented, not invented):
  - Coded units: factors in {-1, +1} for factorial; axial/center points may use
    0 / +/-alpha (CCD).
  - Fractional factorial: defining relation I = product of generator words; a
    run satisfies the relation iff the product of signs over each generator word
    is +1. (Principal fraction.)
  - Orthogonality: two model columns are orthogonal when their raw inner
    product is zero. We report the normalised Gram matrix
    C_ij = (x_i'x_j) / (||x_i|| ||x_j||); a design is called orthogonal for a
    stated term set when every off-diagonal |C_ij| is below the declared
    tolerance. This is the cosine of the columns, not a centred Pearson
    correlation; aliased columns have |C_ij| = 1 and unbalanced columns leak
    through the intercept column.
  - Relative D-efficiency: [det(X_cand'X_cand) / det(X_ref'X_ref)]^(1/p),
    p = number of model columns. Factorial designs with identical term sets have
    efficiency 1.0 relative to themselves by construction.
"""
from __future__ import annotations

import math
import random
from dataclasses import dataclass, field


def _word_product(word: str, signs: list[float]) -> float:
    prod = 1.0
    for letter in word:
        prod *= signs[ord(letter) - ord("A")]
    return prod


def full_factorial(k: int, center_points: int = 0) -> list[list[float]]:
    """Full 2^k factorial plus `center_points` replicates at coded origin."""
    rows = []
    n = 1 << k
    for i in range(n):
        rows.append([1.0 if (i >> j) & 1 else -1.0 for j in range(k)])
    for _ in range(center_points):
        rows.append([0.0] * k)
    return rows


def fractional_factorial(k: int, generators: list[str], center_points: int = 0) -> list[list[float]]:
    """Principal-fraction 2^(k-p)-ish design defined by generator words.

    Each generator word is like "ABC" (its defining relation I = ABC). A run is
    kept iff the product of signs over every generator word equals +1.
    """
    rows = []
    for i in range(1 << k):
        signs = [1.0 if (i >> j) & 1 else -1.0 for j in range(k)]
        if all(_word_product(g, signs) == 1.0 for g in generators):
            rows.append(signs)
    for _ in range(center_points):
        rows.append([0.0] * k)
    return rows


def ccd(k: int, alpha: float | None = None, center_points: int = 6) -> tuple[list[list[float]], float]:
    """Central composite design: full factorial + 2k axial points + centers.

    Default alpha = (2^k)^(1/4) (rotatable choice); alpha=1 is a common
    fractional-cube alternative.
    """
    if alpha is None:
        alpha = (1 << k) ** 0.25
    rows = full_factorial(k)  # factorial part only
    for j in range(k):
        for sign in (+1.0, -1.0):
            row = [0.0] * k
            row[j] = sign * alpha
            rows.append(row)
    for _ in range(center_points):
        rows.append([0.0] * k)
    return rows, alpha


def randomize_order(rows: list[list[float]], seed: int) -> list[list[float]]:
    """Seeded shuffle; deterministic for a given seed. Returns new list."""
    rows = [list(r) for r in rows]
    random.Random(seed).shuffle(rows)
    return rows


def assign_blocks(rows: list[list[float]], n_blocks: int) -> list[int]:
    """Deterministic simple block assignment (stratified by run index).

    Documented limitation: NOT an optimized blocking scheme; simple round-robin.
    """
    if n_blocks < 1:
        raise ValueError("n_blocks must be >= 1")
    return [i % n_blocks for i in range(len(rows))]


def interaction_words(k: int) -> list[str]:
    words = []
    for a in range(k):
        for b in range(a + 1, k):
            words.append(chr(ord("A") + a) + chr(ord("B") + b))
    return words


def model_matrix(rows: list[list[float]], k: int, terms: list[str]) -> list[list[float]]:
    """Design matrix for terms: 'I', 'A', 'B', 'C', 'AB', 'AC', 'BC', 'A2'...

    Alphabetical single letters are main effects; two-letter words are
    two-factor interactions; 'X2'/'A2' style are squares.
    """
    cols = []
    for t in terms:
        if t == "I":
            cols.append([1.0] * len(rows))
        elif len(t) == 2 and t[-1] == "2":
            j = ord(t[0]) - ord("A")
            cols.append([r[j] * r[j] for r in rows])
        elif len(t) == 1:
            j = ord(t) - ord("A")
            cols.append([r[j] for r in rows])
        elif t.isalpha() and t.isupper():
            # Product word: two-factor interaction or higher-order term.
            js = [ord(c) - ord("A") for c in t]
            cols.append([math.prod(r[j] for j in js) for r in rows])
        else:
            raise ValueError(f"unsupported term {t!r}")
    n = len(rows)
    return [[cols[i][r] for i in range(len(cols))] for r in range(n)]


def _vec_dot(a: list[float], b: list[float]) -> float:
    return sum(x * y for x, y in zip(a, b))


def _det_via_gauss(m: list[list[float]]) -> float:
    """Determinant of a small square matrix via partial-pivot Gauss elimination."""
    n = len(m)
    a = [row[:] for row in m]
    det = 1.0
    for col in range(n):
        piv = max(range(col, n), key=lambda r: abs(a[r][col]))
        if abs(a[piv][col]) < 1e-12:
            return 0.0
        if piv != col:
            a[col], a[piv] = a[piv], a[col]
            det = -det
        det *= a[col][col]
        for r in range(col + 1, n):
            f = a[r][col] / a[col][col]
            for c in range(col, n):
                a[r][c] -= f * a[col][c]
    return det


def gram_matrix(X: list[list[float]]) -> list[list[float]]:
    p = len(X[0])
    G = [[0.0] * p for _ in range(p)]
    for i in range(p):
        for j in range(p):
            G[i][j] = _vec_dot([X[r][i] for r in range(len(X))],
                               [X[r][j] for r in range(len(X))])
    return G


def column_norm_gram(X: list[list[float]], tol: float = 1e-12) -> list[list[float]]:
    """Normalised Gram matrix C_ij = (x_i'x_j) / (||x_i|| ||x_j||).

    Distinct orthogonal model columns have C_ij = 0. Raises ValueError when a
    column has zero norm, because its cosine with any column is undefined.
    """
    if not X or not X[0]:
        raise ValueError("empty design matrix")
    gram = gram_matrix(X)
    p = len(gram)
    norms = [math.sqrt(max(gram[i][i], 0.0)) for i in range(p)]
    zero = [i for i, n in enumerate(norms) if n <= tol]
    if zero:
        raise ValueError(f"zero-norm model column(s) at index {zero}; orthogonality undefined")
    return [[gram[i][j] / (norms[i] * norms[j]) for j in range(p)] for i in range(p)]


def orthogonality_report(X: list[list[float]], tol: float = 1e-9) -> dict:
    """Check X'X off-diagonal column-normalised entries against `tol`.

    Returns the verdict, the largest absolute off-diagonal entry, its column
    pair, the tolerance and the number of model columns. A full factorial with
    every main effect and interaction term is orthogonal; aliased terms or an
    unbalanced run set are not.
    """
    C = column_norm_gram(X)
    p = len(C)
    worst = 0.0
    worst_pair = None
    for i in range(p):
        for j in range(i + 1, p):
            value = abs(C[i][j])
            if value > worst:
                worst = value
                worst_pair = (i, j)
    return {
        "orthogonal": worst <= tol,
        "max_abs_offdiagonal": worst,
        "worst_pair": worst_pair,
        "tolerance": tol,
        "p": p,
    }


def is_orthogonal(X: list[list[float]], tol: float = 1e-9) -> bool:
    """True iff every distinct pair of model columns is orthogonal within `tol`."""
    return orthogonality_report(X, tol)["orthogonal"]


def relative_d_efficiency(X_cand: list[list[float]], X_ref: list[list[float]]) -> float:
    """[det(Xc'Xc)/det(Xr'Xr)]^(1/p). Returns 0.0 if either is singular.

    Candidate and reference must carry the same number of model columns p;
    comparing models of different size is not a D-efficiency because the
    exponent changes with p. A mismatched comparison raises ValueError rather
    than returning a number whose magnitude is not interpretable.
    """
    p = len(X_cand[0])
    p_ref = len(X_ref[0])
    if p_ref != p:
        raise ValueError(
            f"relative D-efficiency requires equal model sizes; "
            f"candidate p={p}, reference p={p_ref}"
        )
    det_c = _det_via_gauss(gram_matrix(X_cand))
    det_r = _det_via_gauss(gram_matrix(X_ref))
    if det_c <= 0.0 or det_r <= 0.0:
        return 0.0
    return (det_c / det_r) ** (1.0 / p)


def is_estimable(X: list[list[float]], tol: float = 1e-8) -> bool:
    p = len(X[0])
    det = _det_via_gauss(gram_matrix(X))
    max_diag = max(gram_matrix(X)[i][i] for i in range(p)) or 1.0
    return abs(det) > tol * (max_diag ** p)


def alias_set(word: str, generators: list[str]) -> set[str]:
    """Alias words of `word` under defining relation from `generators`.

    Returns the set of words aliased with `word` (including `word` itself).
    Word "I" means the intercept.
    """
    def flip(w: str, g: str) -> str:
        cur = set(w) - {"I"}
        for c in g:
            if c in cur:
                cur.remove(c)
            else:
                cur.add(c)
        if not cur:
            return "I"
        return "".join(sorted(cur))

    aliases = {word}
    changed = True
    while changed:
        changed = False
        new = set(aliases)
        for a in list(aliases):
            for g in generators:
                nb = flip(a, g)
                if nb not in new:
                    new.add(nb)
                    changed = True
        aliases = new
    return aliases


@dataclass
class Design:
    name: str
    k: int
    rows: list[list[float]] = field(default_factory=list)
    generators: list[str] = field(default_factory=list)
    alpha: float | None = None
    center_points: int = 0
    seed: int | None = None
    blocks: list[int] = field(default_factory=list)


def design_provenance(d: Design, algorithm: str, version: str) -> dict:
    return {
        "name": d.name,
        "k": d.k,
        "n_runs": len(d.rows),
        "generators": d.generators,
        "alpha": d.alpha,
        "center_points": d.center_points,
        "seed": d.seed,
        "algorithm": algorithm,
        "algorithm_version": version,
        "blocking": d.blocks if d.blocks else None,
    }
