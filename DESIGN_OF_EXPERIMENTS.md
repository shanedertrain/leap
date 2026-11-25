# Design of Experiments (DOE)

Treat DOE as a lifecycle subsystem, sharing model/prediction interfaces rather than a standalone design generator. User defines objective/responses, factors (continuous/discrete/ordinal/categorical/mixture), ranges/levels, units, feasible combinations, hard-to-change factors, block/whole-plot structure, cost, run budget, desired terms, replicates/center points and randomization restrictions. Distinguish design variables from nuisance factors and observed covariates. Save coded and natural units, factor order, candidate set, constraints, seed, algorithm/version, term matrix, run order, block IDs and design provenance.

## Staged coverage

Classical: full/fractional factorial with generators and resolution, Plackett-Burman, central composite, Box-Behnken, Latin hypercube, randomized blocks, Taguchi designs with stated limitations. Advanced: definitive screening, D/A/I-optimal and other justified criteria, constrained candidate spaces, mixture designs, split-plot/hard-to-change, augmentation, sequential/Bayesian experimentation. Design evaluation: rank/estimability, alias matrix, confounding, degrees of freedom, efficiency relative to stated reference, prediction variance, power under explicit variance/effect assumptions, leverage, space filling and constraint feasibility. No misleading claim of global optimum for heuristic search.

## Workflow

1. Specify objective and design, validate constraints and estimability; warn when run budget cannot support requested model.
2. Generate design and evaluate, compare alternatives and tradeoffs; seed randomization, separate standard vs actual execution order.
3. Export run sheet and record responses, missing runs, deviations, repeats and blocking; preserve generated design identity.
4. Fit appropriate model (including whole-plot error strata for split-plot), diagnose residuals and interactions; account for lack of fit and replication.
5. Profile and optimize single/multiple responses using feasible factor settings, uncertainty and explicit desirability weights; report extrapolation.
6. Plan confirmatory runs and augment existing design without losing prior observations.

## Candidate reuse

Audit PyDOE, PyOptEx, R AlgDesign and other packages against the exact feature registry, source revisions and license policy. Native implementation preferred for validated classical methods. Use independent rank/alias and efficiency calculations to validate optimal generators; compare published reference examples and multiple seeds. Model-based design criteria must state coded model and weighting domain; D/A/I efficiency conventions vary. Constraint search must not silently discard infeasible runs or return deficient designs as valid.

## Acceptance

Full 2^3 design with center points and seeded randomization; fractional factorial with correct aliases; constrained design with no invalid runs and explicit rank/criterion; replicate/block accounting; save/reopen and fit response; profiler finds feasible optimum and reports limits; sequential augmentation preserves existing runs. Simulation tests evaluate power/coverage under specified assumptions. G5 requires a complete classical-to-optimization workflow and at least one validated constrained/optimal method; broader DOE parity is incremental.
