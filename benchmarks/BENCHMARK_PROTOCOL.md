# Shared benchmark protocol

## Fixtures

Generate deterministically with versioned script and seed (e.g. 20261123). Define schema, generator version, checksums and actual encoded size. Use synthetic data only; no private fleet/user datasets. Mix realistic correlated and independent values, categories, nulls, outliers, stable IDs, timestamps and duplicate values. Exact expected results are produced by an independent reference. Do not confuse compressed disk size with raw RAM footprint.

| ID | Workload | Dataset |
|---|---|---|
| B01 | Startup/idle | Empty and saved small project |
| B02 | Grid scroll/edit/paste/undo | 1M and 10M rows x 20 float64-equivalent columns (10M x 20 raw f64 = 1.6 GB), mixed schema separately |
| B03 | Out-of-core query, sort/filter/group/join | 100M rows or >=10 GB actual Parquet; include high-cardinality and constrained RAM |
| B04 | Scatter and brushing | 100k, 1M, 10M independent points; two linked plots; exact region IDs |
| B05 | Ordered line plot | 20M samples, irregular spacing, extrema and gaps |
| B06 | Numerical precision | Integer ns timestamps near epoch-scale values, f64 large offset/tiny delta, log axes |
| B07 | OLS and descriptives | 10k, 1M rows; varying feature count, collinearity, missing values, concurrent jobs |
| B08 | Snapshot/edit/compaction | Sparse edits 1/100/10k, dense paste, concurrent fit; old snapshot and ID integrity |
| B09 | Arrow exchange | F64/string/dictionary/null/time data via each adapter, allocations and copies |
| B10 | Save/reopen/recovery | Small and large projects, disk full, killed process at commit stages |
| B11 | Export | SVG/PDF/PNG, dense plot, labels/units/legend, exact data scope |
| B12 | Offline install | Clean OS, network disabled, no dev runtimes, core workflow + shipped providers |
| B13 | Cancel/resource exhaustion | Memory cap, concurrent query/model, device loss where feasible, worker crash |
| B14 | Accessibility/UX | Keyboard, paste, screen reader, DPI, native dialogs and docking journey |

## Method

Same release-build flags, input data, operations, viewport (record pixel size and DPI), graphics backend, hardware, OS/driver/power mode, versions and resource caps per comparison. Use ordinary reference hardware; if only server available, label result nonrepresentative and repeat on target device before selection. Record machine details, free RAM, disk and GPU. Warm-up separately; at least five timed runs for batch operations, sufficient frames/events (e.g. 1,000) for latency percentiles; report sample count, median/p95/p99 where meaningful, variation and failures. Record cold runs separately, cache state and whether shader compilation counted. No cherry-picking best run. Peak RSS and allocator, GPU allocation/VRAM estimate, CPU, IO/spill, copied bytes and output correctness. Record throughput and end-to-end latency including conversion, not only kernel. Measure compile time and integration effort separately. Use process-level limits where feasible, document enforcement. Keep raw CSV/JSON and scripts. Compare exact or tolerance-validated numerical and selection results before accepting performance. If target cannot be met, document tradeoff, profile and adjust only through ADR. See PERFORMANCE_REQUIREMENTS.md.
