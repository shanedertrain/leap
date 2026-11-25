# R12: DOE & community governance — research report

Scope: DOE lifecycle/factor/model/alias/profiler contracts; classical (full/fractional factorial, CCD) design-generation verification prototype; governance, contribution and release checklist. Sources read: DESIGN_OF_EXPERIMENTS.md, QUALITY_ENGINEERING.md, RELIABILITY_ENGINEERING.md, CONTRIBUTING.md, LICENSING.md, AGENT_INSTRUCTIONS.md, MASTER_PLAN.md, research/WORKSTREAMS.md, research/SOURCES.md, scripts/check.sh.

## Question and scope
What does the DOE subsystem need to be a lifecycle contract (not a standalone generator), and what evidence can be produced offline in this sandbox? Constraints: no network; no unverified claims; prototype code isolated under research/results/R12/.

## Candidate versions / links / licenses
- PyDOE / PyOptEx / R AlgDesign (named in DESIGN_OF_EXPERIMENTS.md): NOT fetched or inspected — network is unavailable. Documented as candidates only; source revisions/licenses intentionally deferred. Next step: with network, pin exact revision, license, per-file features, compare against DESIGN_OF_EXPERIMENTS.md acceptance list; record in R03/R11.
- No Rust DOE crates were inspected (no network); do not claim any.

## Source files and dependency graph
Repo files read (listed above). Prototype dependency graph: research/results/R12/doe_design.py → doe_contract.json (contract description), test_doe_design.py (unittest), .gitignore (ignore rules for `__pycache__/` and `*.pyc`). No external imports; stdlib only. The design module implements generation, alias/rank/estimability, orthogonality and relative D-efficiency evaluation. `.gitignore` alone does not untrack already-staged files, so the compiled `__pycache__/` directory is also physically removed in the committed tree; tests are run with `-B`/`PYTHONDONTWRITEBYTECODE=1` so no bytecode is recreated to be staged by a later snapshot.

## Commands and environments
- `PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest -v test_doe_design.py` (cwd research/results/R12/) — Python 3.14.8, Linux, offline sandbox. 17 tests, OK (12 lifecycle/alias/efficiency + 5 orthogonality). `-B` prevents writing `__pycache__`; the final tree contains no `.pyc`.
- Prototype artifacts: doe_design.py, doe_contract.json, report.md, test_doe_design.py, .gitignore. Compiled `__pycache__/` bytecode is not tracked and was removed from the working tree before commit.

## Results (with raw artifacts)
Prototype-tested (prototype_tested): full 2^3 factorial + center points (11 rows); principal-fraction 2^{3-1} with defining relation I=ABC (4 rows, each satisfies ABC=+1); CCD (k=3, alpha=8^{1/4}≈1.6818, 20 rows = 8 factorial + 6 axial + 6 centers); seeded randomization deterministic per seed; seeded blocking deterministic; D-efficiency relative to itself = 1.0, and the same-model-size half-fraction 2^{3-1}_{III} vs full 2^3 comparison = 0.5 (raw determinant ratio (4/8)^4, p=4) — strictly below the full reference; a candidate/reference model-size mismatch raises ValueError instead of returning an uninterpretable number; alias_set for "A" under I=ABC returns {"A","BC"}; rank detection catches duplicated-column deficiency.

