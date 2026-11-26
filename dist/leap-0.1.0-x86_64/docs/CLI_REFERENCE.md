# LEAP CLI Reference

All commands are run from the repository root via the `leap` binary (crate `leap-cli`). All commands accept a CSV or Parquet input file (`.csv` / `.parquet`; anything else is rejected). All commands print a JSON summary on stdout (pretty-printed; `fit-ols --json` prints compact single-line JSON) and exit non-zero with a clear error on failure. Number fields are `null` when non-finite; missing/empty cells are treated as missing.

Note: numeric value extraction is done through `leap_data` CSV round-tripping (the CLI deliberately has no direct `arrow` dependency). All numeric columns round-trip exactly.

Row ids are the stable `row_id` column stored in the file (no user-supplied ids). `--selected` filters the analysis/plot to the given comma-separated `row_id`s.

## Subcommand index

1. `inspect` — JSON dataset summary
2. `fit-ols` — OLS fit + residual diagnostics + profiler
3. `export-svg` — scatter SVG export
4. `project` — `project save` / `project open`
5. `ttest` — one/two/paired t-tests
6. `nonparametric` — mann-whitney / wilcoxon / kruskal / spearman / kendall
7. `contingency` — 2-D contingency table
8. `glm` — binomial/poisson GLM
9. `pca` — principal component analysis
10. `distribution` — fits + Andersen-Darling + quantiles
11. `formula` — evaluate formula columns
12. `graph-svg` — scatter / line / histogram SVG export
13. `doe` — `doe generate` / `doe fit`
14. `spc` — SPC control charts (+ Nelson rules)
15. `capability` — Cp/Cpk/Pp/Ppk/Cpm/PPM + non-normal
16. `gage-rr` — crossed/nested Gage R&R
17. `survival` — KM / Nelson-Aalen / Log-Rank / Breslow
18. `lifetest` — MLE + B-life quantiles
19. `cox` — Cox proportional hazards
20. `alt` — accelerated life testing

## 1. `leap inspect <file>`

Prints a JSON summary: `file`, `format`, `row_count`, `row_id_column`, and per-column `name`, `modeling_type` (`continuous`/`nominal`/`ordinal`), `nullable`, `units`, `null_count`, plus (for numeric columns) `descriptives` (n_non_null, n_missing, mean, variance, sd, min, max, median, q1, q3, iqr, lag1).

```
leap inspect data.csv
```

## 2. `leap fit-ols <file> --y <col> --x <col1,col2> [--selected <ids>] [--json]`

OLS fit with residual diagnostics and a per-predictor prediction profiler over evenly spaced grids.

- `--y` (required) response column
- `--x` (required, comma-separated) predictor columns
- `--selected` comma-separated row ids (`"0,2,4"`) restricting the fit
- `--json` emit compact single-line JSON

