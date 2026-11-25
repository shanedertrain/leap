# R11 — Architecture synthesis (G1 research)

Status: research synthesis. **No ADR here is approved.** Every proposed ADR is marked `Proposed — awaiting owner G2 approval`. No decision is made unilaterally.
Environment: offline sandbox (no network, no Rust toolchain), Linux worktree, Python 3.14.8. Sources: R01–R10 and R12 reports/artifacts, ARCHITECTURE.md, MASTER_PLAN.md, FEATURE_PARITY.md, research/WORKSTREAMS.md, LICENSING.md, TECHNOLOGY_SELECTION.md, ARCHITECTURE.md, and architecture-decisions/ADR_TEMPLATE.md.

## Question and scope

Consolidate all G1 workstream evidence (R01 feature audit, R02 numerical ecosystem, R03 upstream/license audit, R04 desktop prototypes, R05 data model/query, R06 rendering/graph grammar, R07 validation, R08 UX, R09 plugins/automation, R10 packaging/security/licensing, R12 DOE & governance), reconcile cross-workstream decisions, define the decision rubric, and draft ADR-0001 through ADR-0005 covering core stack, data model/storage, UI/rendering, statistical validation and plugin/security.

## Evidence inventory by workstream (claims labeled)

| ID | Key findings | Label |
|---|---|---|
| R01 | Feature registry: 165 rows, consistent IDs, acyclic dependency graph, no validated rows yet; JMP parity unverifiable offline | documented + source_inspected |
| R02 | Per-method provider matrix; OLS QR baseline, distributions reference (stdlib, 15 tests OK); every crate claim needs online audit; recommended direction: own method layer + one audited linear-algebra backend + one statistics crate + argmin + survival/prom | prototype_tested (stdlib baseline), documented (matrix) |
| R03 | No upstream source fetched; all license/version claims blocked; Arrow leading proposal; DataFusion vs Polars undecided; JASP/jamovi study-only | documented + blocked |
| R04 | No prototype built (no toolchain); egui/eframe+wgpu leading (documented); rubric scores all null; harness spec written for future run | blocked/deferred |
| R05 | Provisional contract: immutable snapshots, sparse overlays, uint64 monotonic row IDs, atomic save/reopen, SQLite manifest leading proposal; 12 tests OK; no Arrow/Parquet measurement | prototype_tested (12 tests), documented |
| R06 | Versioned plot spec; exact full-data selection; f64-origin precision; 8 offline tests OK; renderer untested | prototype_tested, blocked |
| R07 | Prototype validation harness; 19 tests OK; naive uncentered normal equations failed extreme scale (artifact recorded); NIST certified fixtures blocked | prototype_tested, blocked |
| R08 | 9 journeys J1–J9, keyboard/accessibility requirements, terminology rules; G3/G4 acceptance criteria; no prototypes | documented |
| R09 | NDJSON control-plane + subprocess handshake prototype; 9 tests OK (handshake, mismatch, timeout, cancel, crash, oversized); WASI/memory limits/SDK license blocked; hygiene defect: `research/results/R09/__pycache__/` (two .pyc files) still tracked (verified via `git ls-files`) with no .gitignore/guard test — re-confirmed open after round-1; still not fixed (out of R11 scope) | prototype_tested, blocked |
| R10 | Clean offline install matrix (Windows x86-64, Linux x86-64 AppImage, macOS arm64); threat model codified; GPL-3.0-or-later pending; SBOM via cargo-deny/about, blocked offline | documented, blocked |
| R12 | DOE lifecycle contract; 17 tests OK (full/fractional 2^3, CCD, alias, D-efficiency, orthogonality self-consistency); PyDOE/AlgDesign not inspected; governance checklist | prototype_tested, blocked |

## Conflicts and reconciliation

- **Query engine**: R05/R03/MASTER_PLAN: DataFusion vs Polars undecided (pending workload measurements, blocked offline). Not frozen; ADR-0002 keeps it as an open sub-decision.
- **GUI**: R04 recommends not freezing before measurements; MASTER_PLAN records egui/eframe+wgpu as leading candidate. Reconciled: do not freeze; ADR-0003 proposes (not decides) egui/eframe+wgpu pending R04 prototype evidence.
- **Statistical providers**: R02 keeps every method `not_decided` with `needs_online_audit`; R07 harness is prototype-grade, not production. Reconciled: ADR-0004 proposes own method layer + audited primitives + offline references; no single crate adopted.
- **Rendering**: R06 proposes backend-neutral plot spec + exact selection + f64-origin; renderer choice (rsplot vs Plotters vs Vega-Lite) blocked on R03/R04. Reconciled in ADR-0003.
- **Data model**: R05 provisional contract + R10/MASTER_PLAN's Parquet/SQLite leading proposal agree; Arrow-native snapshot storage not yet measured. Reconciled in ADR-0002.
- **Licensing**: R10 proposes GPL-3.0-or-later pending owner approval and legal review; R03 blocked on license texts. Reconciled in ADR-0005; not locked.
- **R01 JMP parity**: unverifiable offline; registry stays at seed; no feature advances to researched/validated.

## Decision rubric for G2

Apply TECHNOLOGY_SELECTION.md: mandatory pass/fail first (offline operation; legal compatibility; no data loss; correctness; local CPU analytical path; accessible basic workflow; target OS feasibility; replaceable boundary), then score 0–5 with weights 25/25/15/15/15/5 (correctness/fit, performance/resource, maintenance/stability, implementation/integration effort, cross-platform UX, build/package burden). Adjust weights in an ADR only if evidence demands; record weight sensitivity and never fabricate scores for untested candidates. For non-UI components, replace UX with interoperability/ergonomics.

