# Canonical dataset and project model

## Logical semantics

A `ProjectId` owns datasets, saved analyses, model artifacts, workflows and layouts. A `DatasetId` identifies a logical table; `DatasetVersion` identifies an immutable snapshot. `ColumnId` is independent of name or display order. `RowId` is stable within a dataset, never reused after deletion; use monotonically allocated 64-bit IDs or another benchmarked scheme with explicit overflow rules. A join, reshape or derived table creates new identities and optional lineage mapping rather than pretending rows are identical. Selection is keyed by dataset and row ID; sorted view position is never an identity. Compact bitmap/index representations may use snapshot-local dense positions only with explicit mapping and version checks.

A logical column includes physical Arrow type, modeling type (continuous, nominal, ordinal, identifier, timestamp), unit and dimension, formatting precision, category order/reference, specification limits/target, instrument resolution, optional uncertainty/calibration, formula dependency IDs, source provenance and missingness policy. Metadata edits are versioned. Values remain at original precision; formatting must not round stored values. Define timezone semantics and preserve integer nanoseconds where supported. Null, NaN, infinity, censored observations, parse errors and user-coded missing values are distinct; each method explicitly accepts or rejects them. A censored measurement is not a null or a substituted failure time.

## Physical design

Use immutable Arrow record batches (chunked columns) behind an owned dataset API. Store large data as Parquet/IPC chunks; map or decode only needed columns/pages. `RecordBatch` is a transport/storage representation, not the complete domain model. Dataset reads carry projection, predicate, version, ordering and resource/cancellation context. Expose an iterator/stream, not an unconditional materialized vector. Avoid per-cell enum allocation in the canonical numerical path. Query adapter owns the bridge to DataFusion/Polars; verify Arrow version compatibility and ownership before claiming zero-copy.

## Edits and transactions

Sparse overlays keyed by `(RowId, ColumnId)` for small edits; typed column patches or new batches for dense updates. Transaction groups cell edits, inserts, deletes, schema/metadata edits and formula updates. Validate all changes before commit, reject stale base versions or resolve explicitly; do not overwrite concurrently edited data silently. Overlay application occurs in the dataset read contract so query, plot and analysis agree. Periodically compact into new immutable chunks, preserving IDs and previous pinned snapshots. Undo/redo stores reversible commands or references to immutable versions; new edits invalidate redo branch. Bound history and garbage collect only unreachable objects after confirming no analyses or recovery records reference them.

## Row state and scope

Selection (interactive), hidden (display), excluded (analysis), labeled/marked (display), deleted (dataset version) are separate. Define persistent versus transient row states; selection normally UI/session state, exclusion versioned with the effective dataset or explicit analysis mask. A filter is a view predicate unless explicitly committed as an analysis subset. Analysis requests record scope: all eligible rows, named filter, selected IDs captured at submission, or explicit mask. Method-specific missingness, weights and frequency policy then determine actual included rows. Show counts and reasons; report exact effective sample and provenance. Downsampled plots never become analysis inputs by accident.

## Expressions and transformations

Typed AST with references by ColumnId; deterministic whitelist functions, null semantics, type promotion, unit checks where supported, dependency DAG, cycle rejection, versioned evaluation rules and error reporting. No arbitrary shell/Python evaluation in formulas by default. Materialized and virtual calculated columns must yield equivalent values. Support joins, group-by, reshape, sort, filter, concatenate, sampling and recoding; define order, null joins, categorical ordering and lineage explicitly. Import guesses are previewed and user-confirmable; never silently truncate or coerce malformed data.

## Persistence proposal

Directory project: `project.json` (format/version and discovery metadata), `metadata.sqlite` (authoritative committed manifest, transactional history), immutable objects for data/results/plots/models, and temporary staging. Avoid two independent authoritative manifests. Write temp objects on same volume, flush/close, atomically rename or use documented OS equivalent; commit SQLite transaction only after referenced objects are durable. On startup validate referenced objects, ignore/clean orphan staged files after recovery policy; never delete an object reachable from a committed/pinned snapshot. Test power-loss simulations, lock handling, disk-full, concurrent opens and Windows/macOS/Linux rename semantics. SQLite transaction alone does not make external files atomic. Define durability expectations and platform-specific fsync limitations in ADR. Portable archive exports a consistent committed snapshot; reject path traversal, excessive extraction and symlinks. Migration works on a copy, retains originals and fails explicitly on newer unsupported schema. No arbitrary code on open.

## Acceptance

Sort/edit/undo/compact while a fit runs; it sees exactly its input version. Test duplicate names, renamed columns, missing values, categorical order, deleted rows, joins and selections. Property-test transaction/recovery invariants and compare effective Arrow reads across adapters. Measure peak RAM, data copies, patch compaction cost and disk growth. Demonstrate a table larger than RAM can be viewed and queried without full materialization, with explicit limits for methods requiring dense matrices.
