# Instructions for the development agent fleet

## Operating mandate

Build a free, open-source, Rust-first, standalone native statistical application. The fleet is a development environment only. Never ship dependencies on fleet services, private gateways, model endpoints or our server hardware. Read charter, master plan, architecture and relevant domain documents before dispatch. Do not implement broad product features before G2; research prototypes are isolated and disposable. Reuse compatible upstream components with attribution. Prioritize correctness, cohesive user workflows and maintainability.

## Task lifecycle

Use existing owner-approved mission/task workflow. Planner proposes bounded tasks with explicit dependencies, allowed paths, acceptance criteria, references, deliverables and evidence. Dispatcher leases tasks using existing mechanisms; each worker uses an isolated worktree/sandbox. Avoid multiple tasks editing shared schemas simultaneously. Do not assume nested delegation or new coordinator capabilities are available. Respect current concurrency and compute budgets; no hardcoded fleet machine/model assumptions in project. Gate independently verifies mergeability, scope, fail-first tests, architecture rules, numerical evidence and license/provenance. Only land via existing gate/owner process; no bypass. Owner reviews G1/G2 and unresolved licensing decisions. Public project CI must reproduce essential checks without fleet infrastructure.

## Research output

Each R mission creates `research/results/<ID>/report.md`, machine-readable candidate/feature results where relevant, exact sources/revisions, commands, environment, raw results, failures, known limits, recommendation and proposed ADR. Do not mark research complete from a README alone; distinguish documented, source-inspected, prototype-tested and independently verified claims. Use public primary docs and source; no invention of APIs or citations. If no feasible test, explicitly block/defer. R01 updates seed feature registry; R03 updates provenance/compatibility; R04–R06/R10 record benchmark files; R07 defines validation fixtures; R11 reconciles decisions after other workstreams.

## Implementation output

Use templates/IMPLEMENTATION_TASK.md and STATISTICAL_REVIEW.md. New module uses shared contracts, no GUI coupling, no direct access to mutable global dataset. Prefer typed APIs, stable IDs, versioned schemas, cancellation, structured errors and resource limits. No speculative dependency addition or architectural change without ADR. Minimize unsafe, explain invariants and audit FFI. Python code if needed uses Python 3.12+ (subject to bundle support), type hints, pathlib, standard/third-party/workspace import groups, guarded main examples. Keep dependencies pinned and offline runtime. Provide original/adapted source provenance; do not claim independent implementation when ported. Write tests before fix/implementation where practical; gate must independently run them.

## Merge criteria

- Correct task scope, no unrelated edits; schema/API changes approved; code builds and lint/tests pass.
- Reference validation and independent numerical review for stats; explicit assumptions and limitations; correct row scope and reproducibility.
- Performance budgets, UI nonblocking, cancellation, no data loss; integration test if user-facing.
- Security/permissions and offline tests where applicable; no private endpoints or credentials.
- Exact upstream licenses and provenance; update registry and docs; independently review evidence.
- No fake benchmarks, test fixtures, completion claims, or suppressed failures. If blocked, return evidence and proposed follow-up, not partial code labeled finished.

## First dispatch order

Register R01–R10 and R12; R11 waits on their results. Start feature audit, upstream audit, validation framework and shared benchmark protocol in parallel. Research prototypes use a shared synthetic data contract, but do not land experimental dependencies into production. After G2 approval, establish minimal workspace and CI, dataset/analysis contracts, persistence and vertical slice. Split P0 modules only after interfaces and representative end-to-end tests exist. Statistical validation is a separate assignment from method implementation.
