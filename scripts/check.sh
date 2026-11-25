#!/usr/bin/env bash
set -euo pipefail

# Validate JSON files
python3 - <<'PY'
import csv, json, pathlib, sys

root = pathlib.Path(".")
for p in sorted(root.rglob("*.json")):
    if ".git" in p.parts or "target" in p.parts:
        continue
    try:
        json.loads(p.read_text(encoding="utf-8"))
    except Exception as e:
        print(f"FAIL invalid JSON {p}: {e}", file=sys.stderr)
        sys.exit(1)

for p in sorted((root / "feature-registry").glob("*.csv")):
    with p.open(encoding="utf-8", newline="") as f:
        rows = list(csv.reader(f))
        if len(rows) < 2:
            print(f"FAIL empty CSV {p}", file=sys.stderr)
            sys.exit(1)
        cols = len(rows[0])
        for i, r in enumerate(rows[1:], 2):
            if len(r) != cols:
                print(f"FAIL CSV column mismatch {p}:{i} (got {len(r)}, expected {cols})", file=sys.stderr)
                sys.exit(1)

valid_labels = ("documented", "source_inspected", "prototype_tested", "independently_verified")
for p in sorted((root / "research" / "results").glob("*/report.md")):
    txt = p.read_text(encoding="utf-8")
    if len(txt.strip()) < 200:
        print(f"FAIL report too short: {p}", file=sys.stderr)
        sys.exit(1)
    if not any(lbl in txt for lbl in valid_labels):
        print(f"FAIL report missing required claim labels ({', '.join(valid_labels)}): {p}", file=sys.stderr)
        sys.exit(1)
print("OK: JSON, CSV, and research report checks passed")
PY

# Compile-check any Python scripts and run unittest if tests exist
py_files=$(find . -name '*.py' -not -path './.git/*' -not -path './target/*')
if [[ -n "$py_files" ]]; then
  python3 -m py_compile $py_files
  test_py=$(find . -name 'test_*.py' -not -path './.git/*' -not -path './target/*')
  if [[ -n "$test_py" ]]; then
    for tf in $test_py; do
      python3 -m unittest "$tf"
    done
  fi
fi

# Check Rust workspace if Cargo.toml exists
if [[ -f Cargo.toml ]]; then
  cargo test --workspace --offline --locked
fi
