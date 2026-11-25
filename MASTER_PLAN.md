# Master plan

## Mission

Deliver a coherent, professional, native desktop application for statistical analysis, engineering experiments, quality and reliability, without subscription fees, accounts, internet, proprietary data formats or dependence on our compute infrastructure. The official distribution remains free. Use established open-source components rather than recreate them for their own sake. Preserve scientific rigor and upstream obligations.

## Decisions versus hypotheses

| Decision | Status |
|---|---|
| Free official builds, open development, offline operation | Required |
| Native Rust-first application with headless analytical core | Required |
| Optional AI, optional external integrations, CPU analytical path | Required |
| Open documented project format, reproducible methods | Required |
| GPL-3.0-or-later application | Proposed, subject to exact license audit |
| Arrow-native canonical representation, stable logical IDs | Architectural baseline, validate via prototypes |
| Parquet/SQLite storage | Leading proposal; crash-consistency prototype required |
| egui/eframe + wgpu; rsplot adapter | Leading candidate, not frozen |
| DataFusion vs Polars | Decision pending workload measurements |
| Native statistical libraries vs bundled Python/R | Decide method by method |
| Product name | Unresolved; conduct trademark/name search before launch |

## Phase dependency graph

```mermaid
flowchart TD
  C[Charter and research missions] --> F[Feature and statistical library audit]
  C --> U[Upstream and license audit]
  C --> P[Desktop/data/plot prototypes]
  C --> V[Validation and UX research]
  C --> S[Security, packaging, extension research]
  F --> D[Architecture synthesis and ADRs]
  U --> D
  P --> D
  V --> D
  S --> D
  D --> M[Offline vertical slice]
  M --> A[Core statistics and data exploration alpha]
  A --> B[DOE, quality, reliability engineering beta]
  B --> R[Stable engineering release]
  R --> X[Advanced analytics and broader parity]
```

Research may run in parallel. Prototype interfaces are disposable, not permanent public APIs. Do not allow parallel implementation work to lock in an unreviewed dependency or incompatible schema. The synthesis mission owns the reconciled architecture proposal; an owner must approve ADRs before production expansion.

## Gates

| Gate | Required evidence | Exit rule |
|---|---|---|
| G0 Charter | This package, scoped workstreams, owner and repository identified | Owner accepts constraints and research priorities |
| G1 Research | R01–R12 evidence reports, pinned dependencies, known gaps and license inventory | Independent review; no missing evidence silently treated as success |
| G2 Architecture | Approved ADRs, representative benchmark raw results, threat model, compatibility review, schema sketches | Choose GUI/query engine and baseline project format or explicitly defer with containment plan |
| G3 Vertical slice | Clean offline installation; desktop and CLI same results; edit/select/fit/profile/save/reopen | All vertical-slice tests and validated regression pass; independent gate signs off |
| G4 Alpha | Feature registry P0 release subset, reference data, workflow and accessibility checks | No unresolved critical correctness, data-loss or security issue |
| G5 Engineering beta | Classical and optimal DOE subset, SPC, capability, Gage R&R, survival subset, profiler | Independent statistical review and cross-platform acceptance |
| G6 Stable | Signed artifacts, license notices/source delivery, migration/recovery tests, documented limitations, support matrix | Release owner approval, public source and reproducible build instructions |
| G7 Expansion | New feature-specific gates | No regression of established contracts or resource limits |

A gate may be waived only by explicit recorded owner decision, except license obligations, essential safety/correctness, and the offline requirement cannot be waived for release. Failed validation means feature remains experimental/unreleased, not that tolerances are widened after seeing failures.

## Vertical slice (G3)

On a clean workstation without Python/R/Rust or network access: launch application; import CSV and Parquet; assign units and modeling type; sort/filter/edit a cell; undo/redo; create linked scatter and histogram; select records without implicitly excluding others; explicitly fit OLS on a selected subset; display coefficients, uncertainty, residual diagnostics and a simple prediction profiler; change source data and see stale-result indication; save/reopen project; execute equivalent analysis from CLI; export a figure and structured results. Verify immutable snapshots and correct row identity after sort/compaction. Crash during save and recover either a valid old or new version. CPU statistical path and supported graphics fallback required. No separate service installation, external API or fleet network allowed.

## Definition of done (all features)

- Stable registry ID, method and assumptions documented; options and defaults explicit.
- User-visible path and headless path use shared contracts; typed inputs/outputs and useful errors.
- Fail-first tests, independent reference fixtures where applicable, edge cases, and integration tests; statistical approval for numerical changes.
- Cancellation, memory and resource policy checked; no blocking UI work; no unsafe deserialization or silent approximation.
- Provenance and dependency license evidence; notices updated; no unexplained copied code.
- Documentation, accessibility checks where applicable, project migration compatibility; benchmark regressions evaluated.
- Gate evidence and independent review recorded; feature status only advances after review.

## Risk register

| Risk | Mitigation / owner workstream |
|---|---|
| Plausible wrong statistical answers | R02/R07, independent references, explicit conventions, numerical review |
| GUI toolkit unsuitable for desktop editing/accessibility | R04/R08, full workflow prototypes, fallback decision |
| Arrow version mismatches and data copies | R05, interface and allocation profiling |
| Large datasets exceed memory | R05/R10, paged reads, spill, bounded cache, fail clearly |
| Dependency abandonment | R03, pinned revisions, narrow adapter boundaries, upstream contribution |
| Copyleft incompatibility | R03/R10, exact source audit before copying |
| Agent-produced fragmented architecture | R11, versioned contracts, allowed-path tasks, dependency lint |
| Uninstallable bundled runtimes | R10, clean offline OS tests, wheel and native dependency inventory |
| Untrusted project/code execution | R09/R10, no autorun, trust model and hostile-file tests |
| Scope explosion | Registry priorities, end-to-end milestones, release explicit subsets |
| Over-optimization to dev hardware | Fixed reference laptops and integrated graphics, actual measurements |
| False feature parity claims | Official-doc reconciliation, validated status per method and option |

## Planning and reporting cadence

Each mission produces artifacts under its own research/ADR/benchmark paths, references exact revisions and identifies unresolved decisions. The owner approves missions and architecture changes. A coordinator can reconcile evidence manually or through existing fleet mechanisms; do not require future orchestration capabilities. Record decisions in ADRs rather than changing foundational policy in individual task notes. Treat estimates as relative effort until prototype throughput and review capacity are known.
