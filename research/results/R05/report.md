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
- `cd research/results/R05 && python3 -m unittest test_prototype -v` — Python 3.14.8, stdlib only, no network. Result: 12 tests, OK (see below).
- `python3 synthetic_generator.py --rows 1000` — prints deterministic checksum (see below).
- Repository-hygiene probes (prototype_tested, run in this sandbox):
  - `git check-ignore --no-index -v research/results/R05/__pycache__/prototype.cpython-314.pyc` → exit 0, matching the directory's local ignore rule for `__pycache__/`; plain `git check-ignore -v` on the same path → exit 1, because the path is in the index. Conclusion: an ignore rule only governs *untracked* paths and cannot untrack a committed file. (Citation convention: path-line anchors are resolved against indexed source symbols, so non-source files such as the directory's ignore file are referenced descriptively instead of by line number; no `path:line` anchor in this report points at a non-source file.)
  - `rm -rf research/results/R05/__pycache__ && python3 -m py_compile research/results/R05/prototype.py research/results/R05/test_prototype.py research/results/R05/synthetic_generator.py` → the directory is recreated with three `.pyc` files. `scripts/check.sh` runs exactly this command, so bytecode reappears on every check and deleting it from disk is not durable. With the files still tracked they then show up as modified binaries, which is how they kept returning to the tree.
  - `git ls-files research/results/R05/` → six tracked files, no `.pyc`.
- No Cargo/Rust build run: no workspace exists; running `cargo test --offline` would be a no-op by the gate's own `if [[ -f Cargo.toml ]]` branch. Not run by me.

## Results (raw artifacts)
Prototype artifacts (all under research/results/R05/):
- provisional_adapter_contract.json — machine-readable provisional contract: stable uint64 monotonic row IDs (never reused, fail-explicit overflow), immutable snapshot schema (dataset_id, version_id, parent_versions, row_count, schema hash, checksum, metadata map), edit patches (cell_set/cell_delete/row_insert/row_delete/metadata_edit, all marked prototype_tested; stale-base rejection), undo/redo (reversible commands, redo invalidation, bounded history), crash-safe save protocol (temp staging, fsync, atomic rename, manifest commit only after objects durable, orphan cleanup, checksum validation, never delete referenced objects), and the shared synthetic dataset schema (r05-synthetic-v1, seed 20261123, columns id/x_f64/y_f64/group/ts_ns/flag) for R04–R06.
- synthetic_generator.py — deterministic generator; 1000-row run prints `{"schema":"r05-synthetic-v1","generator_version":1,"seed":20261123,"row_count":1000,"sha256":"15cd0be7ea76cf329cf96076e923642925abd5d6eaeff28efcf3281fb37a429d"}`.
- prototype.py — pure-stdlib implementation of snapshots/patch/undo/redo/atomic save/reopen.
- test_prototype.py — 12 unittest tests, all passing (`Ran 12 tests ... OK`): the eleven semantic tests listed here plus the bytecode-hygiene guard. Semantic tests: snapshot immutability after edit, sort stability of row IDs, undo/redo + redo-invalidation, stale base rejection, row-id monotonicity after delete, cell delete (explicit missing) with undo restore, versioned metadata edit with undo restore, metadata + cell-delete persistence, save/reopen roundtrip, orphan tmp cleanup, checksum mismatch detection. The twelfth test (`test_no_compiled_bytecode_is_tracked`) asserts via `git ls-files` that no `__pycache__`/`*.pyc`/`*.pyo` path is tracked under research/results/R05/; it skips when git metadata or the git executable is absent. This converts the previously recurring gate finding into an automated check instead of a prose claim.
- Local git ignore file (rules `__pycache__/` and `*.py[cod]`) — tracked with these artifacts so regenerated bytecode stays out of the index. Corrected claim (prototype_tested): the ignore rule matches the bytecode paths (`git check-ignore --no-index` exit 0), but it applies only to untracked paths. An earlier revision of this report said adding the rule had untracked the files; that was wrong, and both `.pyc` files were still in the committed tree. They are now removed from the index with `git rm --cached` and deleted from disk, so the tip tree contains no bytecode; the guard test above keeps that true even though `scripts/check.sh` recreates `__pycache__/` when it runs.

Raw test output (abbreviated): `test_save_reopen_roundtrip ... ok` ... `Ran 12 tests in 0.008s — OK` (Python 3.14.8, run with bytecode writing enabled to mimic `scripts/check.sh`; the regenerated `__pycache__/` stayed untracked).

Status labeling:
- documented: logical semantics, snapshot/patch/persistence flow, benchmark protocol (from repo docs).
- prototype_tested: all eleven semantic properties above (pure Python, stdlib only), including every edit operation listed in the contract (cell_set, cell_delete, row_insert, row_delete, metadata_edit), plus the repository-hygiene guard and the git-index probes that establish why an ignore rule alone could not fix the tracked-bytecode defect.
- source_inspected: none of the Arrow/DataFusion/Polars codebases were inspected (not available offline).
- independently_verified: none (no independent re-run by a second party in this sandbox).

