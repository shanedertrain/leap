#!/usr/bin/env python3
"""Deterministic synthetic dataset generator for R04-R06 (seed 20261123)."""
import csv
import hashlib
import json
import random
from pathlib import Path

SEED = 20261123
GENERATOR_VERSION = 1
COLUMNS = ["id", "x_f64", "y_f64", "group", "ts_ns", "flag"]


def generate(n, seed=SEED):
    rng = random.Random(seed)
    rows = []
    for rid in range(1, n + 1):
        rows.append({
            "id": rid,
            "x_f64": round(rng.gauss(0.0, 1.0), 12),
            "y_f64": round(rng.gauss(0.5, 1.0), 12),
            "group": rng.choice(["A", "B", "C"]),
            "ts_ns": 1_700_000_000_000_000_000 + rid,
            "flag": rid % 3 != 0,
        })
    return rows


def checksum_rows(rows):
    blob = json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(blob).hexdigest()


def main():
    import argparse
    ap = argparse.ArgumentParser()
    ap.add_argument("--rows", type=int, default=1000)
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    rows = generate(args.rows)
    print(json.dumps({
        "schema": "r05-synthetic-v1",
        "generator_version": GENERATOR_VERSION,
        "seed": SEED,
        "row_count": len(rows),
        "sha256": checksum_rows(rows),
    }))
    if args.out:
        with open(args.out, "w", newline="") as f:
            w = csv.DictWriter(f, fieldnames=COLUMNS)
            w.writeheader()
            w.writerows(rows)


if __name__ == "__main__":
    main()