Orthogonality verification (prototype_tested): `orthogonality_report` computes the column-normalised Gram matrix C_ij=(x_i'x_j)/(||x_i||||x_j||) and declares a design orthogonal for a stated term set only when every off-diagonal |C_ij| is below the declared tolerance (default 1e-9). Raw prototype outputs:
- full 2^3, terms I,A,B,C,AB,AC,BC,ABC: orthogonal=True, max |C_ij|=0.0, p=8.
- CCD k=3 with 6 centers, terms I,A,B,C: orthogonal=True, max |C_ij|=0.0, p=4. Note quadratics are deliberately excluded: A^2 vs B^2 and A^2 vs I are not orthogonal on this design.
- half-fraction I=ABC, terms I,A,BC: orthogonal=False, max |C_ij|=1.0 at columns (1,2), i.e. the A=BC alias is detected exactly.
- unbalanced full 2^2 (one extra (+,+) corner), terms I,A,B: orthogonal=False, max |C_ij|=0.2 at intercept/A, i.e. a non-zero intercept column leaks into the check.
This is a column-cosine (raw X'X) test, not a centred Pearson correlation; the contract records that distinction.

Verified by unittest: 17 tests pass (documented here as prototype_tested; not independently reproduced). The D-efficiency test asserts an exact documented value (0.5) for a nested same-p design comparison and explicitly rejects mismatched model sizes, rather than asserting an arbitrary positive number.
These are internal-consistency checks of the prototype, not validation against an external DOE reference implementation. The orthogonality test asserts a property of the generated design; it does not prove the design is optimal for any model.

## Alternatives and tradeoffs
Options: vendor PyDOE/R AlgDesign vs native implementation. Native preferred per DESIGN_OF_EXPERIMENTS.md ("Native implementation preferred for validated classical methods"). Offline sandbox prevents external numerical confirmation; external validation deferred.

## Failures and uncertainty
- CCD axial alpha convention differs across sources (rotatable vs face-centered); documented and kept as parameter.
- The prototype's blocking scheme is a deterministic round-robin, NOT optimized blocking; documented limitation.
- Fractional-design generator handling supports the principal fraction only; other fractions need additional defining/alias handling.
- Orthogonality is evaluated on the stated coded term set only; it says nothing about optimality, power or prediction variance, and quadratic/intercept correlations are expected and not treated as aliasing.
- D-efficiency conventions vary and only make sense for candidate/reference models of the same size; the prototype now enforces equal p and returns 0.0 for singular matrices. Absolute D-efficiency (with run-count normalisation) is not implemented and is deferred to the production contract.
- No external DOE package was inspected (network unavailable) — any external comparison or license audit must be deferred.

## Risk/maintenance
Numerical correctness of classical designs relies on conventions that vary across tools; efficiency conventions also vary. Maintenance risk: duplicated classical-design logic in future native implementation must reuse one shared contract.

## Recommended decision and proposed ADR
- Propose ADR: DOE as lifecycle subsystem with shared model/prediction interfaces; classical-first native implementation; optimal-design generation deferred until external references can be pinned.
- Governance: do not publish placeholder maintainer roles; keep CONTRIBUTING.md/LICENSING.md status documented; establish sign-off/DCO only after licensing review.

## Follow-up tasks
- R12 follow-up A (network-blocked): inspect PyDOE/R AlgDesign at pinned revisions; record licenses and per-file features.
- R12 follow-up B: external numerical validation (e.g., compare CCD row counts, alias tables and orthogonality/efficiency values against a published reference) before G2.
- R12 follow-up C (productionisation): move `orthogonality_report` behind the shared design-evaluation contract with typed results, and add a regression fixture for resolution IV/V designs once the generator API supports more than the principal fraction.
- R11: reconcile DOE findings; do not hard-commit to PyDOE/native until G2.

## Governance / contribution / release checklist
Contribution (documented from CONTRIBUTING.md/QUALITY_ENGINEERING.md/RELIABILITY_ENGINEERING.md):
- [ ] RFC/issue with feature ID, assumptions, planned references, affected paths, license/provenance and acceptance tests.
- [ ] Small reviewable changes; fail-first tests; cargo fmt/clippy (Rust) or equivalent lint; CI; numerical validation when applicable.
- [ ] Public quickstart using public tools; fixtures and example analysis module; contributors can implement without GUI internals.
- [ ] Supported platforms, known limitations, experimental status, migration policy, release notes documented.
- [ ] Prefer upstream contributions; credit maintainers; preserve notices.
- [ ] AI-assisted code meets same provenance/security/statistical review as human code.
- [ ] Sign-off/DCO only after license review; no unilateral relicensing rights.

Release (documented/proposed from MASTER_PLAN.md/LICENSING.md):
- [ ] License audit complete (GPL-3.0-or-later proposed; final legal decision recorded in ADR); MIT/Apache-2.0 only if genuinely separable; no unlicensed/ambiguous code.
- [ ] LICENSE/NOTICE/ACKNOWLEDGMENTS/THIRD_PARTY_LICENSES per LICENSING.md process; cargo-deny/cargo-about equivalents including non-Rust assets.
- [ ] Public decision records (ADRs), code of conduct, security reporting and support channels with real addresses (not invented).
- [ ] Designated maintainers and succession plan; independent reviewer gate before release.
- [ ] SBOM/license compatibility re-checked on actual shipped artifact, not just manifest.
- [ ] Release notes and migration policy published before G6.

Unresolved: exact GPL/AGPL disposition, product name (unresolved per MASTER_PLAN.md), trademark search, maintainer/succession structure — all need owner/legal review.

## Claims inventory
- documented: all repository statements above.
- source_inspected: none (no external source was fetched).
- prototype_tested: DOE design generation/alias/efficiency/rank/orthogonality prototype and its 17 unittest checks (this report) — internal self-consistency only.
- independently_verified: none yet; requires external reference implementation/network.
