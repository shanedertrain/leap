# LEAP — Linked Exploratory Analysis & Plotting

**License:** `GPL-3.0-or-later` · **Status:** G3 Offline Vertical Slice approved (2026-11-25); G4 Core Statistics & Exploration Alpha in progress.

**Objective:** build a free, open-source, Rust-first, native desktop statistical engineering application for interactive data exploration, regression, DOE, quality, and reliability. Reuse compatible open-source code and clean-room design patterns with full attribution. All core functionality works 100% offline on ordinary workstations with zero subscription fees, accounts, or cloud dependencies.

## Start here

1. Read `MASTER_PLAN.md` and `PROJECT_VISION.md`.
2. Read `AGENT_INSTRUCTIONS.md` before creating or dispatching tasks.
3. Register the research workstreams in `research/WORKSTREAMS.md` and `research/workstreams.json`; use `templates/MISSION.md` for individual missions.
4. Use `TECHNOLOGY_SELECTION.md`, `UPSTREAM_REUSE.md`, `LICENSING.md`, and `benchmarks/BENCHMARK_PROTOCOL.md` to guide evidence gathering. No technology candidate marked provisional is a final selection.
5. Freeze architecture through the ADR process in `architecture-decisions/README.md` after evidence review.
6. Implement the offline vertical slice, then expand against `feature-registry/features.csv` and `ROADMAP.md`.

## Package map

| File | Purpose |
|---|---|
| MASTER_PLAN.md | Scope, dependency graph, gates, sequencing, definition of done |
| PROJECT_VISION.md | Product principles and non-goals |
| ARCHITECTURE.md | Proposed crate boundaries and dependency rules |
| TECHNOLOGY_SELECTION.md | Candidate evaluation and decision gates |
| DATA_MODEL.md | Dataset semantics, snapshots, edits and persistence |
| STATISTICAL_ENGINE.md | Analysis contracts, provider boundary, prediction |
| VISUALIZATION_ENGINE.md | Plot grammar, linked selections, rendering and export |
| DESKTOP_UI.md | UX, accessibility and vertical-slice workflows |
| DESIGN_OF_EXPERIMENTS.md | Design lifecycle, constraints and acceptance |
| QUALITY_ENGINEERING.md | SPC, capability, measurement systems |
| RELIABILITY_ENGINEERING.md | Censoring, lifetime and reliability methods |
| SIGNAL_PROCESSING.md | Engineering time series and DSP |
| PLUGIN_ARCHITECTURE.md | Extension and automation interfaces |
| AI_INTEGRATION.md | Optional user-controlled AI and MCP |
| VALIDATION_STRATEGY.md | Numerical correctness and statistical review |
| PERFORMANCE_REQUIREMENTS.md | User hardware, resource budgets and SLOs |
| SECURITY.md | Threat model and mitigation |
| PACKAGING.md | Standalone cross-platform releases |
| LICENSING.md | License policy and compatibility gate |
| UPSTREAM_REUSE.md | Candidate inventory and provenance requirements |
| CONTRIBUTING.md | Governance and public contribution model |
| AGENT_INSTRUCTIONS.md | Fleet execution, tasks and independent gate |
| ROADMAP.md | Release milestones and dependencies |
| FEATURE_PARITY.md | Registry methodology and scope |
| research/ | Research workstreams and primary-source starting points |
| feature-registry/ | Seed feature registry and schema |
| architecture-decisions/ | Decision register and ADR template |
| benchmarks/ | Workloads, measurement method and result template |
| templates/ | Mission, implementation, statistical review, provenance templates |

**Evidence policy:** This is a proposed planning baseline, not a claim that repositories were benchmarked, statistical methods validated, licenses cleared, or software implemented. All upstream capabilities, compatibility and maintenance claims must be checked against pinned source revisions. The feature registry is a deliberately broad seed; R01 must reconcile it against official product documentation. Do not mark features complete on the basis of this package.
