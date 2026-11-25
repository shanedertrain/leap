# R05 — Data model & query engine (research report)

Status: provisional research output. No production code added; nothing is frozen.
Scope: logical data model (stable row IDs, immutable snapshots, edit patches including cell delete and versioned metadata edits, undo/redo, crash-safe save/reopen), provisional adapter contract for R04–R06, and a pure-stdlib Python prototype with unittest proof of snapshot/patch/undo/sort-stable-row-ID and atomic crash-recovery semantics.

## Question and scope
How should the canonical dataset model represent rows, versions, edits and persistence so that R04 (desktop prototypes), R05-like query engines and R06 (rendering) can share one synthetic dataset and one adapter contract? Which invariants can be tested offline, and which remain blocked pending Arrow/crate access?
In scope: semantic model, contract schema, prototype, offline tests. Non-goals: DataFusion-vs-Polars selection, Arrow performance measurement, production crate implementation.

## Candidate versions/links/licenses
- Arrow-native canonical representation (Arrow/IPC, Parquet), DataFusion vs Polars — candidates documented in DATA_MODEL.md / ARCHITECTURE.md / MASTER_PLAN.md (documented). No online docs fetched: sandbox has no network. Specific crate versions (e.g. arrow-rs, datafusion, polars) are blocked/deferred. Arrow is Apache-2.0 (documented in Arrow project; not independently re-verified here). Do NOT treat version numbers as known.
- Parquet/SQLite storage — documented as leading proposal in MASTER_PLAN.md (documented).
- All licensing claims beyond the above: blocked/deferred (not re-verified in this sandbox).

## Source files and dependency graph
Inputs read (in-repo, documented): DATA_MODEL.md, ARCHITECTURE.md, PERFORMANCE_REQUIREMENTS.md, benchmarks/BENCHMARK_PROTOCOL.md, MASTER_PLAN.md, research/WORKSTREAMS.md, AGENT_INSTRUCTIONS.md. Expected dependency graph (documented, not yet enforced): apps -> services -> analysis-runtime/query-api -> dataset -> persistence; single authoritative manifest (metadata.sqlite) + immutable objects. Architecture enforcement in this area is future work; no Rust crates exist yet, so no code graph exists to inspect.

## Commands and environments
- `cd research/results/R05 && python3 -m unittest test_prototype -v` — Python 3.14.8, stdlib only, no network. Result: 11 tests, OK (see below).
- `python3 synthetic_generator.py --rows 1000` — prints deterministic checksum (see below).
- No Cargo/Rust build run: no workspace exists; running `cargo test --offline` would be a no-op by the gate's own `if [[ -f Cargo.toml ]]` branch. Not run by me.

## Results (raw artifacts)
Prototype artifacts (all under research/results/R05/):
- provisional_adapter_contract.json — machine-readable provisional contract: stable uint64 monotonic row IDs (never reused, fail-explicit overflow), immutable snapshot schema (dataset_id, version_id, parent_versions, row_count, schema hash, checksum, metadata map), edit patches (cell_set/cell_delete/row_insert/row_delete/metadata_edit, all marked prototype_tested; stale-base rejection), undo/redo (reversible commands, redo invalidation, bounded history), crash-safe save protocol (temp staging, fsync, atomic rename, manifest commit only after objects durable, orphan cleanup, checksum validation, never delete referenced objects), and the shared synthetic dataset schema (r05-synthetic-v1, seed 20261123, columns id/x_f64/y_f64/group/ts_ns/flag) for R04–R06.
- synthetic_generator.py — deterministic generator; 1000-row run prints `{"schema":"r05-synthetic-v1","generator_version":1,"seed":20261123,"row_count":1000,"sha256":"15cd0be7ea76cf329cf96076e923642925abd5d6eaeff28efcf3281fb37a429d"}`.
- prototype.py — pure-stdlib implementation of snapshots/patch/undo/redo/atomic save/reopen.
- test_prototype.py — 11 unittest tests, all passing (`Ran 11 tests ... OK`): snapshot immutability after edit, sort stability of row IDs, undo/redo + redo-invalidation, stale base rejection, row-id monotonicity after delete, cell delete (explicit missing) with undo restore, versioned metadata edit with undo restore, metadata + cell-delete persistence, save/reopen roundtrip, orphan tmp cleanup, checksum mismatch detection.
- .gitignore — local ignore for `__pycache__/` and `*.py[cod]`. A .gitignore rule does not untrack files already in the index, so the two previously committed `.pyc` files were removed from the index (`git rm --cached`); no compiled bytecode is tracked from that commit onward, and future bytecode is ignored.

