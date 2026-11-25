# R01 — Feature inventory / JMP parity audit

**Question/scope.** Reconcile `feature-registry/features.csv` (165 seed rows, 11 domains, priorities P0 55 / P1 37 / P2 70 / P3 3) against `FEATURE_PARITY.md` and the domain docs (`STATISTICAL_ENGINE.md`, `DESIGN_OF_EXPERIMENTS.md`, `QUALITY_ENGINEERING.md`, `RELIABILITY_ENGINEERING.md`, `SIGNAL_PROCESSING.md`), i.e. confirm consistent IDs, methods/variants, inputs/outputs, options/defaults, P0/P1/P2 gates, and list items needing online JMP doc verification. No network access in this sandbox; no online JMP claims are made.

**Candidate versions/links/licenses.** Not pinned. `source_url` is deliberately blank for all 165 rows (README: "blank until verified"). The candidate references in the CSV (statrs/faer/Anofox/SciPy/R, PyDOE/PyOptEx/AlgDesign, R survival/lifelines, RustFFT, scikit-learn, rsplot/Rerun, etc.) are research leads, not confirmed providers — documented, not verified. No external URLs or crate versions are invented here.

**Source files and dependency graph.** Inputs: FEATURE_PARITY.md (lifecycle `seed -> researched -> specified -> implemented -> validated -> released`, no validated claim without V1–V8 evidence), feature-registry/README.md (schema), features.csv, the five domain docs. Dependency graph (data/plot/model/doe/quality/reliability/stats/workflow/advanced/dsp/specialty) was parsed in-repo: acyclic, all referenced IDs resolve, no P0/P1 row depends on a later-priority row.

**Commands/environments.** Environment: git worktree, Python 3, no network. Commands: CSV parse and graph checks via Python heredocs (details in audit.json); gate check is intentionally left to the gate (`the gate runs the project's check on your merge; do not run it.`).

**Results.**

- Structural reconciliation (source_inspected): all 165 rows valid; unique IDs; 10 columns each; blank source_url/evidence_path as designed; dependency graph acyclic with no dangling references; priority ordering consistent (no P0 depends on P2/P3).
- No row claims validated status; all remain `seed`, matching `FEATURE_PARITY.md` (no parity claim before independent evidence).
- Completeness vs JMP: **cannot be assessed offline**. Official JMP docs are unreachable, so every per-method parity claim (methods/variants, inputs/outputs, options/defaults, P0/P1/P2 gate assignment) is documented only from our own docs, not from JMP. Full list in audit.json.

**Alternatives/tradeoffs.** (1) Fill blank source_url/options/defaults now — rejected, would fabricate verification. (2) Split rows into per-method specs — deferred, README explicitly permits either; keeping CSV schema unchanged avoids breaking downstream tasks. (3) Advance rows to `researched` — rejected, nothing is researched yet beyond this audit.

**Failures/uncertainty.** No numeric or doc verification was possible; DSP/AI rows (dsp.*, workflow.ai) are extensions, not JMP parity. P3 specialty rows lack reference URLs. All external references unverified.

**Risk/maintenance.** Wrong parity denominator risk if totals are reported elsewhere; keep registry as seed until R11 reconciles with R02–R10 evidence. Stable IDs must not change; use deprecation, not reuse.

**Recommended decision.** Keep features.csv structurally as-is (valid seed); do not mark any feature researched/specified/implemented/validated. R01 delivers the reconciliation baseline and the blocked list. Proposed ADR: none proposed by R01 alone; owner decision after independent review of this report.

**Follow-up tasks.**

- Online JMP doc pass (blocked: network): per-method parity, options/defaults, JMP version/date recording. Acceptance: source_url + method conventions recorded per row, claims labeled.
- R02 (numerical ecosystem) and R07 (validation) consume the stats/model/quality/reliability rows.
- R12 (DOE) consumes doe.* rows.
- Allowed paths: feature-registry/, research/results/R01/.

**Claim labels.** documented = repo docs/CSV claims; source_inspected = CSV/graph checks executed on the repo; prototype_tested = none; independently_verified = none. Anything marked `blocked/deferred` above (online JMP verification, version pinning, NIST reconciliation) is not ready for parity claims.
