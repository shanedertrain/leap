#!/usr/bin/env python3
"""Offline classical DOE design-generation and verification prototype.

Scope (G1 research R12): classical designs only (full/fractional factorial,
central composite), coded units, seeded randomization, alias structure,
rank/estimability and relative D-efficiency verification. Not a production
library; findings feed R11 synthesis.

Conventions (documented, not invented):
  - Coded units: factors in {-1, +1} for factorial; axial/center points may use
    0 / +/-alpha (CCD).
  - Fractional factorial: defining relation I = product of generator words; a
    run satisfies the relation iff the product of signs over each generator word
    is +1. (Principal fraction.)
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
        elif len(t) == 2:
            j, m = ord(t[0]) - ord("A"), ord(t[1]) - ord("A")
            cols.append([r[j] * r[m] for r in rows])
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


def relative_d_efficiency(X_cand: list[list[float]], X_ref: list[list[float]]) -> float:
    """[det(Xc'Xc)/det(Xr'Xr)]^(1/p). Returns 0.0 if either is singular."""
    p = len(X_cand[0])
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
