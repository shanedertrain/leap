# R02 — Numerical ecosystem audit

Status: research (G1). Not a shipped decision; no crate is adopted by this report. Every claim is labeled `documented`, `source_inspected`, `prototype_tested`, or `independently_verified`. This sandbox has **no network, no cargo and no vendored crate sources**, so every Rust-crate claim is at most `documented` (role taken from this project's own documents) and is additionally marked `needs_online_audit`. No Rust crate here is `source_inspected` or `independently_verified`. Do not adopt a crate from this report alone.

## Question and scope

Which provider should implement each statistical method — an audited Rust crate, an isolated Python/R provider, or our own implementation — and what independent reference do we validate against?

In scope: per-method Rust-vs-provider decision matrix for the P0/P1 method list in STATISTICAL_ENGINE.md (descriptive, distribution functions, t tests, OLS QR/SVD, ANOVA, correlations, chi-square/GOF, regression inference, DOE/optimal designs, survival, numerical optimization); the offline Python standard-library baseline references that make a numerical comparison possible without network access.

Out of scope: DOE contracts and design algorithms (R12), validation fixtures/tolerances/CI harness (R07), provenance registry updates (R03), DSP/FFT selection (signal-processing workstream; RustFFT/realfft are recorded as deferred here, not evaluated), production integration (post-G2).

This revision also fixes two review findings on the previous attempt in this branch: (a) committed `__pycache__/*.pyc` artifacts removed from the tree, and (b) `candidate_matrix.json` rebuilt as a per-method matrix instead of the same 12-crate list repeated for every method.

## Candidate versions / links / licenses

Links are the ones this project already records (UPSTREAM_REUSE.md, TECHNOLOGY_SELECTION.md); they are `documented`, not re-verified here. **No version numbers or license texts are asserted**: crates.io is unreachable, so `version` and `license` are both `needs_online_audit` in `candidate_matrix.json`, and the unit tests assert that no version/license claim appears without an audit.

| Crate | Documented role (source) | License | Version | Evidence |
|---|---|---|---|---|
| faer | dense linear algebra (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| statrs | statistics: descriptive/distributions/regression (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| ndarray | dense array container (TECHNOLOGY_SELECTION.md) | needs_online_audit | needs_online_audit | `documented` |
| nalgebra | linear algebra (TECHNOLOGY_SELECTION.md) | needs_online_audit | needs_online_audit | `documented` |
| argmin | optimization (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| sprs | sparse linear algebra (TECHNOLOGY_SELECTION.md) | needs_online_audit | needs_online_audit | `documented` |
| inferust | statistical inference (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| anofox-regression | regression modelling/inference (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| anofox-statistics-rs | statistical tests/procedures (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| rs-stats | statistics (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| survival/prom | survival analysis (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) | needs_online_audit | needs_online_audit | `documented` |
| RustFFT, realfft | DSP/FFT (TECHNOLOGY_SELECTION.md DSP row) | needs_online_audit | needs_online_audit | `documented`, deferred to the DSP workstream |

Repository URLs: see UPSTREAM_REUSE.md (`faer-rs`, `statrs-dev/statrs`, `argmin-rs/argmin`, `sipemu/anofox-regression`, `sipemu/anofox-statistics-rs`, `docs.rs/inferust`, `ejmahler/RustFFT`, `HEnquist/realfft`). They are not retyped as new citations here and were not fetched in this sandbox.

## Source files and dependency graph

Rust dependency graphs are **not inspectable offline** (`needs_online_audit`): no cargo metadata, no vendored sources, no `Cargo.toml` for these crates in the repo. What R02 does record is the *method → role* dependency graph it will use for the audit, in machine-readable form:

- `candidate_matrix.json` (`schema_version: 2`) — per method: `candidates[]` (`primary`/`secondary`/`support` with a rationale), `own_implementation`, `deferred[]` with a per-crate reason, `reference_implementation`, `recommended_provider: not_decided`, `decision_status: needs_online_audit`, `blocking_unknowns[]`; plus a crate inventory and an `online_audit_checklist`.
- Files in this directory (all `prototype_tested`, Python stdlib only): `distributions.py`, `ols_qr_reference.py`, `test_baseline.py`.

Resulting shape of the audit (per-method, not per-crate): OLS → faer (decomposition) + anofox-regression/own inference; descriptive and distributions → statrs (or own); t tests/ANOVA/GOF → own statistic + statrs distributions, with anofox-statistics-rs/inferust/rs-stats as alternatives; optimization → argmin; survival → survival/prom; DOE → own + faer/argmin support. sprs (sparse designs), RustFFT/realfft (DSP) and ndarray/nalgebra (containers/backends) are explicitly deferred per method rather than listed as candidates everywhere.

## Commands and environments

Environment: Python 3.14.8 (`/usr/bin/python3`, CPython), `git` 2.56.0, no network, no Rust toolchain, worktree at commit `6437978`.

Commands actually run (and their real output):

1. `python3 -B -m unittest discover -s research/results/R02 -p "test_*.py" -v` → `Ran 15 tests in 0.004s` / `OK`.
2. `PYTHONPYCACHEPREFIX=/tmp/r02pyc bash scripts/check.sh` → `OK: JSON, CSV, and research report checks passed`, then `Ran 15 tests in 0.004s` / `OK`, exit 0. `PYTHONPYCACHEPREFIX` redirects `py_compile` bytecode out of the repository so the project check cannot dirty the tree with `__pycache__` (see the probe below).
3. `git ls-files research/results/R02/` → six tracked paths, no `__pycache__` entries.
4. Premise probe in a throwaway repository (`/tmp/probe_pyc`): create a tracked `__pycache__/*.pyc`, then add a subdirectory `.gitignore` with `__pycache__/` + `*.pyc` and `git rm --cached` the pyc. Results: `git check-ignore -v` reports the file ignored; after re-running `py_compile`, `git add -A --dry-run` stages nothing; but a later commit that re-adds the blob (`A` status) puts it back in the tree regardless of the ignore rule.

## Results with raw artifacts

Offline baseline references (`prototype_tested`). They exist so that each candidate crate can later be compared against an independent implementation with predeclared tolerances (V1/V3-style evidence in VALIDATION_STRATEGY.md):

- `ols_qr_reference.py` — Householder QR OLS, intercept supplied by the caller, `s2 = RSS/(n-p)`, standard errors from the inverse of `R`, explicit `dof`, rank-deficiency raises instead of silently returning a least-squares solution.
- `distributions.py` — normal pdf/cdf via `math.erf` (documented identity Φ(x)=½(1+erf(x/√2))), regularized incomplete gamma P/Q by series/continued fraction, chi-square CDF via P(k/2, x/2), `sample_mean_variance` with ddof.
- `test_baseline.py` — 15 unit tests, all passing: known values (Φ(0)=0.5, Φ(±1.959963984540054)≈0.975/0.025), documented identities (P(½,x)=erf(√x), P(1,x)=1−e^−x, chi2(2) CDF = 1−e^−x/2), pdf/cdf numeric-integration consistency, exact-fit OLS, residual orthogonality, closed-form 2-parameter agreement (seed 42, 8 decimals), dof/s2 consistency, rank-deficiency raising.

Matrix-validity tests (`prototype_tested`, this revision) — these encode the review finding so it cannot silently regress:

- `TestCandidateMatrix.test_every_method_has_candidates_and_deferrals` — every method has candidates, a non-empty `deferred` list, no crate both a candidate and deferred, every referenced crate exists in the inventory, and no method lists the whole inventory (`len(candidates) < len(crates)`).
- `test_status_labels_are_from_the_declared_set`, `test_no_version_or_license_is_invented`, `test_every_method_states_a_decision_and_blockers`.

Raw output: `Ran 15 tests in 0.004s / OK` (see commands above).

Not measured: any timing or Rust-vs-Rust performance comparison (`needs_online_audit`; no Rust toolchain here). No crate was executed, so nothing in this directory is `independently_verified` for a Rust candidate.

## Alternatives and tradeoffs

- **Rust-native (faer/statrs/anofox/inferust)**: expected fastest native path, single toolchain, no bundled interpreter; risk is unverified coverage, tail accuracy and license. Blocked until the online audit.
- **Bundled Python provider (SciPy/statsmodels)**: broad, well-tested coverage and a genuinely independent oracle for V3; cost is a bundled runtime, packaging/licensing burden and a second numeric semantics to pin. STATISTICAL_ENGINE.md permits it only where Rust is less correct or lacks coverage.
- **Own implementation on Arrow buffers + an audited decomposition**: full control of conventions (missingness, ddof, tails, rank reporting) and no extra crate surface; cost is maintenance of special functions, which is exactly where crates are cheap and our time is expensive.
- **Hybrid (recommended for G1 planning)**: own statistical procedure and result contract on top of audited primitives, with the Python stdlib baseline as the independent reference. This is a *direction*, not a decision: every method keeps `recommended_provider: not_decided` until the online audit and R11 synthesis.

## Failures and uncertainty

- **Crate claims are blocked.** No network/cargo/vendored sources: versions, licenses, dependency trees, MSRV, API surface, tail behaviour and test quality are all `needs_online_audit`. Next step is the `online_audit_checklist` in `candidate_matrix.json`, executed by R03 with pinned revisions.
- **Nothing is `independently_verified`.** The stdlib baseline is independent of any crate but has no third-party oracle here: the incomplete-gamma series/CF split (`x < a+1`) follows the Numerical Recipes algorithm, is checked only against documented identities and one exponential-tail identity, and has not been cross-checked at |x| ≫ a.
- **Coverage gaps in the baseline.** No t, F, beta, gamma-quantile, correlation, ANOVA, KM or optimization reference yet. Each is called out in the matrix's `reference_implementation` field as "none yet".
- **OLS reference limitations.** No column pivoting, so rank-deficient or near-singular designs raise instead of returning a rank-revealing least-squares solution; single-threaded pure Python, unsuitable as a performance benchmark.
- **Premise escalation (repeated prior failure).** The previous two attempts both assumed that *"untracking the `.pyc` blobs and adding `.gitignore` keeps them out of the tree"*. The probe in this worktree disproves that assumption as a guarantee: commit `c86a481` deleted the three blobs and added `research/results/R02/.gitignore`, yet the immediately following commit `6437978` re-added all three (`A` status) even though the parent tree contained the ignore rules. Ignore rules only filter *untracked* paths at `git add` time; they never remove a blob another step adds, and `git check-ignore` reports nothing for paths already in the index. Materially different approach taken here, grounded in that probe: (1) `git rm --cached` the three blobs so they are absent from the index, (2) keep the `.gitignore` (belt) but do not rely on it, (3) remove the `__pycache__` directory from disk as the final action so a *forced* add has nothing to pick up, (4) stop generating the artifacts at all by running tooling with `-B`/`PYTHONPYCACHEPREFIX` and by setting `sys.dont_write_bytecode = True` before the sibling imports in `test_baseline.py`. Residual risk: the gate's own `py_compile` regenerates bytecode in any tree it runs in; if the harness force-adds after that check, the only durable fix is a repository-root `.gitignore` (outside this task's scope, see follow-up 1).
- **`survival/prom` naming.** The inventory names the crate pair "survival / prom" without separating them; the matrix records it as one inventory key and the audit must split it.

## Risk / maintenance

- Unverified or abandoned crates: pin exact revisions via R03, require per-method verification, and keep a thin adapter so a crate can be replaced without touching the result contract.
- Convention drift (tails, ddof, SS types, censoring codes) is a bigger correctness risk than raw speed: the result contract in STATISTICAL_ENGINE.md must carry the convention explicitly, and R07 must predeclare tolerances before any candidate is measured.
- Two statistics crates (statrs + rs-stats + anofox) is a maintenance smell; the matrix defers each crate per method so the audit resolves overlap instead of stacking providers.
- The Python baseline is evidence, not a shipping dependency: it must stay stdlib-only so it runs on any CI without installs.

## Recommended decision and proposed ADR

Proposed ADR (to be decided at G2, synthesized by R11 — not decided here):

- Title: Statistical provider boundaries — own method layer, audited primitive crates, offline independent references.
- Decision proposed: implement the method layer (procedure, conventions, diagnostics, result contract) ourselves; take linear algebra from one audited backend (faer or nalgebra, chosen by benchmark and rank-revealing capability) and distributions from one audited statistics crate (statrs first, others only for a demonstrated gap); use `argmin` behind our own optimizer abstraction for MLE/profile work; use `survival/prom` for survival if its conventions match; keep the Python stdlib baseline in `research/` as the independent reference and allow a bundled Python provider only for a method the audit shows Rust cannot do correctly.
- Every method keeps `recommended_provider: not_decided` / `decision_status: needs_online_audit` until its `blocking_unknowns` are resolved. Do **not** describe statrs, anofox, inferust or rs-stats as validated.
- Exit strategy: adapters at the provider boundary; a crate can be swapped for an own implementation or a Python provider without changing the registry schema.

## Follow-up tasks

1. Repository hygiene (owner: any R02/R07 task with root scope): add `__pycache__/` and `*.pyc` to a repository-root `.gitignore` so a force-add after `scripts/check.sh` cannot re-introduce bytecode; verify `git ls-files | grep -c '\.pyc$'` is 0. Allowed paths: `.gitignore`.
2. R03 online audit (allowed paths: `research/results/R03/`): execute `online_audit_checklist` for faer, statrs, anofox-regression, anofox-statistics-rs, inferust, rs-stats, survival/prom, argmin; record pinned revisions, license text, dependency tree, MSRV, test quality; acceptance = every matrix `blocking_unknowns` entry answered with a source reference, and `research/SOURCES.md` updated.
3. R07 validation harness (allowed paths: `research/results/R07/`): adopt `distributions.py` / `ols_qr_reference.py` as V1/V3 references, add NIST StRD fixtures, predeclare `atol/rtol` policies per method; acceptance = candidate-vs-reference comparison report with raw outputs.
4. Extend the baseline (allowed paths: `research/results/R02/`): add t/F/beta quantiles, Pearson/Spearman with tie handling, one-way ANOVA on a balanced design, Kaplan-Meier on a hand-computed risk set; acceptance = tests derived from documented identities, `Ran N tests / OK` in the report.
5. R11 synthesis (allowed paths: `architecture-decisions/`): resolve `not_decided` per method into ADRs once 2–4 return; acceptance = each method has a decided provider or an explicit deferral with a containment plan.