Raw test output (abbreviated): `test_save_reopen_roundtrip ... ok` ... `Ran 11 tests in 0.004s — OK`.

Status labeling:
- documented: logical semantics, snapshot/patch/persistence flow, benchmark protocol (from repo docs).
- prototype_tested: all eleven semantic properties above (pure Python, stdlib only), including every edit operation listed in the contract (cell_set, cell_delete, row_insert, row_delete, metadata_edit).
- source_inspected: none of the Arrow/DataFusion/Polars codebases were inspected (not available offline).
- independently_verified: none (no independent re-run by a second party in this sandbox).

## Alternatives and tradeoffs
- Sparse overlay vs eager batch rewrite: overlay wins for small edits (DATA_MODEL.md); dense paste requires column patches or new batches — prototype uses snapshot-rebuild (simplest, O(n)) which is fine for semantic proof but not for performance; dense compaction is explicitly unmeasured.
- SQLite authoritative manifest + immutable objects vs pure file (JSON manifest): SQLite is the documented leading proposal; the prototype uses JSON staging/rename as a stand-in and must be upgraded before G3.
- DataFusion vs Polars: undecided; workloads measured in R05 would be required; blocked offline.
- Row ID: uint64 monotonic (documented) — rejected GUID/random for storage/compare reasons; rejected reuse after delete (required for snapshot identity).

## Failures and uncertainty
- No Arrow/IPC execution: pyarrow not installed in this sandbox; all Arrow-native claims (zero-copy, versions, copies, spill) are blocked/deferred.
- No Parquet write/read, no memory/IO/spill measurement (the acceptance criterion of measuring peak RAM/copies). Not done.
- Save protocol uses JSON as a documented-protocol stand-in; SQLite-backed crash semantics are untested (SQLite semantics per platform require ADR evidence).
- The 11 tests prove semantics, not performance; no throughput/latency numbers are claimed.
- Sort stability in the prototype is a model-level property (row identity is by ID, sorting is a view); an actual Arrow sort+join path is untested.

## Risk/maintenance
- Stable IDs without reuse + bounded history + reachability-based GC: invariant must be tested as query engines evolve; property-test invariants with a fuzzed operation generator would strengthen confidence (deferred, out of scope here).
- Disk growth from immutable snapshots: compaction must be proven bounded; unmeasured.
- Schema evolution and migration: untested; contract flags it for G2.
- Contract is provisional; R04–R06 must not freeze it; changes need owner approval.

## Recommended decision and proposed ADR
Proceed with the provisional contract as the R04–R06 shared synthetic-schema and adapter baseline, clearly labeled provisional. Proposed ADR (for owner approval, not landed): "Adopt Arrow-native immutable snapshots + sparse overlays + uint64 monotonic row IDs + SQLite manifest with same-volume atomic rename, with Parquet object storage, as the baseline data model for G2; keep DataFusion/Polars comparison and Arrow performance measurement as follow-ups."

## Follow-up tasks
- F-R05a (allowed path research/results/R05/): add property-based tests (hypothesis or hand-rolled random op generator) over snapshot/restore invariants. Acceptance: randomized undo/redo/compaction invariants pass.
- F-R05b (allowed path research/results/R05/): offline Arrow/IPC smoke test once pyarrow + target crates are available; record peak RSS, copies, spill, encode/decode cost. Acceptance: raw numbers in a benchmark file following benchmarks/BENCHMARK_PROTOCOL.md (B08/B09/B10).
- F-R05c (allowed path research/results/R05/): SQLite-backed manifest prototype + fsync/rename crash-injection test on tmpfs. Acceptance: verified old-or-new recovery with no torn state.
- Boundary: R04/R06 consume the synthetic schema and provisional contract; no production code in this task.

Blocked/deferred (exact next steps): install/fetch pyarrow + arrow-rs/DataFusion/Polars sources (needs network; not available). No version numbers or benchmark numbers are invented here; any reader needing exact versions must fetch crates.io/docs directly before G2.