## Unverified / blocked items (explicit list)

All items below require network, toolchain, hardware, or owner/legal action; none is invented here:
1. Online JMP doc reconciliation (R01): per-method options/defaults/parity — source_url blank for all 165 rows.
2. Crate versions/licenses/dependency graphs for faer, statrs, argmin, survival/prom, anofox, inferust, rs-stats, Arrow, Polars, DataFusion, RustFFT/realfft (R02/R03, blocked offline).
3. R04 prototype measurements (egui/Densa/GPUI), rubric scores, accessibility/DPI/fallback validation, offline build proof — no toolchain/hardware.
4. Arrow/Parquet execution: zero-copy, copies, spill, peak RSS, encode/decode cost (R05, blocked offline).
5. rsplot/Plotters/Vega-Lite rendering: precision, export fidelity, GPU/fallback benchmark (R06/R04, blocked).
6. NIST StRD certified fixtures/checksums (R07); independent R/Python oracle (V3); cross-platform V7 runs.
7. External DOE reference validation (PyDOE/AlgDesign) and license audit (R12).
8. Plugin: Arrow IPC bulk framing/memory measurement, WASI/Wasmtime prototype, OS-level sandbox spike, Python SDK license audit (R09).
9. Clean-machine install tests per target OS, graphics fallback performance, installer size/startup (R10, deferred to G3).
10. Usability feedback from representative engineers (R08, deferred to G4).
11. R09 tracked bytecode (`research/results/R09/__pycache__/host.cpython-314.pyc`, `test_ipc.cpython-314.pyc`) — OUT OF R11 SCOPE, STILL OPEN: the round-1 fix recorded but did not remove the blobs, add a .gitignore or add a guard test. Verified still tracked via `git ls-files research/results/R09/`. Requires research/results/R09/ files; must be handled in a follow-up workstream (index removal + disk deletion + .gitignore + tracked-bytecode guard test) or the gate must widen scope.
12. GPL-3.0-or-later final legal decision (R10/R03, pending owner + legal review).
13. Product name/trademark search (MASTER_PLAN unresolved).

## Drafted ADRs (architecture-decisions/, all `Proposed — awaiting owner G2 approval`)

- ADR-0001: Core stack — modular Cargo workspace; own method/result contracts on audited primitives; Arrow-native canonical model; egui/eframe+wgpu as leading (not frozen) GUI.
- ADR-0002: Data model/storage — Arrow-native immutable snapshots, sparse overlays, uint64 monotonic row IDs, Parquet objects + SQLite manifest, atomic rename, crash recovery (provisional, pending R05 measurements).
- ADR-0003: UI/rendering — desktop-first hybrid UX; egui/eframe+wgpu leading; backend-neutral versioned plot spec; exact full-data selection; f64-origin precision; explicit selection/exclusion semantics; SVG/PDF export (pending R04 measurements).
- ADR-0004: Statistical validation — own method layer, predeclared tolerances, prototype harness (R07) as baseline, NIST/Longley fixtures, independent references, QR/SVD before release certification (pending online audits and independent verification).
- ADR-0005: Plugin/security — typed registry, subprocess NDJSON control plane + Arrow IPC bulk, host-enforced timeout/cancel, no autorun, no network default, SBOM/license-notice pipeline (GPL-3.0-or-later pending).

## Recommended decisions (all pending owner approval)

No unilateral adoption. Owner must approve ADRs before production dependencies land. Do not advance feature-registry rows beyond seed; keep R04/R06/R12 harness specs as the path to real evidence.

## Follow-up tasks

| Task | Allowed path | Acceptance |
|---|---|---|
| R03 online audit (pin revisions + licenses + cargo graphs) | research/results/R03/ | Every matrix blocking_unknowns answered; adopt/adapt/study/reject per candidate |
| R04 harness run (networked, target hardware) | research/results/R04/ | rubric scores filled; raw artifacts; ADR-0003 decision |
| R05 Arrow/Parquet spike + DataFusion-vs-Polars workloads | research/results/R05/ | Raw benchmark numbers; storage ADR finalized |
| R07 NIST certified fixtures + V3 oracle | research/results/R07/ | Certified values recorded; V1/V3 evidence |
| R12 external DOE validation | research/results/R12/ | Independent comparison values |
| G2 owner review | architecture-decisions/ | ADR-0001..0005 approved or superseded with rationale |
| R09 bytecode hygiene fix | research/results/R09/ | Remove tracked `__pycache__/*.pyc`, add `.gitignore` entry + tracked-bytecode guard test (out of R11 scope; must be done in a follow-up workstream; currently still open) |

## Claim label summary

- documented: repo planning docs, report semantics.
- source_inspected: R01 registry/graph checks; R05/R07/R09/R12 offline prototype runs.
- prototype_tested: R02 stdlib baseline, R05 12 tests, R06 8 tests, R07 19 tests, R09 9 tests, R12 17 tests.
- independently_verified: none across all workstreams; the gate verifies on merge.

## Round-2 gate-fix note

- `architecture-decisions/README.md` register realigned: previously listed 14 candidate rows (001–014) that do not exist and title-mismatched titles; now lists only the 5 existing ADRs (0001–0005) with matching titles, plus a note that the remaining topics remain open sub-decisions inside those ADRs.
- R09 tracked bytecode remains OPEN; round-1 fix recorded it but did not remove the blobs. Not fixed here because research/results/R09/ is outside this task's allowed paths.