## Alternatives and tradeoffs
- Sparse overlay vs eager batch rewrite: overlay wins for small edits (DATA_MODEL.md); dense paste requires column patches or new batches — prototype uses snapshot-rebuild (simplest, O(n)) which is fine for semantic proof but not for performance; dense compaction is explicitly unmeasured.
- SQLite authoritative manifest + immutable objects vs pure file (JSON manifest): SQLite is the documented leading proposal; the prototype uses JSON staging/rename as a stand-in and must be upgraded before G3.
- DataFusion vs Polars: undecided; workloads measured in R05 would be required; blocked offline.
- Row ID: uint64 monotonic (documented) — rejected GUID/random for storage/compare reasons; rejected reuse after delete (required for snapshot identity).

## Failures and uncertainty
- Tracked-bytecode defect (root cause now understood): two prior fixes removed `__pycache__/*.pyc` from the index in their own commits, but those commits sat below later import commits whose trees still carried the tracked `.pyc` blobs, so the tip still contained them; the report compounded this by claiming the ignore rule had untracked them. Probe evidence (Commands section) shows the ignore rule only covers untracked paths and that `scripts/check.sh` recreates the bytecode on every run. Resolution: the removal is now the tip-state change (`git rm --cached` plus disk deletion), and `test_no_compiled_bytecode_is_tracked` fails if bytecode is ever tracked again.
- No Arrow/IPC execution: pyarrow not installed in this sandbox; all Arrow-native claims (zero-copy, versions, copies, spill) are blocked/deferred.
- No Parquet write/read, no memory/IO/spill measurement (the acceptance criterion of measuring peak RAM/copies). Not done.
- Save protocol uses JSON as a documented-protocol stand-in; SQLite-backed crash semantics are untested (SQLite semantics per platform require ADR evidence).
- The 12 tests prove semantics, not performance; no throughput/latency numbers are claimed.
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

## Rust prototype (2026-08-18 worktree, sandbox offline)

Status labeling: the Rust path below is **prototype_tested** for semantics (11 tests passing) and measured timings (median of 5 runs, `rust_benchmarks.json`); performance claims are prototype-level, not production-grade.

Scope of the Rust prototype (`prototypes/r05-data-model/`, crate `r05-data-model`, workspace member):
- Immutable Arrow `RecordBatch` snapshots pinned to a `DatasetVersion` (dataset_id, version_id, parent_versions, metadata map, row_count, checksum), stable monotonic uint64 row ids, never reused.
- Sparse edit overlays (cell_set/cell_delete for non-id columns, row_exclude flags) against a base snapshot; stale-base rejection; undo/redo with redo-branch invalidation and bounded history (`MAX_HISTORY = 100`); compaction materializes the effective batch into a new immutable snapshot (exclusions dropped, cell edits applied, row ids preserved and unique).
- Content-addressed Parquet objects: parquet bytes staged in `tmp/`, fsync'd, sha256-hashed, atomically renamed into `objects/<hash>.parquet`; manifest in transactional SQLite (`metadata.sqlite`), `current_version` set only after all referenced objects are durable; crash-safe commit with atomic rename; orphan staged-file/object cleanup on reopen; checksum verification on load.

Simulated crash recovery (`CrashPoint::AfterObjectsBeforeCommit`, `CrashPoint::InsideTransaction`): objects durable but the manifest transaction never commits; reopening yields the old committed snapshot (never a torn state), and the orphaned v2 object is cleaned on open. Both crash points are covered by failing-then-recovering tests.

Commands (offline):
- `cargo test -p r05-data-model --offline --locked` — 11 tests, all pass (snapshot immutability, sort stability of row IDs, undo/redo + redo invalidation, stale-base rejection, cell delete + undo restore, row-id uniqueness/monotonicity after exclusion+compaction, 10k-row snapshot/edit/undo/redo/compaction flow, parquet save/reopen round-trip, save/reopen twice, both crash recoveries).
- `cargo run -p r05-data-model --offline --locked --bin bench` — writes `research/results/R05/rust_benchmarks.json` (median of 5 runs; timings on this machine, debug profile): snapshot_build ~85 ms, edit_apply_overlay ~26 ms, undo_redo ~27-43 ms, compaction ~131 ms, sort_stable_y_f64 ~13 ms, parquet_write_read ~61-71 ms, save_reopen ~119 ms at 10k rows.

Dependencies: arrow 55, parquet 55, rusqlite 0.35 (bundled), serde/serde_json, sha2, tempfile — all workspace-declared; nothing else added.