JSON output includes `n_total`, `n_used`, exclusion counts, coefficients (estimate/se/t/p_value), R², adjusted R², residual SD, RSS/TSS, F-stat/p-value, df, rank, `diagnostics` (rows with fitted/raw/leverage/standardized/studentized residuals + Cook's distance, plus Q-Q points), and `profiler` slices (per-predictor `points` with x / predicted_y / 95% CI / prediction interval / in_range, or an `error`).

```
leap fit-ols data.csv --y yield_pct --x temperature_c,pressure_bar
leap fit-ols data.csv --y yield_pct --x temperature_c --selected 0,1,2 --json
```

## 3. `leap export-svg <file> --x <col> --y <col> --out <file.svg> [--selected <ids>]`

Renders an x/y scatter SVG file (the `--out` path is written; selected rows are highlighted). JSON summary: `file`, `format`, `out`, `points`, `selected_points`.

```
leap export-svg data.csv --x temperature_c --y yield_pct --out scatter.svg
```

## 4. `leap project save <input> --out <proj.leap>` / `leap project open <proj.leap>`

Save: imports `input` (CSV/Parquet) and persists it as a `.leap` project directory (crash-safe save; see USER_GUIDE). JSON summary: `project`, `dataset_id`, `version`, `format`, `row_count`.

Open: prints a JSON summary of an existing `.leap` project: `project`, `dataset_id`, `version`, `row_count`, `columns` (name/type/units/nullable), `selections` (name + ids), `analyses` (id/kind/dataset_version/spec/result).

```
leap project save data.csv --out demo.leap
leap project open demo.leap
```

## 5. `leap ttest <file> --mode one|two|paired --column <col>|--a <col> --b <col> [--mu0 <v>] [--alpha <a>] [--alternative two-sided|greater|less] [--equal-var]`

- `--mode one`: requires `--column` and `--mu0`
- `--mode two`/`paired`: requires `--a` and `--b`
- `--mu0` hypothesized mean (one-sample only)
- `--alpha` (default 0.05)
- `--alternative` (default `two-sided`): `two-sided` | `greater` | `less`
- `--equal-var` use pooled (equal-variance) t-test for two-sample mode

JSON output: `file`, `format`, `mode`, `alpha`, `alternative`, `mean_difference`, `se`, `t`, `df`, `p_value`, `ci_low`, `ci_high`, `cohens_d`, `hedges_g`, `n`, `n_missing`.

```
leap ttest data.csv --mode one --column yield_pct --mu0 50 --alternative greater
leap ttest data.csv --mode two --a yield_a --b yield_b --equal-var
leap ttest data.csv --mode paired --a pre --b post
```

## 6. `leap nonparametric <file> --mode <mode> [--a <col> --b <col>] [--value <col> --group <col>] [--x <col> --y <col>] [--continuity-correction]`

Modes and required flags:

- `mann-whitney`: `--a`, `--b`; output `u`, `mean`, `sd`, `z`, `p_value`, `n_a`, `n_b`
- `wilcoxon` (paired signed-rank on `a - b`): `--a`, `--b`; output `w_plus`, `n`, `mean`, `sd`, `z`, `p_value`
- `kruskal`: `--value`, `--group` (≥ 2 groups); output `h`, `df`, `p_value`, `groups`
- `spearman` / `kendall`: `--x`, `--y`; output `rho` (spearman) or `tau` (kendall), `z`, `p_value`, `n`

`--continuity-correction` applies a continuity correction (mann-whitney and wilcoxon).

```
leap nonparametric data.csv --mode mann-whitney --a site_a --b site_b --continuity-correction
leap nonparametric data.csv --mode kruskal --value yield_pct --group batch
leap nonparametric data.csv --mode spearman --x temperature_c --y yield_pct
```

## 7. `leap contingency <file> --rows <col> --cols <col> [--confidence <c>]`

2-D contingency table from two categorical columns (defaults to 95% odds-ratio interval).

JSON output: `row_labels`, `col_labels`, `counts`, `expected`, `row_totals`, `col_totals`, `grand_total`, `chi_square` (statistic/df/p_value), `likelihood_ratio` (statistic/df/p_value), `cramer_v`, and — only for 2×2 tables — `fisher_exact` (p_value) and `odds_ratio` (odds_ratio, log_odds_se, confidence_interval, haldane_anscombe_applied).

```
leap contingency data.csv --rows batch --cols outcome --confidence 0.99
```

## 8. `leap glm <file> --y <col> --x <col1,col2> --family binomial|poisson [--selected <ids>]`

Generalized linear model (logistic/binomial or Poisson).

JSON output: `family`, `selected_only`, `n_total`, `n_used`, exclusion counts, `converged`, `iterations`, `n_params`, `rank`, `coefficients` (estimate/se/z_stat/p_value/ci_low/ci_high/ratio), `deviance_null`, `deviance_residual`, `log_likelihood`, `aic`, `bic`.

```
leap glm data.csv --y pass --x temperature_c,pressure_bar --family binomial
```

## 9. `leap pca <file> --columns <col1,col2> [--mode standardized|centered]`

(default `standardized`)

JSON output: `mode`, `columns`, `eigenvalues`, `explained_variance_ratio`, `cumulative_variance`, `loadings`, `scores`.

```
leap pca data.csv --columns temperature_c,pressure_bar,humidity --mode standardized
```

## 10. `leap distribution <file> --column <col>`

Univariate fitting: normal, lognormal, exponential and Weibull fits (log-likelihood, AIC/BIC, n_params), Anderson-Darling normality test (statistic, adjusted statistic, p_value), and empirical quantiles (p5/p25/p50/p75/p95).

```
leap distribution data.csv --column yield_pct
```

## 11. `leap formula <file> --formula "name = expr" [--formula "name = expr" ...]`

Evaluates formula columns against the named numeric columns. Formula definitions are repeatable. Expressions support normal numeric operations; missing/non-finite values resolve to null. JSON output: one entry per formula with `name`, `expression`, and a row-wise `values` array.

```
leap formula data.csv --formula "z = temperature_c + pressure_bar" --formula "yield_per_bar = yield_pct / pressure_bar"
```

## 12. `leap graph-svg <file> --kind scatter|line|histogram --x <col> --y <col>|--column <col> [--bins <n>] --out <file.svg> [--selected <ids>]`

- `scatter`/`line` require `--x` and `--y`
- `histogram` requires `--column`; `--bins` default 20

Writes an SVG file (selected rows highlighted). JSON summary: `out`, `kind`, `points` (scatter/line) or `bin_count` + `values` (histogram), `selected_points`.

```
leap graph-svg data.csv --kind scatter --x temperature_c --y yield_pct --out out.svg
leap graph-svg data.csv --kind histogram --column yield_pct --bins 30 --out hist.svg
leap graph-svg data.csv --kind line --x batch_index --y yield_pct --out timeseries.svg
```

## 13. `leap doe generate --type <full|fractional|pb|ccd|bb|optimal> [...]`

### 13a. `leap doe generate`

Design types and flag requirements:

- `full` — requires `--k` (number of factors); `--replicates` (default 1), `--center-points` (default 0), `--blocks` (default 1, power of 2), `--low` (default -1.0), `--high` (default 1.0), `--randomize`, `--seed` (default 0)
- `fractional` — requires `--k` and `--p` (denominator exponent; k−p free factors); same options
- `pb` — Plackett-Burman; requires `--runs` (12 or 20) and `--factors`
- `ccd` — requires `--k`; `--variant` (`rotatable` (default) | `face-centered` | `inscribed`), `--center-points`, `--seed`
- `bb` — Box-Behnken; requires `--k`; `--center-points`, `--seed`
- `optimal` — requires `--k`; `--model` (`main` (default) | `main-two-factor` | `quadratic`), `--criterion` (`d` (default) | `i`), `--runs`, `--delta` and `--sigma` (diagnostics)

Options `--svg <file>` (scatter of first two factors). JSON output: `design_name`, `kind`, `seed`, `factors` (name + factor type), `n_runs`, and per-run entries (`run_order`, `std_order`, `block`, `is_center_point`, `coded`, and — for full/fractional/pb — `natural`). Fractional designs add `defining_relation` (resolution + defining words). CCD adds `alpha`. Optimal adds `criterion`, `model`, `objective`, `column_names`, `iterations`, `n_starts_completed`, and a `diagnostics` block (n_used, p, det_root, d_efficiency, avg/max prediction variance, g_efficiency, vif, correlation, power, column_names) when both `--delta` and `--sigma` are given. Optional `--svg` writes a scatter of the first two factors (or a histogram for 1-factor designs).

```
leap doe generate --type full --k 3 --replicates 2 --center-points 5 --blocks 2 --randomize --seed 42 --svg design.svg
leap doe generate --type fractional --k 4 --p 1 --center-points 3
leap doe generate --type pb --runs 12 --factors 8
leap doe generate --type ccd --k 2 --variant rotatable --center-points 6
leap doe generate --type bb --k 2 --center-points 5
leap doe generate --type optimal --k 4 --model quadratic --criterion d --runs 20 --delta 1.5 --sigma 0.3
```

### 13b. `leap doe fit <file> --y <col> --x <col1,col2> [--center <c1,c2>] [--step <s1,s2>] [--svg <file>]`

Fits a quadratic response-surface model to coded-unit predictors. `--center`/`--step` give natural-unit center and step per factor (for natural predictions). JSON output: `n_used`, `p_params`, `residual_sd`, `coefficients` (name + estimate, over the quadratic term set), an `anova` block (ss_regression/df_regression/ms_regression/f_stat/p_value/ss_residual/df_residual/ms_residual/ss_total/df_total/r_squared/adjusted_r_squared), an optional `lack_of_fit` block (when replicates exist), a `canonical` block (stationary point, eigenvalues, classification — maximum/minimum/saddle_point/ridge — and f_stationary), `predicted_coded` (per row), `predicted_natural` (per row, when `--center`/`--step` given), and optional SVG (scatter of x1 vs y).

```
leap doe fit data.csv --y yield_pct --x x1,x2 --center 100,5 --step 10,1 --svg rsm.svg
```

## 14. `leap spc <file> --mode <mode> ...`

Modes and required flags:

- `xbar-r` / `xbar-s`: `--column`, `--subgroup-size` (2..=25); needs a multiple of subgroup size finite values
- `i-mr`: `--column`; `--span` (default 2)
- `p`: `--counts`, `--ns` (subgroup sizes)
- `np`: `--counts`, `--ns`
- `c`: `--counts`
- `u`: `--counts`, `--exposures`

`--nelson` evaluates Western Electric/Nelson rules 1..8. `--svg <file>` exports the primary series (subgroup means or individuals) as an SVG line chart.

JSON output (xbar-r): `xbar_center`, `xbar_ucl`, `xbar_lcl`, `r_center`, `r_ucl`, `r_lcl`, `mean_range`, `sigma_hat`, `subgroup_means`, `subgroup_ranges`. xbar-s: `xbar_center/xbar_ucl/xbar_lcl`, `s_center/s_ucl/s_lcl`, `mean_sd`, `sigma_hat`, `subgroup_means`, `subgroup_sds`. i-mr: `i_center/i_ucl/i_lcl`, `mr_center/mr_ucl/mr_lcl`, `sigma_hat`, `span`, plus the individual series. p/np: per-chart center/limits (`values` and `limits`), counts. c: `center`, `ucl`, `lcl`, `sigma`, `counts`. u: `center`, `limits`, `counts`, `rates` (counts per exposure). With `--nelson`, a `nelson_rules` block (rule violations, or a "sigma is zero" warning) is added for charts with a center/sigma.

```
leap spc data.csv --mode xbar-r --column yield_pct --subgroup-size 5 --nelson --svg chart.svg
leap spc data.csv --mode p --counts defect_count --ns n --svg p_chart.svg
```

## 15. `leap capability <file> --column <col> [--mode overall|within|non-normal] [--lsl <v> --usl <v>] [--target <v>] [--subgroup-size <n>] [--method range|stddev|moving-range] [--model empirical|weibull|lognormal] [--ppm] [--svg <file>]`

Modes:

- `overall` (default) — Cp/Cpk/Pp/Ppk (and Cpm/PPM when `--lsl`/`--usl`/`--target` given)
- `within` — requires `--subgroup-size`; `--method` (default `range`): `range` | `stddev` | `moving-range`
- `non-normal` — requires `--model` (default `empirical`): `empirical` | `weibull` | `lognormal`

`--target` is required for Cpm/PPM. `--ppm` includes the PPM estimate (expected/observed). `--svg` writes a histogram SVG of the data.

JSON output (overall): `mean`, `sigma`, `pp`, `ppu`, `ppl`, `ppk`, `ppm_index`, exact/approx CIs. Within mode: `method`, `mean`, `sigma`, `cp`, `cpu`, `cpl`, `cpk`, `cpm` and CIs. Non-normal mode: `model`, `q00135`, `q50`, `q99865`, `upu`, `ppl`, `ppk`. With `--ppm`: an `ppm_estimate` block (expected/observed PPM).

```
leap capability data.csv --column yield_pct --lsl 40 --usl 60 --target 50 --ppm
leap capability data.csv --column yield_pct --mode within --subgroup-size 5 --method range
leap capability data.csv --column yield_pct --mode non-normal --model weibull --lsl 40 --usl 60 --svg cap.svg
```

## 16. `leap gage-rr <file> --mode crossed|nested --part <col> --operator <col> --value <col> [--tolerance <USL>,<LSL>] [--alpha-pool <a>] [--svg <file>]`

Crossed OR nested ANOVA Gage R&R (MSA). `--tolerance` is `USL,LSL` (parsed as a comma-separated pair). `--alpha-pool` (default 0.25) is the threshold for pooling Part × Operator interaction. `--svg` writes a histogram SVG of the values.

JSON output: `mode`, `n_parts`, `n_operators`, `n_replicates`, `parts`, `operators`, `pooled_interaction`, `interaction_p_value`, `sigma_grr`, `sigma_part`, `sigma_tv`, `ndc`, plus `anova` and `rows` blocks (per variance source: df/ss/ms/f/p_value and variance/sd/study_var/pct_contribution/pct_study_var/pct_tolerance). Crossed requires a fully rectangular grid with equal replicates; nested requires ≥ 2 operators with matching part counts.

```
leap gage-rr data.csv --mode crossed --part part --operator operator --value reading --tolerance 60,40 --svg gage.svg
leap gage-rr data.csv --mode nested --part part --operator operator --value reading
```

## 17. `leap survival <file> --time <col> --event <col> [--group <col>] [--test kaplan-meier|nelson-aalen|log-rank|breslow] [--svg <file>]`

Event column accepts `1/0`, event/censored, true/false, etc. Default test is `kaplan-meier`. `log-rank` and `breslow` require `--group`.

JSON output (kaplan-meier): `times`, `survival`, `se`, `ci_lower`, `ci_upper`, `at_risk`, `events`, `censored`, and median/q1/q3 quantiles (time with lower/upper CI). Nelson-Aalen: `times`, `hazard`, `se`, `at_risk`, `events`. Log-rank/breslow: `groups`, `observed`, `expected`, `covariance`, `df`, `chi2`, `p_value`. `--svg` writes a line SVG (S(t) for KM, cumulative hazard for Nelson-Aalen).

```
leap survival data.csv --time time_hours --event event --test kaplan-meier --svg km.svg
leap survival data.csv --time time_hours --event event --group arm --test log-rank
```

## 18. `leap lifetest <file> --time <col> --event <col> [--dist weibull|lognormal|exponential|all] [--ranks "10,50"] [--svg <file>]`

- `--dist` (default `all`): Weibull | lognormal | exponential | all
- `--ranks` comma-separated B-life ranks in percent (e.g. `"10,50"`)

JSON output: `dist`, `ranks`, `n`, `fits` (per requested distribution: `params` with estimates, `param_se`, `param_ci`, `log_likelihood`, `n_params`, `n_obs`, `aic`, `bic`, `converged`, `solver`, `iterations`, and `life_quantiles` for each requested rank with probability, time and CI), `model_comparison` (delta AIC/BIC across all three, when `--dist all`), and `best_by_aic`. `--svg` writes a lifetimes histogram SVG.

```
leap lifetest data.csv --time time_hours --event event --dist weibull --ranks "10,50" --svg life.svg
```

## 19. `leap cox <file> --time <col> --event <col> --x <col1,col2> [--ties breslow|efron] [--svg <file>]`

Cox proportional hazards regression. Covariates require no intercept. `--ties` (default `breslow`): `breslow` | `efron`.

JSON output: `coefficients` (per covariate: `coef`, `std_error`, `hazard_ratio`, HR CI, `z`, `p_value`), `log_likelihood`, `null_log_likelihood`, `likelihood_ratio`, `lr_p_value`, `concordance`, `baseline_times`, `baseline_cum_hazard`, `iterations`. `--svg` writes a line SVG of baseline cumulative hazard vs event time.

```
leap cox data.csv --time time_hours --event event --x temperature_c,strain --ties efron --svg cox.svg
```

## 20. `leap alt <file> --lifetime <col> --event <col> --model Arrhenius|InversePowerLaw --distribution weibull|lognormal --temperature-k <col>|--stress <col> --test-condition <v> --use-condition <v> [--svg <file>]`

- `--model` (required): `Arrhenius` | `InversePowerLaw`
- `--distribution` (default `weibull`): `weibull` | `lognormal`
- `Arrhenius` requires `--temperature-k` (Kelvin column); `InversePowerLaw` requires `--stress` (stress column)
- `--test-condition` / `--use-condition` are required (Kelvin or stress units, respectively)

JSON output: `model`, `distribution`, `n`, `b0` (+SE), `b1` (+SE), `shape` (+SE), `activation_energy_ev` (Arrhenius) or `acceleration_power` (IPL), `b1_ci_low`/`b1_ci_high`, `predicted_scale_at_use`, `predicted_scale_log_se`, `b10_at_use`, `b50_at_use`, `acceleration_factor`, `acceleration_factor_log_se`, `log_likelihood`, `iterations`. `--svg` writes a lifetimes histogram SVG.

```
leap alt data.csv --lifetime failure_h --event failed --model Arrhenius --distribution weibull --temperature-k temperature_k --test-condition 400 --use-condition 350 --svg alt.svg
leap alt data.csv --lifetime failure_h --event failed --model InversePowerLaw --distribution lognormal --stress stress --test-condition 80 --use-condition 60
```
