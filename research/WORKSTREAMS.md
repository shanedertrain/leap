# Research missions (G1)

All missions produce report, exact sources and revision hashes, raw reproducible evidence, risks, recommendation and proposed ADRs. Use templates/MISSION.md. Workstreams are not a claim of completed research. Prototype code belongs in isolated branches or research fixtures; do not merge unapproved production dependencies. R11 follows all other missions, including R12. Split large missions into narrow owner-approved tasks.

| ID | Mission | Required evidence and acceptance |
|---|---|---|
| R01 | JMP/JMP Pro feature audit | Reconcile CSV with official current docs, methods/variants, inputs/outputs, options/defaults, workflow and references. Record doc version and differences. No undocumented parity claim. |
| R02 | Numerical ecosystem audit | Inspect faer/statrs/Anofox/inferust/etc.; per-method candidate matrix, independent baseline scripts and small numerical comparisons, package/license inventory, unsupported methods, Rust vs provider decision. |
| R03 | Upstream source/reuse audit | Octa, Densa, Rerun, rsplot, GPUI, JASP/jamovi, NIST and additional candidates. Pin source revisions, actual crate/file boundaries, data ownership, UI coupling, licenses and provenance. Produce adopt/adapt/study/reject decisions, narrow integration proofs. |
| R04 | Desktop prototypes | Equivalent egui/Densa/GPUI vertical UX workflow, same dataset/API and hardware; grid, editing, docking, plots, linked selection, accessibility, DPI, fallback, builds. Score using technology selection rubric (TECHNOLOGY_SELECTION.md). |
| R05 | Data model/query prototypes | Arrow-native snapshots/patches/IDs, query engine comparison, Arrow conversions, spill, edits/compaction and crash recovery, actual copies and memory, semantic tests and candidate ADR. |
| R06 | Rendering/graph grammar | rsplot and alternative renderer tests; scatter vs dense line, exact brushing, f64-origin precision, SVG/PDF export, density, plot spec and selection contract. |
| R07 | Statistical validation | Build reproducible NIST/reference harness, OLS and distribution fixtures, independent oracles, edge-case/tolerance policy, method review and CI plan. |
| R08 | UX research | Representative engineer workflows, compare interaction patterns, paper sketches/prototypes, keyboard/accessibility review, terminology and user feedback; acceptance journeys. |
| R09 | Plugin/automation | Typed registry, subprocess handshake/IPC, CLI and MCP offline, trust and resource limits, crash/cancel prototype; WASI feasibility, not mandatory. |
| R10 | Packaging/security/licensing | Clean offline installation proof for targets, bundle runtime if required, platform/graphics constraints, resource policy, threat model, SBOM/license compatibility and reproducibility plan. Coordinate with R03. |
| R12 | DOE and community | Experiment lifecycle/factor/model/profiler contracts, design-generation audit and classical/optimal verification proof; governance, contribution and release policy. |
| R11 | Architecture synthesis | After R01–R10 and R12: consolidate evidence, conflicts, decision rubric and ADRs; reconcile feature/roadmap gates, unresolved risks and owner approvals. No unilateral selection. |

## Cross-workstream coordination

R04–R06 use benchmark protocol and shared synthetic dataset schema; R05 provides a provisional adapter contract before UI prototypes, not a frozen API. R02 and R07 agree on method conventions and independent reference scripts before evaluating implementations. R03 and R10 share exact dependency and distribution inventory. R12 aligns with analysis/prediction contracts and registry. R11 must explicitly report any missing tests or unverified OS/compatibility claims; gate cannot be declared passed from documentation only.

## Report structure

Question and scope; candidate versions/links/licenses; source files and dependency graph; commands and environments; results with raw artifacts; alternatives and tradeoffs; failures and uncertainty; risk/maintenance; recommended decision and ADR; follow-up tasks with allowed paths and acceptance. Label each claim `documented`, `source_inspected`, `prototype_tested`, or `independently_verified`.
