//! LEAP — Linked Exploratory Analysis & Plotting (GPL-3.0-or-later).
//!
//! Subcommands (G3):
//! - `leap inspect <file>`            — CSV/Parquet summary JSON
//! - `leap fit-ols <file> --y <col> --x <col1,col2> [--selected <ids>] [--json]`
//! - `leap export-svg <file> --x <col> --y <col> --out <file.svg> [--selected <ids>]`
//! - `leap project save <input> --out <proj.leap>`
//! - `leap project open <proj.leap>`
//! - `leap workspace inspect <file.leapw>`
//!
//! Subcommands (G4):
//! - `leap ttest <file> --mode one|two|paired --column <col>|--a <col> --b <col> ...`
//! - `leap nonparametric <file> --mode mann-whitney|wilcoxon|kruskal|spearman|kendall ...`
//! - `leap contingency <file> --rows <col> --cols <col>`
//! - `leap glm <file> --y <col> --x <col1,col2> --family binomial|poisson`
//! - `leap pca <file> --columns <col1,col2> [--mode standardized|centered]`
//! - `leap distribution <file> --column <col>`
//! - `leap formula <file> --formula "name = expr" ...`
//! - `leap graph-svg <file> --kind scatter|line|histogram ... --out <file.svg>`
//!
//! Subcommands (G5 Engineering Beta):
//! - `leap doe generate|fit ...` — factorial / fractional / PB / CCD / BB / optimal designs or RSM quadratic fit
//! - `leap spc <file> --mode xbar-r|xbar-s|i-mr|p|np|c|u ... [--nelson]`
//! - `leap capability <file> --column <col> ...` — Cp/Cpk/Pp/Ppk/Cpm/PPM + non-normal
//! - `leap gage-rr <file> --mode crossed|nested --part <col> --operator <col> --value <col>`
//! - `leap survival <file> --time <col> --event <col> [--test log-rank|breslow|nelson-aalen]`
//! - `leap lifetest <file> --time <col> --event <col> [--dist ...]` — MLE + B10/B50
//! - `leap cox <file> --time <col> --event <col> --x <cols>` — Cox PH regression
//! - `leap alt <file> --lifetime <col> --event <col> --model Arrhenius|InversePowerLaw --temperature-k <col>|--stress <col>`
//!
//! Subcommands (G7 Expansion):
//! - `leap mixed <file> --y <col> --x <cols> --group <col> [--slope <col>] [--mode reml|ml] [--svg <path>]`
//! - `leap timeseries <file> --column <col> --mode acf|pacf|ljung-box|adf|holt-winters [--svg <path>]`
//! - `leap arima <file> --column <col> [--p --d --q --horizon] [--svg <path>]`
//! - `leap fft <file> --column <col> --fs <hz> --mode psd|peaks|thd|snr|all [--svg <path>]`
//! - `leap filter <file> --column <col> --mode butterworth|savgol [--svg <path>]`
//! - `leap bayes <file> --mode conjugate|mcmc|ab [--svg <path>]`
//! - `leap plugin <root> list|trust|revoke|run [--svg <path>]`
//!
//! Note on numeric value extraction: leap-cli deliberately carries no direct
//! `arrow` dependency (workspace lockfile is frozen). Cell values are read
//! through `leap_data::io::export_csv` into a temporary file and parsed back
//! with a small RFC-4180 parser. All numeric columns round-trip exactly
//! (Rust's `Display` for `f64` emits the shortest string that parses back
//! to the identical bits). Values that are not valid numbers are reported as
//! missing for stats purposes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod bench;
mod mcp;
mod update;

use clap::{Parser, Subcommand};

use leap_core::{CancelToken, DatasetVersion, PlotKind, PlotSpec, RowId, SelectionSet};
use leap_data::formula::{FormulaSet, Value as FormulaValue};
use leap_data::io::{export_csv, import_csv, import_parquet, ImportOutcome};
use leap_data::project::{Project, ProjectStore};
use leap_stats::contingency::ContingencyTable;
use leap_stats::descriptives::{descriptives, SeriesPoint};
use leap_stats::diagnostics::{residual_diagnostics, DiagnosticsInput};
use leap_stats::distribution::{
    anderson_darling_normality, compare_fits, empirical_quantiles, FittedParams,
};
use leap_stats::glm::{fit_glm, Family, GlmSpec};
use leap_stats::multivariate::{pca, PcaMode};
use leap_stats::nonparametric::{
    kendall_tau_b, kruskal_wallis_h, mann_whitney_u, spearman_rho, wilcoxon_signed_rank,
};
use leap_stats::ols::{fit_ols, Basis, OlsSpec};
use leap_stats::profiler::{even_grid, OlsProfileModel, PredictorSpec};
use leap_stats::ttest::{one_sample_ttest, paired_ttest, two_sample_ttest, Alternative};
use leap_core::{CellValue, FactorType};
use leap_stats::capability::{
    non_normal_capability, overall_capability, ppm as ppm_estimate, within_subgroup_capability,
    NonNormalModel, SigmaMethod, SpecLimits,
};
use leap_stats::doe_factorial::{
    defining_relation, fractional_factorial_2kp, full_factorial_2k, plackett_burman,
    FactorialOptions,
};
use leap_stats::doe_optimal::{
    design_diagnostics, generate_optimal_design, Criterion, DesignSpec, ModelOrder, DiagnosticsInput as DoeDiagnosticsInput,
};
use leap_stats::doe_rsm::{
    canonical_analysis, box_behnken_design, central_composite_design, fit_rsm_quadratic, CcdType, QuadraticSpec,
};
use leap_stats::gage_rr::{crossed_gage_rr, nested_gage_rr, GageRrOptions};
use leap_stats::lifetest::{default_life_ranks, fit_mle, life_quantiles, compare_fits as life_compare_fits, FitOptions, LifeDistKind};
use leap_stats::reliability_models::{cox_ph, fit_alt, AltDistribution, AltModel, AltSpec, CoxPhSpec, TieHandling};
use leap_stats::spc::{
    check_nelson_rules, c_chart, i_mr_chart, np_chart, p_chart, u_chart, xbar_r_chart, xbar_s_chart,
};
use leap_stats::survival::{log_rank_test, kaplan_meier, nelson_aalen, wilcoxon_breslow_test};
use leap_core::{CensorKind, CensoredObs};
use leap_plot::svg::{
    compute_histogram, render_histogram_svg, render_svg, render_to_file, write_svg_file,
    HistogramValue, PlotPoint, SvgOptions,
};
use leap_stats::mixed::{fit_mixed, EstimationMode, MixedSpec};
use leap_stats::timeseries::{
    acf_with_bounds, adf_test, holt_winters, holt_winters_forecast, holt_winters_predict_interval,
    ljung_box_test, pacf, AdjModel, HoltWintersModel, HoltWintersParams,
};
use leap_stats::arima::{fit_arima, forecast as arima_forecast, ArimaSpec};
use leap_stats::dsp_fft::{
    spectral_peaks, signal_to_noise_ratio, total_harmonic_distortion, welch_psd, Window,
};
use leap_stats::dsp_filter::{butterworth, savgol_filter, FilterType};
use leap_stats::bayes_conjugate::{
    BetaBinomial, GammaPoisson, NormalNormal, NormalInverseGamma,
};
use leap_stats::bayes_mcmc::{fit_logistic, fit_ols as mcmc_fit_ols, HmcConfig, RegressionData};
use leap_stats::bayes_ab::{
    bayesian_ab_binomial, bayesian_ab_normal, BinomialVariant, NormalVariant,
};
use leap_data::plugin_registry::{discover as plugin_discover, TrustStore};
use leap_data::plugin_host::run_plugin;
use leap_core::{PluginRequest, PluginTrustState};

#[derive(Parser)]
#[command(name = "leap", version, about = "LEAP — Linked Exploratory Analysis & Plotting (GPL-3.0-or-later)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print a JSON summary of an imported CSV/Parquet file.
    Inspect { file: PathBuf },
    /// Fit OLS with residual diagnostics and a prediction profiler; prints structured JSON.
    FitOls {
        file: PathBuf,
        /// Response column.
        #[arg(long)]
        y: String,
        /// Comma-separated predictor columns.
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        /// Comma-separated row ids to restrict the fit to ("0,2,4").
        #[arg(long)]
        selected: Option<String>,
        /// Emit compact single-line JSON instead of pretty-printed JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export an x/y scatter plot as SVG.
    ExportSvg {
        file: PathBuf,
        #[arg(long)]
        x: String,
        #[arg(long)]
        y: String,
        #[arg(long)]
        out: PathBuf,
        /// Comma-separated row ids to mark as selected.
        #[arg(long)]
        selected: Option<String>,
    },
    /// Save a dataset as a `.leap` project or open an existing one.
    Project {
        #[command(subcommand)]
        cmd: ProjectCommand,
    },
    /// Inspect a `.leapw` workspace file.
    Workspace {
        #[command(subcommand)]
        cmd: WorkspaceCommand,
    },
    /// Exact t-test (one-sample, two-sample or paired).
    Ttest {
        file: PathBuf,
        /// one | two | paired
        #[arg(long, value_parser = ["one", "two", "paired"])]
        mode: String,
        /// Column for one-sample mode.
        #[arg(long)]
        column: Option<String>,
        /// First column for two-sample / paired mode.
        #[arg(long)]
        a: Option<String>,
        /// Second column for two-sample / paired mode.
        #[arg(long)]
        b: Option<String>,
        /// Hypothesized mean (one-sample mode).
        #[arg(long)]
        mu0: Option<f64>,
        /// Significance level.
        #[arg(long, default_value = "0.05")]
        alpha: f64,
        /// Alternative hypothesis.
        #[arg(long, value_parser = ["two-sided", "greater", "less"], default_value = "two-sided")]
        alternative: String,
        /// Use pooled (equal-variance) t-test for two-sample mode.
        #[arg(long)]
        equal_var: bool,
    },
    /// Nonparametric tests: mann-whitney, wilcoxon, kruskal, spearman, kendall.
    Nonparametric {
        file: PathBuf,
        #[arg(long, value_parser = ["mann-whitney", "wilcoxon", "kruskal", "spearman", "kendall"])]
        mode: String,
        /// First sample column (mann-whitney, wilcoxon).
        #[arg(long)]
        a: Option<String>,
        /// Second sample column (mann-whitney, wilcoxon).
        #[arg(long)]
        b: Option<String>,
        /// Value column (kruskal).
        #[arg(long)]
        value: Option<String>,
        /// Categorical group column (kruskal).
        #[arg(long)]
        group: Option<String>,
        /// X column (spearman, kendall).
        #[arg(long)]
        x: Option<String>,
        /// Y column (spearman, kendall).
        #[arg(long)]
        y: Option<String>,
        /// Apply continuity correction.
        #[arg(long)]
        continuity_correction: bool,
    },
    /// Contingency table analysis from two categorical columns.
    Contingency {
        file: PathBuf,
        /// Row-category column.
        #[arg(long)]
        rows: String,
        /// Column-category column.
        #[arg(long)]
        cols: String,
        /// Confidence level for the odds-ratio interval.
        #[arg(long, default_value = "0.95")]
        confidence: f64,
    },
    /// Generalized linear model (binomial/logistic or Poisson).
    Glm {
        file: PathBuf,
        #[arg(long)]
        y: String,
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        #[arg(long, value_parser = ["binomial", "poisson"])]
        family: String,
        /// Comma-separated row ids to restrict the fit to.
        #[arg(long)]
        selected: Option<String>,
    },
    /// Principal component analysis over numeric columns.
    Pca {
        file: PathBuf,
        /// Comma-separated numeric columns to analyze.
        #[arg(long, value_delimiter = ',')]
        columns: Vec<String>,
        #[arg(long, value_parser = ["standardized", "centered"], default_value = "standardized")]
        mode: String,
    },
    /// Univariate distribution fitting, normality test and quantiles.
    Distribution {
        file: PathBuf,
        #[arg(long)]
        column: String,
    },
    /// Evaluate formula columns (e.g. `--formula "z = x1 + x2"`).
    Formula {
        file: PathBuf,
        /// Formula definitions of the form "name = expression". Repeatable.
        #[arg(long, value_name = "name = expr")]
        formula: Vec<String>,
    },
    /// Render a scatter, line or histogram plot as SVG.
    GraphSvg {
        file: PathBuf,
        #[arg(long, value_parser = ["scatter", "line", "histogram"])]
        kind: String,
        #[arg(long)]
        x: Option<String>,
        #[arg(long)]
        y: Option<String>,
        /// Column for histogram mode.
        #[arg(long)]
        column: Option<String>,
        /// Bin count for histogram mode.
        #[arg(long, default_value = "20")]
        bins: u32,
        #[arg(long)]
        out: PathBuf,
        /// Comma-separated row ids to mark as selected.
        #[arg(long)]
        selected: Option<String>,
    },

    /// Engineering Beta: generate DOE designs or fit RSM quadratic models.
    Doe {
        #[command(subcommand)]
        cmd: DoeCommand,
    },
    /// Engineering Beta: SPC control charts (xbar-r, xbar-s, i-mr, p, np, c, u) + Nelson rules.
    Spc {
        file: PathBuf,
        /// xbar-r | xbar-s | i-mr | p | np | c | u
        #[arg(long, value_parser = ["xbar-r", "xbar-s", "i-mr", "p", "np", "c", "u"])]
        mode: String,
        /// Numeric column of individual values (xbar-r/xbar-s/i-mr).
        #[arg(long)]
        column: Option<String>,
        /// Subgroup size (xbar-r/xbar-s, 2..=25).
        #[arg(long)]
        subgroup_size: Option<usize>,
        /// Moving-range span (i-mr, default 2).
        #[arg(long, default_value = "2")]
        span: usize,
        /// Counts column (p/np/c/u).
        #[arg(long)]
        counts: Option<String>,
        /// Subgroup sizes / n_i column (p/np).
        #[arg(long)]
        ns: Option<String>,
        /// Exposure column (u).
        #[arg(long)]
        exposures: Option<String>,
        /// Evaluate Western Electric / Nelson rules 1..8.
        #[arg(long)]
        nelson: bool,
        /// Optional SVG export of the primary series.
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: capability analysis (Cp/Cpk/Pp/Ppk/Cpm/PPM + non-normal).
    Capability {
        file: PathBuf,
        #[arg(long)]
        column: String,
        /// overall | within | non-normal
        #[arg(long, value_parser = ["overall", "within", "non-normal"], default_value = "overall")]
        mode: String,
        /// LSL value (optional).
        #[arg(long)]
        lsl: Option<f64>,
        /// USL value (optional).
        #[arg(long)]
        usl: Option<f64>,
        /// Target for Cpm/Ppm.
        #[arg(long)]
        target: Option<f64>,
        /// Subgroup size (within mode).
        #[arg(long)]
        subgroup_size: Option<usize>,
        /// Range-based | stddev-based | moving-range sigma (within mode).
        #[arg(long, value_parser = ["range", "stddev", "moving-range"], default_value = "range")]
        method: String,
        /// Non-normal model: empirical | weibull | lognormal (non-normal mode).
        #[arg(long, value_parser = ["empirical", "weibull", "lognormal"], default_value = "empirical")]
        model: String,
        /// Include the PPM estimate (expected/observed).
        #[arg(long)]
        ppm: bool,
        /// Optional SVG export (histogram of the data).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: Gage R&R (crossed or nested ANOVA MSA).
    GageRr {
        file: PathBuf,
        #[arg(long, value_parser = ["crossed", "nested"])]
        mode: String,
        /// Part column (crossed).
        #[arg(long)]
        part: String,
        /// Operator column.
        #[arg(long)]
        operator: String,
        /// Measured value column.
        #[arg(long)]
        value: String,
        /// Tolerance as "USL,LSL" (optional).
        #[arg(long, value_delimiter = ',')]
        tolerance: Option<Vec<f64>>,
        /// Alpha threshold for pooling Part x Operator interaction.
        #[arg(long, default_value = "0.25")]
        alpha_pool: f64,
        /// Optional SVG export (histogram of the values).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: survival analysis (Kaplan-Meier + Nelson-Aalen + Log-Rank).
    Survival {
        file: PathBuf,
        #[arg(long)]
        time: String,
        /// Event column (1/0, event/censored, true/false, ...).
        #[arg(long)]
        event: String,
        /// Group column (required for log-rank/breslow).
        #[arg(long)]
        group: Option<String>,
        /// kaplan-meier (default) | nelson-aalen | log-rank | breslow
        #[arg(long, value_parser = ["kaplan-meier", "nelson-aalen", "log-rank", "breslow"], default_value = "kaplan-meier")]
        test: String,
        /// Optional SVG export (line chart of S(t) or cumulative hazard).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: parametric censored lifetime MLE + B-life quantiles.
    Lifetest {
        file: PathBuf,
        #[arg(long)]
        time: String,
        /// Event column (1/0, event/censored, true/false, ...).
        #[arg(long)]
        event: String,
        /// weibull | lognormal | exponential | all
        #[arg(long, value_parser = ["weibull", "lognormal", "exponential", "all"], default_value = "all")]
        dist: String,
        /// Comma-separated B-life ranks (percent, e.g. "10,50").
        #[arg(long)]
        ranks: Option<String>,
        /// Optional SVG export (histogram of lifetimes).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: Cox proportional hazards regression.
    Cox {
        file: PathBuf,
        #[arg(long)]
        time: String,
        /// Event column (1/0, event/censored, true/false, ...).
        #[arg(long)]
        event: String,
        /// Comma-separated covariate columns (no intercept).
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        /// Tie handling.
        #[arg(long, value_parser = ["breslow", "efron"], default_value = "breslow")]
        ties: String,
        /// Optional SVG export (baseline cumulative hazard vs event time).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Engineering Beta: accelerated life testing (Arrhenius / IPL).
    Alt {
        file: PathBuf,
        #[arg(long)]
        lifetime: String,
        /// Event column (1/0, event/censored, true/false, ...).
        #[arg(long)]
        event: String,
        /// Arrhenius | InversePowerLaw
        #[arg(long, value_parser = ["Arrhenius", "InversePowerLaw"])]
        model: String,
        /// Lifetime distribution.
        #[arg(long, value_parser = ["weibull", "lognormal"], default_value = "weibull")]
        distribution: String,
        /// Kelvin column (required for Arrhenius).
        #[arg(long)]
        temperature_k: Option<String>,
        /// Stress column (required for IPL).
        #[arg(long)]
        stress: Option<String>,
        /// Test condition (Kelvin or stress).
        #[arg(long)]
        test_condition: f64,
        /// Use condition (Kelvin or stress).
        #[arg(long)]
        use_condition: f64,
        /// Optional SVG export (histogram of lifetimes).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: linear mixed-effects model (REML/ML).
    Mixed {
        file: PathBuf,
        /// Response column.
        #[arg(long)]
        y: String,
        /// Comma-separated fixed-effect predictor columns.
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        /// Group column (categorical; remapped to 0..g-1).
        #[arg(long)]
        group: String,
        /// Optional per-row slope weight column (fit random slope).
        #[arg(long)]
        slope: Option<String>,
        /// Estimation mode.
        #[arg(long, value_parser = ["reml", "ml"], default_value = "reml")]
        mode: String,
        /// Comma-separated row ids to restrict the fit to.
        #[arg(long)]
        selected: Option<String>,
        /// Optional SVG export (BLUP per group).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: time-series analysis (ACF/PACF/Ljung-Box/ADF/Holt-Winters).
    Timeseries {
        file: PathBuf,
        /// Numeric series column.
        #[arg(long)]
        column: String,
        /// Analysis mode.
        #[arg(long, value_parser = ["acf", "pacf", "ljung-box", "adf", "holt-winters"])]
        mode: String,
        /// Maximum lag (acf/pacf/ljung-box).
        #[arg(long, default_value = "10")]
        max_lag: usize,
        /// Period for holt-winters (required for triple-* models).
        #[arg(long)]
        period: Option<usize>,
        /// Holt-Winters model.
        #[arg(long, value_parser = ["simple", "holt", "triple-additive", "triple-multiplicative"], default_value = "simple")]
        hw_model: String,
        /// Explicit alpha (holt-winters).
        #[arg(long)]
        alpha: Option<f64>,
        /// Explicit beta (holt-winters).
        #[arg(long)]
        beta: Option<f64>,
        /// Explicit gamma (holt-winters).
        #[arg(long)]
        gamma: Option<f64>,
        /// Forecast horizon in steps (holt-winters).
        #[arg(long, default_value = "0")]
        h: usize,
        /// ADF regressor model.
        #[arg(long, value_parser = ["constant", "constant-trend", "none"], default_value = "constant")]
        adf_model: String,
        /// Optional SVG export (the series).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: ARIMA(p,d,q) fit and forecast.
    Arima {
        file: PathBuf,
        /// Numeric series column.
        #[arg(long)]
        column: String,
        #[arg(long, default_value = "1")]
        p: usize,
        #[arg(long, default_value = "0")]
        d: usize,
        #[arg(long, default_value = "0")]
        q: usize,
        /// Forecast horizon (0 = skip forecast).
        #[arg(long, default_value = "0")]
        horizon: usize,
        /// Optional SVG export (series + forecasts).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: FFT / spectral analysis (Welch PSD / peaks / THD / SNR).
    Fft {
        file: PathBuf,
        /// Numeric series column.
        #[arg(long)]
        column: String,
        /// Sampling rate in Hz.
        #[arg(long)]
        fs: f64,
        /// Output mode.
        #[arg(long, value_parser = ["psd", "peaks", "thd", "snr", "all"], default_value = "all")]
        mode: String,
        /// Welch segment length (default: len/2).
        #[arg(long)]
        segment_len: Option<usize>,
        /// Welch overlap as a fraction of segment_len (0..1).
        #[arg(long, default_value = "0.5")]
        overlap_frac: f64,
        /// Window function.
        #[arg(long, value_parser = ["rectangular", "hann", "hamming", "blackman-harris", "flat-top"], default_value = "hann")]
        window: String,
        /// Peak threshold fraction (peaks mode).
        #[arg(long, default_value = "0.3")]
        threshold_frac: f64,
        /// Optional SVG export (magnitude spectrum).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: digital filters (Butterworth filtfilt / Savitzky-Golay).
    Filter {
        file: PathBuf,
        /// Numeric series column.
        #[arg(long)]
        column: String,
        /// Filter mode.
        #[arg(long, value_parser = ["butterworth", "savgol"])]
        mode: String,
        /// Butterworth kind (lp | hp | bp).
        #[arg(long, value_parser = ["lp", "hp", "bp"], default_value = "lp")]
        kind: String,
        /// Butterworth order (1..=8).
        #[arg(long, default_value = "4")]
        order: usize,
        /// Normalized cutoff in (0,1) (lp/hp).
        #[arg(long)]
        cutoff: Option<f64>,
        /// Normalized high cutoff for bandpass.
        #[arg(long)]
        cutoff_high: Option<f64>,
        /// Savitzky-Golay window length (odd, >= 3).
        #[arg(long)]
        window_length: Option<usize>,
        /// Savitzky-Golay polynomial order.
        #[arg(long, default_value = "2")]
        poly_order: usize,
        /// Optional SVG export (filtered series).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: Bayesian analysis (conjugate / MCMC / A-B).
    Bayes {
        file: PathBuf,
        /// Bayes mode.
        #[arg(long, value_parser = ["conjugate", "mcmc", "ab"])]
        mode: String,
        /// Conjugate family.
        #[arg(long, value_parser = ["beta-binomial", "gamma-poisson", "normal-normal", "normal-inverse-gamma"], default_value = "beta-binomial")]
        kind: String,
        /// Numeric column for mcmc mode.
        #[arg(long)]
        y: Option<String>,
        /// Comma-separated covariate columns (mcmc mode; with --logistic).
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        /// Treat y as 0/1 logistic (mcmc mode).
        #[arg(long)]
        logistic: bool,
        /// Known sampling standard deviation (normal-normal mode).
        #[arg(long)]
        sigma: Option<f64>,
        /// Known exposure for gamma-poisson (default: number of observations).
        #[arg(long)]
        exposure: Option<f64>,
        /// Group column (ab mode).
        #[arg(long)]
        group: Option<String>,
        /// Group numeric column (ab mode).
        #[arg(long)]
        value: Option<String>,
        /// A/B distribution family.
        #[arg(long, value_parser = ["normal", "binomial"], default_value = "normal")]
        ab_kind: String,
        /// Prior mean (normal-normal / ab-normal).
        #[arg(long, default_value = "0.0")]
        prior_mean: f64,
        /// Prior sd (normal-normal / ab-normal).
        #[arg(long, default_value = "1.0")]
        prior_sd: f64,
        /// Prior scale for beta-binomial alpha (prior_alpha / prior_beta).
        #[arg(long, default_value = "1.0")]
        prior_alpha: f64,
        /// Prior beta (beta-binomial).
        #[arg(long, default_value = "1.0")]
        prior_beta: f64,
        /// Prior shape (gamma-poisson).
        #[arg(long, default_value = "1.0")]
        prior_shape: f64,
        /// Prior rate (gamma-poisson).
        #[arg(long, default_value = "1.0")]
        prior_rate: f64,
        /// Normal-Inverse-Gamma prior: mu0.
        #[arg(long, default_value = "0.0")]
        mu0: f64,
        /// Normal-Inverse-Gamma prior: kappa0.
        #[arg(long, default_value = "1.0")]
        kappa0: f64,
        /// Normal-Inverse-Gamma prior: alpha0.
        #[arg(long, default_value = "1.0")]
        alpha0: f64,
        /// Normal-Inverse-Gamma prior: beta0.
        #[arg(long, default_value = "1.0")]
        beta0: f64,
        /// Significance level for credible intervals (conjugate mode).
        #[arg(long, default_value = "0.05")]
        alpha: f64,
        /// MCMC chains / warmup / draws (mcmc mode).
        #[arg(long, default_value = "4")]
        chains: usize,
        #[arg(long, default_value = "200")]
        warmup: usize,
        #[arg(long, default_value = "200")]
        draws: usize,
        /// MCMC seed (mcmc mode).
        #[arg(long, default_value = "12345")]
        seed: u64,
        /// A-B posterior draws (ab mode).
        #[arg(long, default_value = "1000")]
        n_draws: usize,
        /// Optional SVG export (primary numeric series).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// G7: plugin registry and host (ADR-0005).
    Plugin {
        /// Registry root (plugin.json or a directory of plugin roots).
        root: PathBuf,
        #[command(subcommand)]
        cmd: PluginCommand,
    },
    /// Render a scatter, line, or histogram plot to deterministic SVG or high-DPI PNG.
    GraphImage {
        file: PathBuf,
        #[arg(long, value_parser = ["scatter", "line", "histogram"])]
        kind: String,
        #[arg(long)]
        x: Option<String>,
        #[arg(long)]
        y: Option<String>,
        /// Column for histogram mode.
        #[arg(long)]
        column: Option<String>,
        /// Bin count for histogram mode.
        #[arg(long, default_value = "16")]
        bins: u32,
        /// Output format: svg or png (inferred from --out extension if omitted, defaulting to png).
        #[arg(long, value_parser = ["svg", "png"])]
        format: Option<String>,
        /// Logical width in pixels.
        #[arg(long, default_value = "900")]
        width: u32,
        /// Logical height in pixels.
        #[arg(long, default_value = "560")]
        height: u32,
        /// Raster scale factor for PNG (1..4).
        #[arg(long, default_value = "2")]
        scale: u32,
        /// Plot theme: light or dark.
        #[arg(long, value_parser = ["light", "dark"], default_value = "light")]
        theme: String,
        #[arg(long)]
        out: PathBuf,
        /// Comma-separated row ids to mark as selected.
        #[arg(long)]
        selected: Option<String>,
    },
    /// Scale benchmark fixture generator and runner (`generate` | `run`).
    Bench {
        #[command(subcommand)]
        cmd: bench::BenchCommand,
    },
    /// Run a local stdio MCP server forwarding commands to a live `leap-desktop` instance.
    Mcp {
        /// Explicit control socket path (defaults to $LEAP_CONTROL_SOCKET or auto-discovered leap-*.sock).
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Check for LEAP updates, view changelogs, and verify/install releases.
    Update(update::UpdateArgs),
}

#[derive(Subcommand)]
enum PluginCommand {
    /// List discovered plugins with trust state.
    List,
    /// Trust a plugin by id (explicit opt-in, persisted in trust.json).
    Trust {
        /// Plugin id.
        plugin_id: String,
    },
    /// Revoke trust for a plugin id (optionally only for one sha256).
    Revoke {
        plugin_id: String,
        /// Only revoke this exact hash.
        #[arg(long)]
        sha256: Option<String>,
    },
    /// Run a plugin (refuses unless TrustedPinned).
    Run {
        /// Plugin id.
        plugin_id: String,
        /// JSON string merged into the request params.
        #[arg(long, default_value = "{}")]
        params: String,
        /// Optional CSV data file to send as the plugin's table.
        #[arg(long)]
        data: Option<PathBuf>,
        /// Optional SVG export (first numeric table column).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum DoeCommand {
    /// Generate a design (no input file needed).
    Generate {
        /// full | fractional | pb | ccd | bb | optimal
        #[arg(long, value_parser = ["full", "fractional", "pb", "ccd", "bb", "optimal"])]
        r#type: String,
        /// Number of factors (required except for pb).
        #[arg(long)]
        k: Option<usize>,
        /// Fractional factorial denominator exponent p (k-p free factors).
        #[arg(long)]
        p: Option<usize>,
        /// Number of runs (pb only, 12 or 20; optimal).
        #[arg(long)]
        runs: Option<usize>,
        /// Number of factors for pb.
        #[arg(long)]
        factors: Option<usize>,
        /// CCD variant (rotatable|face-centered|inscribed).
        #[arg(long, value_parser = ["rotatable", "face-centered", "inscribed"], default_value = "rotatable")]
        variant: String,
        /// Optimal-design model order.
        #[arg(long, value_parser = ["main", "main-two-factor", "quadratic"], default_value = "main")]
        model: String,
        /// Optimal-design criterion.
        #[arg(long, value_parser = ["d", "i"], default_value = "d")]
        criterion: String,
        /// Replicates per standard run (full/fractional).
        #[arg(long, default_value = "1")]
        replicates: usize,
        /// Center points appended (full/fractional/ccd/bb).
        #[arg(long, default_value = "0")]
        center_points: usize,
        /// Blocks (full/fractional, power of 2).
        #[arg(long, default_value = "1")]
        blocks: usize,
        /// Low natural value (full/fractional).
        #[arg(long, default_value = "-1.0")]
        low: f64,
        /// High natural value (full/fractional).
        #[arg(long, default_value = "1.0")]
        high: f64,
        /// Randomize the run order deterministically.
        #[arg(long)]
        randomize: bool,
        /// Deterministic seed.
        #[arg(long, default_value = "0")]
        seed: u64,
        /// Diagnostics for optimal designs: signal delta (response units).
        #[arg(long)]
        delta: Option<f64>,
        /// Diagnostics for optimal designs: noise sigma (required with --delta).
        #[arg(long)]
        sigma: Option<f64>,
        /// Optional SVG export (scatter of the two first factors).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Fit a quadratic RSM model to a dataset (coded units).
    Fit {
        file: PathBuf,
        /// Response column.
        #[arg(long)]
        y: String,
        /// Comma-separated coded predictor columns.
        #[arg(long, value_delimiter = ',')]
        x: Vec<String>,
        /// Natural center per factor (comma-separated, for natural predictions).
        #[arg(long, value_delimiter = ',')]
        center: Option<Vec<f64>>,
        /// Natural step per factor (comma-separated, for natural predictions).
        #[arg(long, value_delimiter = ',')]
        step: Option<Vec<f64>>,
        /// Optional SVG export (scatter of x1 vs y).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// Import `input` and persist it as a `.leap` project directory.
    Save {
        input: PathBuf,
        /// Output project directory (a `.leap` directory).
        #[arg(long)]
        out: PathBuf,
    },
    /// Print a JSON summary of an existing `.leap` project.
    Open { project: PathBuf },
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// Print a JSON summary of a `.leapw` workspace file.
    Inspect {
        /// Path to the `.leapw` workspace file.
        path: PathBuf,
    },
}

// ---------------------------------------------------------------------------
// CSV round-trip value extraction
// ---------------------------------------------------------------------------

/// One parsed record batch: all cells as strings, header row excluded.
struct CsvData {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

/// A minimal RFC-4180 parser: quoted fields with `""` escapes, embedded
/// commas/newlines/CRLF inside quotes.
fn parse_csv_text(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' => in_quotes = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                // Skip a fully-empty line (trailing newline at EOF, etc.).
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(row);
                }
                row = Vec::new();
            }
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(row);
        }
    }
    rows
}

/// Render the batch to a temporary CSV via `leap_data`, then parse it back.
/// Minimal std-only temp file guard (tempfile is a dev-dependency only).
struct TempCsv {
    path: PathBuf,
}

impl TempCsv {
    fn new() -> Result<TempCsv, leap_core::LeapError> {
        let unique = format!(
            "leap-extract-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let path = std::env::temp_dir().join(unique);
        Ok(TempCsv { path })
    }
}

impl Drop for TempCsv {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn read_csv(outcome: &ImportOutcome) -> Result<CsvData, leap_core::LeapError> {
    let tmp = TempCsv::new()?;
    export_csv(&outcome.batch, &tmp.path)?;
    let text = std::fs::read_to_string(&tmp.path).map_err(leap_core::LeapError::Io)?;
    let mut parsed = parse_csv_text(&text);
    if parsed.is_empty() {
        return Ok(CsvData { header: Vec::new(), rows: Vec::new() });
    }
    let header = parsed.remove(0);
    Ok(CsvData { header, rows: parsed })
}

/// Value view of one column of a parsed CSV: the cell string per row.
struct ColumnValues {
    /// Raw cell strings (empty string = null/missing).
    cells: Vec<String>,
}

fn column_cells<'a>(data: &'a CsvData, name: &str) -> Option<ColumnValues> {
    let index = data.header.iter().position(|h| h == name)?;
    let cells = data
        .rows
        .iter()
        .map(|r| r.get(index).cloned().unwrap_or_default())
        .collect();
    Some(ColumnValues { cells })
}

/// Parse a column as f64 values. Non-numeric cells yield `None` (treated as
/// missing); if *every* cell is empty/unparseable the column is reported as
/// non-numeric.
fn numeric_column(
    data: &CsvData,
    name: &str,
) -> Result<Option<Vec<Option<f64>>>, leap_core::LeapError> {
    let Some(col) = column_cells(data, name) else { return Ok(None) };
    let mut out = Vec::with_capacity(col.cells.len());
    let mut saw_parsed = false;
    for cell in &col.cells {
        let trimmed = cell.trim();
        if trimmed.is_empty() {
            out.push(None);
            continue;
        }
        match trimmed.parse::<f64>() {
            Ok(v) => {
                saw_parsed = true;
                out.push(Some(v));
            }
            Err(_) => out.push(None),
        }
    }
    // A column is "numeric" only if some cell parsed as a number; otherwise
    // it is reported as non-numeric.
    if !saw_parsed {
        return Ok(None);
    }
    Ok(Some(out))
}

/// Extract the `row_id` column as u64 values (exactly as stored).
fn row_ids_u64(data: &CsvData) -> Result<Vec<u64>, leap_core::LeapError> {
    let col = column_cells(data, leap_data::io::ROW_ID_COLUMN)
        .ok_or_else(|| leap_core::LeapError::Schema("missing row_id column".into()))?;
    let mut out = Vec::with_capacity(col.cells.len());
    for (i, cell) in col.cells.iter().enumerate() {
        let trimmed = cell.trim();
        if trimmed.is_empty() {
            return Err(leap_core::LeapError::Schema(format!(
                "null row_id at row {}",
                i
            )));
        }
        let v: u64 = trimmed.parse().map_err(|e| {
            leap_core::LeapError::Schema(format!("row_id at row {} is not a u64: {e}", i))
        })?;
        out.push(v);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn format_of(path: &Path) -> Result<&'static str, leap_core::LeapError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "csv" => Ok("csv"),
        "parquet" => Ok("parquet"),
        other => Err(leap_core::LeapError::InvalidInput(format!(
            "unsupported file format {other:?} (expected .csv or .parquet)"
        ))),
    }
}

fn import_file(path: &Path) -> Result<ImportOutcome, leap_core::LeapError> {
    match format_of(path)? {
        "csv" => import_csv(path),
        "parquet" => import_parquet(path),
        _ => unreachable!(),
    }
}

fn select_ids(spec: Option<&str>) -> Result<Option<SelectionSet>, leap_core::LeapError> {
    let Some(spec) = spec else { return Ok(None) };
    let mut ids = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let id: u64 = part.parse().map_err(|_| {
            leap_core::LeapError::InvalidInput(format!(
                "invalid selected row id {part:?} (expected comma-separated u64 ids)"
            ))
        })?;
        ids.push(RowId(id));
    }
    if ids.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "--selected must contain at least one row id".into(),
        ));
    }
    Ok(Some(SelectionSet::from_ids(ids)))
}

/// Serialize an f64 into a JSON number, or null when non-finite (NaN/inf have
/// no JSON representation).
fn num(x: f64) -> serde_json::Value {
    if x.is_finite() {
        serde_json::json!(x)
    } else {
        serde_json::Value::Null
    }
}

fn opt_num(x: Option<f64>) -> serde_json::Value {
    match x {
        Some(v) if v.is_finite() => serde_json::json!(v),
        _ => serde_json::Value::Null,
    }
}

fn json_output(value: &serde_json::Value, compact: bool) -> String {
    if compact {
        serde_json::to_string(value).unwrap()
    } else {
        serde_json::to_string_pretty(value).unwrap()
    }
}

fn col_name_of(outcome: &ImportOutcome, name: &str) -> Result<(), leap_core::LeapError> {
    let exists = outcome
        .columns
        .iter()
        .any(|c| c.name == name);
    if !exists {
        return Err(leap_core::LeapError::InvalidInput(format!(
            "unknown column {name:?} (available: {})",
            outcome
                .columns
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}

fn required_numeric(
    data: &CsvData,
    outcome: &ImportOutcome,
    name: &str,
) -> Result<Vec<Option<f64>>, leap_core::LeapError> {
    col_name_of(outcome, name)?;
    numeric_column(data, name)?.ok_or_else(|| {
        leap_core::LeapError::InvalidInput(format!(
            "column {name:?} is not numeric (or is empty)"
        ))
    })
}

// ---------------------------------------------------------------------------
// Subcommand handlers
// ---------------------------------------------------------------------------

fn cmd_inspect(file: &Path) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let data = read_csv(&outcome)?;
    let ids = row_ids_u64(&data)?;

    let mut columns = Vec::new();
    for meta in &outcome.columns {
        let name = meta.name.clone();
        if name == leap_data::io::ROW_ID_COLUMN {
            continue; // reported separately below
        }
        let raw = data
            .header
            .iter()
            .position(|h| h == &name)
            .map(|i| {
                data.rows
                    .iter()
                    .map(|r| r.get(i).cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let null_count = raw.iter().filter(|c| c.trim().is_empty()).count();
        let numeric = numeric_column(&data, &name)?;
        let mut column = serde_json::json!({
            "name": name,
            "modeling_type": match meta.modeling_type {
                leap_core::ModelingType::Continuous => "continuous",
                leap_core::ModelingType::Nominal => "nominal",
                leap_core::ModelingType::Ordinal => "ordinal",
            },
            "nullable": meta.nullable,
            "units": meta.units.as_deref(),
            "null_count": null_count,
        });
        if let Some(values) = numeric {
            let points: Vec<SeriesPoint> = values
                .iter()
                .enumerate()
                .map(|(i, v)| SeriesPoint::new(RowId(ids[i]), v.clone()))
                .collect();
            let d = descriptives(&points);
            column["descriptives"] = serde_json::json!({
                "n_non_null": d.n_non_null,
                "n_missing": d.n_missing,
                "mean": opt_num(d.mean),
                "variance": opt_num(d.variance),
                "sd": opt_num(d.sd),
                "min": opt_num(d.min),
                "max": opt_num(d.max),
                "median": opt_num(d.median),
                "q1": opt_num(d.q1),
                "q3": opt_num(d.q3),
                "iqr": opt_num(d.iqr),
                "lag1": opt_num(d.lag1),
            });
        }
        columns.push(column);
    }

    let summary = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "row_count": outcome.batch.num_rows(),
        "row_id_column": leap_data::io::ROW_ID_COLUMN,
        "columns": columns,
    });
    Ok(json_output(&summary, false))
}

fn required_columns(
    outcome: &ImportOutcome,
    names: &[&str],
) -> Result<(), leap_core::LeapError> {
    for n in names {
        col_name_of(outcome, n)?;
    }
    Ok(())
}

fn cmd_fit_ols(
    file: &Path,
    y: &str,
    x: &[String],
    selected: Option<&str>,
    compact: bool,
) -> Result<String, leap_core::LeapError> {
    if x.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "--x requires at least one predictor column".into(),
        ));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, std::iter::once(y).chain(x.iter().map(|s| s.as_str())).collect::<Vec<_>>().as_slice())?;

    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let y_values = required_numeric(&data, &outcome, y)?;
    let mut x_columns = Vec::with_capacity(x.len());
    for name in x {
        x_columns.push(required_numeric(&data, &outcome, name)?);
    }

    let selection = select_ids(selected)?;
    let mask: Option<Vec<bool>> = selection.as_ref().map(|sel| {
        row_ids
            .iter()
            .map(|&id| sel.contains(RowId(id)))
            .collect()
    });

    // Eligible subset (finite values everywhere + selected when a selection is given).
    let mut eligible_idx = Vec::new();
    for i in 0..row_ids.len() {
        if let Some(m) = &mask {
            if !m[i] {
                continue;
            }
        }
        let y_v = y_values[i];
        let x_ok = x_columns.iter().all(|c| c[i].is_some_and(|v| v.is_finite()));
        if let Some(yv) = y_v {
            if yv.is_finite() && x_ok {
                eligible_idx.push(i);
            }
        }
    }

    let n_total = row_ids.len();
    let n_eligible = eligible_idx.len();

    // Build OLS inputs over *all* rows; the library handles ineligibility itself.
    let y_vec: Vec<f64> = y_values
        .iter()
        .map(|v| v.filter(|v| v.is_finite()).unwrap_or(f64::NAN))
        .collect();
    let x_vec: Vec<Vec<f64>> = (0..n_total)
        .map(|i| {
            x_columns
                .iter()
                .map(|c| c[i].filter(|v| v.is_finite()).unwrap_or(f64::NAN))
                .collect()
        })
        .collect();

    let names: Vec<String> = x.to_vec();
    let spec = OlsSpec {
        y: &y_vec,
        x: &x_vec,
        selection: mask.as_deref(),
        intercept: true,
        basis: Basis::Linear,
        x_names: Some(&names),
    };
    let fit = fit_ols(&spec, &CancelToken::new())?;

    // Eligible rows for diagnostics/profiler: same eligibility as OLS.
    let diag_row_ids: Vec<RowId> = eligible_idx.iter().map(|&i| RowId(row_ids[i])).collect();
    let diag_y: Vec<f64> = eligible_idx
        .iter()
        .map(|&i| y_vec[i])
        .collect();
    let mut design = Vec::with_capacity(n_eligible);
    for &i in &eligible_idx {
        let mut row = vec![1.0f64];
        for c in &x_columns {
            row.push(c[i].unwrap_or(f64::NAN));
        }
        design.push(row);
    }
    let diag = residual_diagnostics(&DiagnosticsInput {
        row_ids: diag_row_ids.clone(),
        y: diag_y,
        design: design.clone(),
    })?;

    // Profiler: means as settings, per-predictor evenly spaced grids.
    let mut predictors = Vec::with_capacity(x.len());
    let mut settings = Vec::with_capacity(x.len());
    for (j, name) in x.iter().enumerate() {
        let col = &x_columns[j];
        let mut vals: Vec<f64> = Vec::new();
        for &i in &eligible_idx {
            if let Some(v) = col[i] {
                vals.push(v);
            }
        }
        let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
        let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        predictors.push(PredictorSpec { name: name.clone(), mean, min, max });
        settings.push(mean);
    }
    let s2 = fit.residual_sd * fit.residual_sd;
    let cov_factor: Vec<Vec<f64>> = if s2 > 0.0 && fit.covariance.iter().any(|r| r.iter().any(|v| *v != 0.0)) {
        fit.covariance
            .iter()
            .map(|row| row.iter().map(|v| v / s2).collect())
            .collect()
    } else {
        fit.covariance.clone()
    };
    let model = OlsProfileModel {
        coefficients: fit.coefficients.iter().map(|c| c.estimate).collect(),
        cov_factor,
        residual_sd: fit.residual_sd,
        df: fit.df_residual,
        predictors: predictors.clone(),
        settings,
    };

    let mut profiler_slices = Vec::new();
    for (j, pred) in predictors.iter().enumerate() {
        let mut entry = serde_json::json!({ "predictor": pred.name });
        if !pred.min.is_finite() || pred.min >= pred.max {
            entry["error"] = serde_json::json!("predictor has no usable range (constant or empty)");
            profiler_slices.push(entry);
            continue;
        }
        match even_grid(pred.min, pred.max, 21).and_then(|grid| {
            model.profile_predictor(j, &grid)
        }) {
            Ok(slice) => {
                entry["points"] = serde_json::json!(slice.points.iter().map(|p| serde_json::json!({
                    "x": num(p.x),
                    "predicted_y": num(p.predicted_y),
                    "ci_lower": num(p.ci_lower),
                    "ci_upper": num(p.ci_upper),
                    "pi_lower": num(p.pi_lower),
                    "pi_upper": num(p.pi_upper),
                    "in_range": p.in_range,
                })).collect::<Vec<_>>());
            }
            Err(e) => {
                entry["error"] = serde_json::json!(e.to_string());
            }
        }
        profiler_slices.push(entry);
    }

    let coef_rows: Vec<serde_json::Value> = fit
        .coefficients
        .iter()
        .map(|c| {
            serde_json::json!({
                "name": c.name,
                "estimate": num(c.estimate),
                "std_error": num(c.std_error),
                "t_stat": num(c.t_stat),
                "p_value": num(c.p_value),
            })
        })
        .collect();

    let diag_rows: Vec<serde_json::Value> = diag
        .rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "row_id": r.row_id.0,
                "fitted": num(r.fitted),
                "raw_residual": num(r.raw_residual),
                "leverage": num(r.leverage),
                "standardized_residual": num(r.standardized_residual),
                "studentized_residual": num(r.studentized_residual),
                "cooks_distance": num(r.cooks_distance),
            })
        })
        .collect();
    let q_q: Vec<serde_json::Value> = diag
        .q_q
        .iter()
        .map(|p| {
            serde_json::json!({
                "row_id": p.row_id.0,
                "theoretical": num(p.theoretical),
                "standardized_residual": num(p.standardized_residual),
            })
        })
        .collect();

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "selected_only": selection.is_some(),
        "selection": selection.as_ref().map(|s| s.iter().map(|id| id.0).collect::<Vec<u64>>()),
        "n_total": n_total,
        "n_used": fit.n_used,
        "n_excluded_missing": fit.n_excluded_missing,
        "n_excluded_unselected": fit.n_excluded_unselected,
        "coefficients": coef_rows,
        "r_squared": num(fit.r_squared),
        "adjusted_r_squared": num(fit.adjusted_r_squared),
        "residual_sd": num(fit.residual_sd),
        "rss": num(fit.rss),
        "tss": num(fit.tss),
        "f_stat": num(fit.f_stat),
        "f_p_value": num(fit.f_p_value),
        "df_residual": fit.df_residual,
        "rank": fit.rank,
        "diagnostics": {
            "n_used": diag.n_used,
            "p": diag.p,
            "rss": num(diag.rss),
            "residual_sd": num(diag.residual_sd),
            "leverage_trace": num(diag.leverage_trace),
            "rows": diag_rows,
            "q_q": q_q,
        },
        "profiler": profiler_slices,
    });
    Ok(json_output(&out, compact))
}

fn cmd_export_svg(
    file: &Path,
    x: &str,
    y: &str,
    out: &Path,
    selected: Option<&str>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[y, x])?;

    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let x_values = required_numeric(&data, &outcome, x)?;
    let y_values = required_numeric(&data, &outcome, y)?;

    let selection = select_ids(selected)?;

    let mut points = Vec::new();
    for i in 0..row_ids.len() {
        let (Some(xv), Some(yv)) = (x_values[i], y_values[i]) else { continue };
        if !xv.is_finite() || !yv.is_finite() {
            continue;
        }
        points.push(PlotPoint { row_id: RowId(row_ids[i]), x: xv, y: yv });
    }
    if points.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "no finite x/y points to plot".into(),
        ));
    }

    let mut spec = PlotSpec {
        spec_version: 1,
        kind: PlotKind::Scatter,
        x_col: x.to_string(),
        y_col: Some(y.to_string()),
        title: None,
        x_label: None,
        y_label: None,
        selection: selection.clone(),
        bins: None,
        legend: true,
    };
    spec.y_col = Some(y.to_string());
    render_to_file(out, &spec, &points, &SvgOptions::default()).map_err(|e| {
        leap_core::LeapError::Storage(format!("SVG export failed: {e}"))
    })?;

    let summary = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "out": out.to_string_lossy().to_string(),
        "points": points.len(),
        "selected_points": selection
            .as_ref()
            .map(|s| points.iter().filter(|p| s.contains(p.row_id)).count()),
    });
    Ok(json_output(&summary, false))
}

fn cmd_project_save(input: &Path, out: &Path) -> Result<String, leap_core::LeapError> {
    let format = format_of(input)?;
    let outcome = import_file(input)?;

    let mut columns = BTreeMap::new();
    for meta in &outcome.columns {
        columns.insert(meta.name.clone(), meta.clone());
    }

    let project = Project {
        dataset_id: input.to_string_lossy().to_string(),
        version: DatasetVersion(1),
        snapshot: outcome.batch.clone(),
        columns,
        selections: Vec::new(),
        analyses: Vec::new(),
    };

    let store = ProjectStore::new(out);
    let version = store.save(&project).map_err(|e| {
        leap_core::LeapError::Storage(format!("project save failed: {e}"))
    })?;

    let summary = serde_json::json!({
        "project": out.to_string_lossy().to_string(),
        "dataset_id": project.dataset_id,
        "version": version.0,
        "format": format,
        "row_count": project.snapshot.num_rows(),
    });
    Ok(json_output(&summary, false))
}

fn cmd_project_open(project_dir: &Path) -> Result<String, leap_core::LeapError> {
    let store = ProjectStore::new(project_dir);
    let project = store.open().map_err(|e| {
        leap_core::LeapError::Storage(format!("project open failed: {e}"))
    })?;

    let mut column_meta = Vec::new();
    for (name, meta) in &project.columns {
        column_meta.push(serde_json::json!({
            "name": name,
            "modeling_type": match meta.modeling_type {
                leap_core::ModelingType::Continuous => "continuous",
                leap_core::ModelingType::Nominal => "nominal",
                leap_core::ModelingType::Ordinal => "ordinal",
            },
            "units": meta.units.as_deref(),
            "nullable": meta.nullable,
        }));
    }
    let selections: Vec<serde_json::Value> = project
        .selections
        .iter()
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "ids": s.selection.iter().map(|id| id.0).collect::<Vec<u64>>(),
            })
        })
        .collect();
    let analyses: Vec<serde_json::Value> = project
        .analyses
        .iter()
        .map(|a| {
            serde_json::json!({
                "id": a.id,
                "kind": a.kind,
                "dataset_version": a.dataset_version.0,
                "spec": a.spec,
                "result": a.result,
            })
        })
        .collect();

    let summary = serde_json::json!({
        "project": project_dir.to_string_lossy().to_string(),
        "dataset_id": project.dataset_id,
        "version": project.version.0,
        "row_count": project.snapshot.num_rows(),
        "columns": column_meta,
        "selections": selections,
        "analyses": analyses,
    });
    Ok(json_output(&summary, false))
}

const WORKSPACE_FORMAT: &str = "leap-workspace";
const WORKSPACE_SCHEMA_VERSION: u64 = 1;

#[derive(Debug, Default, PartialEq, Eq)]
struct WorkspaceRowStateCounts {
    selected: usize,
    excluded: usize,
    hidden: usize,
    labeled: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedWorkspaceDataset {
    kind: String,
    dataset_path: Option<String>,
    resolved_path: Option<String>,
    exists: bool,
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn resolve_workspace_dataset(
    ws_path: &Path,
    dataset: &serde_json::Map<String, serde_json::Value>,
) -> Result<ResolvedWorkspaceDataset, leap_core::LeapError> {
    let kind = dataset
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            leap_core::LeapError::InvalidInput(
                "missing or non-string \"dataset.kind\" field (expected \"file\" or \"demo\")"
                    .into(),
            )
        })?;

    match kind {
        "demo" => Ok(ResolvedWorkspaceDataset {
            kind: "demo".to_string(),
            dataset_path: None,
            resolved_path: None,
            exists: true,
        }),
        "file" => {
            let stored_path = dataset
                .get("path")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty());
            let fallback_absolute = dataset
                .get("fallback_absolute")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty());
            let base_dir = ws_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));

            let (resolved_path, exists) = match stored_path {
                Some(primary_str) => {
                    let raw_primary = base_dir.join(primary_str);
                    let norm_primary = normalize_path(&raw_primary);
                    if raw_primary.exists() {
                        let display = if norm_primary.exists() {
                            norm_primary
                        } else {
                            raw_primary
                        };
                        (Some(display.to_string_lossy().into_owned()), true)
                    } else if let Some(fb_str) = fallback_absolute {
                        let raw_fb = PathBuf::from(fb_str);
                        let norm_fb = normalize_path(&raw_fb);
                        if raw_fb.exists() {
                            let display = if norm_fb.exists() { norm_fb } else { raw_fb };
                            (Some(display.to_string_lossy().into_owned()), true)
                        } else {
                            (Some(norm_primary.to_string_lossy().into_owned()), false)
                        }
                    } else {
                        (Some(norm_primary.to_string_lossy().into_owned()), false)
                    }
                }
                None => match fallback_absolute {
                    Some(fb_str) => {
                        let raw_fb = PathBuf::from(fb_str);
                        let norm_fb = normalize_path(&raw_fb);
                        let exists = raw_fb.exists();
                        let display = if exists && !norm_fb.exists() {
                            raw_fb
                        } else {
                            norm_fb
                        };
                        (Some(display.to_string_lossy().into_owned()), exists)
                    }
                    None => (None, false),
                },
            };

            Ok(ResolvedWorkspaceDataset {
                kind: "file".to_string(),
                dataset_path: stored_path.map(str::to_string),
                resolved_path,
                exists,
            })
        }
        other => Err(leap_core::LeapError::InvalidInput(format!(
            "unsupported dataset kind {other:?} (expected \"file\" or \"demo\")"
        ))),
    }
}

fn count_row_state_array(items: &[serde_json::Value]) -> WorkspaceRowStateCounts {
    let mut counts = WorkspaceRowStateCounts::default();
    for item in items {
        if item.get("selected").and_then(serde_json::Value::as_bool) == Some(true) {
            counts.selected += 1;
        }
        if item.get("excluded").and_then(serde_json::Value::as_bool) == Some(true) {
            counts.excluded += 1;
        }
        if item.get("hidden").and_then(serde_json::Value::as_bool) == Some(true) {
            counts.hidden += 1;
        }
        if item.get("labeled").and_then(serde_json::Value::as_bool) == Some(true) {
            counts.labeled += 1;
        }
    }
    counts
}

fn count_row_state_field(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> usize {
    match map.get(key) {
        Some(serde_json::Value::Array(items)) => items.len(),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0),
        _ => 0,
    }
}

fn summarize_row_states(
    value: Option<&serde_json::Value>,
) -> Result<WorkspaceRowStateCounts, leap_core::LeapError> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(WorkspaceRowStateCounts::default()),
        Some(serde_json::Value::Array(items)) => Ok(count_row_state_array(items)),
        Some(serde_json::Value::Object(map)) => {
            if let Some(serde_json::Value::Array(flags)) = map.get("flags") {
                Ok(count_row_state_array(flags))
            } else {
                Ok(WorkspaceRowStateCounts {
                    selected: count_row_state_field(map, "selected"),
                    excluded: count_row_state_field(map, "excluded"),
                    hidden: count_row_state_field(map, "hidden"),
                    labeled: count_row_state_field(map, "labeled"),
                })
            }
        }
        Some(_) => Err(leap_core::LeapError::InvalidInput(
            "\"row_states\" field must be a JSON array or object".into(),
        )),
    }
}

fn cmd_workspace_inspect(path: &Path) -> Result<String, leap_core::LeapError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        leap_core::LeapError::InvalidInput(format!(
            "cannot read workspace file {}: {e}",
            path.display()
        ))
    })?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
        leap_core::LeapError::Parse(format!("invalid workspace JSON in {}: {e}", path.display()))
    })?;
    let Some(root) = parsed.as_object() else {
        return Err(leap_core::LeapError::InvalidInput(
            "workspace root must be a JSON object".into(),
        ));
    };

    match root.get("format").and_then(serde_json::Value::as_str) {
        Some(WORKSPACE_FORMAT) => {}
        Some(other) => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "unsupported workspace format {other:?} (expected {WORKSPACE_FORMAT:?})"
            )));
        }
        None => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "missing or non-string \"format\" field (expected {WORKSPACE_FORMAT:?})"
            )));
        }
    }

    match root.get("schema_version").and_then(serde_json::Value::as_u64) {
        Some(WORKSPACE_SCHEMA_VERSION) => {}
        Some(other) => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "unsupported workspace schema_version {other} (expected {WORKSPACE_SCHEMA_VERSION})"
            )));
        }
        None => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "missing or invalid \"schema_version\" field (expected {WORKSPACE_SCHEMA_VERSION})"
            )));
        }
    }

    let Some(dataset) = root.get("dataset").and_then(serde_json::Value::as_object) else {
        return Err(leap_core::LeapError::InvalidInput(
            "missing or invalid \"dataset\" object".into(),
        ));
    };
    let dataset_info = resolve_workspace_dataset(path, dataset)?;

    let (report_count, report_platforms) = match root.get("reports") {
        None | Some(serde_json::Value::Null) => (0usize, Vec::new()),
        Some(serde_json::Value::Array(items)) => {
            let platforms = items
                .iter()
                .filter_map(|item| {
                    item.get("platform")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| item.get("kind").and_then(serde_json::Value::as_str))
                        .or_else(|| item.as_str())
                        .map(str::to_string)
                })
                .collect::<Vec<_>>();
            (items.len(), platforms)
        }
        Some(_) => {
            return Err(leap_core::LeapError::InvalidInput(
                "\"reports\" field must be a JSON array".into(),
            ));
        }
    };

    let graph_builder_open = root
        .get("graph_builder")
        .and_then(|gb| gb.get("open"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    let formula_count = match root.get("formulas") {
        None | Some(serde_json::Value::Null) => 0usize,
        Some(serde_json::Value::Array(items)) => items.len(),
        Some(_) => {
            return Err(leap_core::LeapError::InvalidInput(
                "\"formulas\" field must be a JSON array".into(),
            ));
        }
    };

    let script_count = match root.get("sidebar").and_then(|s| s.get("scripts")) {
        None | Some(serde_json::Value::Null) => 0usize,
        Some(serde_json::Value::Array(items)) => items.len(),
        Some(_) => {
            return Err(leap_core::LeapError::InvalidInput(
                "\"sidebar.scripts\" field must be a JSON array".into(),
            ));
        }
    };

    let row_states = summarize_row_states(root.get("row_states"))?;

    let profile = root
        .get("workspace")
        .and_then(|w| w.get("profile"))
        .and_then(serde_json::Value::as_str);

    let mut summary = serde_json::json!({
        "workspace": path.to_string_lossy().to_string(),
        "format": WORKSPACE_FORMAT,
        "schema_version": WORKSPACE_SCHEMA_VERSION,
        "dataset_kind": dataset_info.kind,
        "dataset_path": dataset_info.dataset_path,
        "resolved_dataset_path": dataset_info.resolved_path,
        "dataset_exists": dataset_info.exists,
        "report_count": report_count,
        "report_platforms": report_platforms,
        "graph_builder_open": graph_builder_open,
        "formula_count": formula_count,
        "script_count": script_count,
        "row_states": {
            "selected": row_states.selected,
            "excluded": row_states.excluded,
            "hidden": row_states.hidden,
            "labeled": row_states.labeled,
        },
        "profile": profile,
    });
    if let Some(map) = summary.as_object_mut() {
        if let Some(expected_rows) = dataset
            .get("expected_rows")
            .and_then(serde_json::Value::as_u64)
        {
            map.insert("expected_rows".into(), serde_json::json!(expected_rows));
        }
        if let Some(expected_columns) = dataset.get("expected_columns") {
            if expected_columns.is_u64() || expected_columns.is_array() {
                map.insert("expected_columns".into(), expected_columns.clone());
            }
        }
    }
    Ok(json_output(&summary, false))
}

// ---------------------------------------------------------------------------
// G4 helpers
// ---------------------------------------------------------------------------

fn parse_alternative(s: &str) -> Result<Alternative, leap_core::LeapError> {
    match s {
        "two-sided" => Ok(Alternative::TwoSided),
        "greater" => Ok(Alternative::Greater),
        "less" => Ok(Alternative::Less),
        other => Err(leap_core::LeapError::InvalidInput(format!(
            "unknown alternative {other:?} (expected two-sided|greater|less)"
        ))),
    }
}

fn cmd_ttest(
    file: &Path,
    mode: &str,
    column: Option<&str>,
    a: Option<&str>,
    b: Option<&str>,
    mu0: Option<f64>,
    alpha: f64,
    alternative: &str,
    equal_var: bool,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let alt = parse_alternative(alternative)?;
    let data = read_csv(&outcome)?;

    let result = match mode {
        "one" => {
            let col = column.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "one-sample mode requires --column".into(),
            ))?;
            let mu0 = mu0.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "one-sample mode requires --mu0".into(),
            ))?;
            required_columns(&outcome, &[col])?;
            let values = required_numeric(&data, &outcome, col)?;
            one_sample_ttest(&values, mu0, alpha, alt)?
        }
        "two" => {
            let (a, b) = two_cols(&outcome, a, b)?;
            let va = required_numeric(&data, &outcome, a)?;
            let vb = required_numeric(&data, &outcome, b)?;
            two_sample_ttest(&va, &vb, equal_var, alpha, alt)?
        }
        "paired" => {
            let (a, b) = two_cols(&outcome, a, b)?;
            let va = required_numeric(&data, &outcome, a)?;
            let vb = required_numeric(&data, &outcome, b)?;
            paired_ttest(&va, &vb, alpha, alt)?
        }
        other => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "unknown ttest mode {other:?}"
            )))
        }
    };

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": mode,
        "alpha": alpha,
        "alternative": alternative,
        "mean_difference": num(result.mean_difference),
        "se": num(result.se),
        "t": num(result.t),
        "df": opt_num(result.df),
        "p_value": num(result.p_value),
        "ci_low": opt_num(result.ci_low),
        "ci_high": opt_num(result.ci_high),
        "cohens_d": opt_num(result.cohens_d),
        "hedges_g": opt_num(result.hedges_g),
        "n": result.n,
        "n_missing": result.n_missing,
    });
    Ok(json_output(&out, false))
}

fn two_cols<'a>(
    outcome: &ImportOutcome,
    a: Option<&'a str>,
    b: Option<&'a str>,
) -> Result<(&'a str, &'a str), leap_core::LeapError> {
    let a = a.ok_or_else(|| leap_core::LeapError::InvalidInput(
        "two/paired mode requires --a and --b".into(),
    ))?;
    let b = b.ok_or_else(|| leap_core::LeapError::InvalidInput(
        "two/paired mode requires --a and --b".into(),
    ))?;
    required_columns(outcome, &[a, b])?;
    Ok((a, b))
}

fn cmd_nonparametric(
    file: &Path,
    mode: &str,
    a: Option<&str>,
    b: Option<&str>,
    value: Option<&str>,
    group: Option<&str>,
    x: Option<&str>,
    y: Option<&str>,
    continuity_correction: bool,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let data = read_csv(&outcome)?;

    let mut out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": mode,
    });

    match mode {
        "mann-whitney" => {
            let (a_name, b_name) = two_cols(&outcome, a, b)?;
            let va = required_numeric(&data, &outcome, a_name)?;
            let vb = required_numeric(&data, &outcome, b_name)?;
            let xa: Vec<f64> = va.iter().flatten().copied().filter(|v| v.is_finite()).collect();
            let xb: Vec<f64> = vb.iter().flatten().copied().filter(|v| v.is_finite()).collect();
            let r = mann_whitney_u(&xa, &xb, continuity_correction)?;
            out["u"] = num(r.u);
            out["mean"] = num(r.mean);
            out["sd"] = num(r.sd);
            out["z"] = num(r.z);
            out["p_value"] = num(r.p_value);
            out["n_a"] = serde_json::json!(xa.len());
            out["n_b"] = serde_json::json!(xb.len());
        }
        "wilcoxon" => {
            let (a_name, b_name) = two_cols(&outcome, a, b)?;
            let va = required_numeric(&data, &outcome, a_name)?;
            let vb = required_numeric(&data, &outcome, b_name)?;
            let mut diffs = Vec::new();
            for i in 0..va.len() {
                if let (Some(x), Some(y)) = (va[i], vb[i]) {
                    if x.is_finite() && y.is_finite() {
                        diffs.push(x - y);
                    }
                }
            }
            let r = wilcoxon_signed_rank(&diffs, continuity_correction)?;
            out["w_plus"] = num(r.w_plus);
            out["n"] = serde_json::json!(r.n);
            out["mean"] = num(r.mean);
            out["sd"] = num(r.sd);
            out["z"] = num(r.z);
            out["p_value"] = num(r.p_value);
        }
        "kruskal" => {
            let value = value.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "kruskal mode requires --value and --group".into(),
            ))?;
            let group = group.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "kruskal mode requires --value and --group".into(),
            ))?;
            required_columns(&outcome, &[value, group])?;
            let values = required_numeric(&data, &outcome, value)?;
            let col = column_cells(&data, group).ok_or_else(|| leap_core::LeapError::Schema(
                format!("group column {group:?} missing"),
            ))?;
            let mut groups: std::collections::BTreeMap<String, Vec<f64>> = std::collections::BTreeMap::new();
            for (i, cell) in col.cells.iter().enumerate() {
                let label = cell.trim().to_string();
                if label.is_empty() {
                    continue;
                }
                if let Some(v) = values[i] {
                    if v.is_finite() {
                        groups.entry(label).or_default().push(v);
                    }
                }
            }
            if groups.len() < 2 {
                return Err(leap_core::LeapError::InsufficientData(
                    "kruskal-wallis requires at least 2 groups with values".into(),
                ));
            }
            let group_list: Vec<Vec<f64>> = groups.values().cloned().collect();
            let r = kruskal_wallis_h(&group_list)?;
            out["h"] = num(r.h);
            out["df"] = serde_json::json!(r.df);
            out["p_value"] = num(r.p_value);
            out["groups"] = serde_json::json!(groups.keys().cloned().collect::<Vec<_>>());
        }
        "spearman" | "kendall" => {
            let (x, y) = (x.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "spearman/kendall mode requires --x and --y".into(),
            ))?, y.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "spearman/kendall mode requires --x and --y".into(),
            ))?);
            required_columns(&outcome, &[x, y])?;
            let xv = required_numeric(&data, &outcome, x)?;
            let yv = required_numeric(&data, &outcome, y)?;
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            for i in 0..xv.len() {
                if let (Some(x), Some(y)) = (xv[i], yv[i]) {
                    if x.is_finite() && y.is_finite() {
                        xs.push(x);
                        ys.push(y);
                    }
                }
            }
            if mode == "spearman" {
                let r = spearman_rho(&xs, &ys)?;
                out["rho"] = num(r.rho);
                out["z"] = num(r.z);
                out["p_value"] = num(r.p_value);
            } else {
                let r = kendall_tau_b(&xs, &ys)?;
                out["tau"] = num(r.tau);
                out["z"] = num(r.z);
                out["p_value"] = num(r.p_value);
            }
            out["n"] = serde_json::json!(xs.len());
        }
        other => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "unknown nonparametric mode {other:?}"
            )))
        }
    }
    Ok(json_output(&out, false))
}

fn cmd_contingency(
    file: &Path,
    rows: &str,
    cols: &str,
    confidence: f64,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[rows, cols])?;
    let data = read_csv(&outcome)?;

    let row_cells = column_cells(&data, rows).ok_or_else(|| leap_core::LeapError::Schema(
        format!("row column {rows:?} missing"),
    ))?;
    let col_cells = column_cells(&data, cols).ok_or_else(|| leap_core::LeapError::Schema(
        format!("column column {cols:?} missing"),
    ))?;

    let mut row_labels: Vec<String> = Vec::new();
    let mut col_labels: Vec<String> = Vec::new();
    for c in row_cells.cells.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        if !row_labels.contains(&c) {
            row_labels.push(c);
        }
    }
    for c in col_cells.cells.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        if !col_labels.contains(&c) {
            col_labels.push(c);
        }
    }
    row_labels.sort();
    col_labels.sort();
    if row_labels.is_empty() || col_labels.is_empty() {
        return Err(leap_core::LeapError::InsufficientData(
            "contingency table has no usable rows".into(),
        ));
    }

    let mut counts = vec![vec![0.0f64; col_labels.len()]; row_labels.len()];
    for i in 0..row_cells.cells.len() {
        let r = row_cells.cells[i].trim();
        let c = col_cells.cells[i].trim();
        if r.is_empty() || c.is_empty() {
            continue;
        }
        let ri = row_labels.iter().position(|l| l == r).unwrap();
        let ci = col_labels.iter().position(|l| l == c).unwrap();
        counts[ri][ci] += 1.0;
    }

    let table = ContingencyTable::new(counts).map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
    let expected = table.expected().map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
    let chi = table.chi_square().map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
    let lr = table.likelihood_ratio().map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
    let cramer_v = table.cramer_v().map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;

    let mut fisher = serde_json::Value::Null;
    let mut odds = serde_json::Value::Null;
    if table.rows() == 2 && table.cols() == 2 {
        let f = table.fisher_exact().map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
        fisher = serde_json::json!({ "p_value": num(f.p_value) });
        let o = table.odds_ratio(confidence).map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;
        odds = serde_json::json!({
            "odds_ratio": num(o.odds_ratio),
            "log_odds_se": num(o.log_odds_se),
            "confidence_interval": [num(o.confidence_interval.0), num(o.confidence_interval.1)],
            "haldane_anscombe_applied": o.haldane_anscombe_applied,
        });
    }

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "row_column": rows,
        "col_column": cols,
        "row_labels": row_labels,
        "col_labels": col_labels,
        "counts": table.counts(),
        "expected": expected,
        "row_totals": table.row_totals(),
        "col_totals": table.col_totals(),
        "grand_total": table.grand_total(),
        "chi_square": { "statistic": num(chi.statistic), "df": num(chi.df), "p_value": num(chi.p_value) },
        "likelihood_ratio": { "statistic": num(lr.statistic), "df": num(lr.df), "p_value": num(lr.p_value) },
        "cramer_v": num(cramer_v),
        "fisher_exact": fisher,
        "odds_ratio": odds,
    });
    Ok(json_output(&out, false))
}

fn cmd_glm(
    file: &Path,
    y: &str,
    x: &[String],
    family: &str,
    selected: Option<&str>,
) -> Result<String, leap_core::LeapError> {
    if x.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "--x requires at least one predictor column".into(),
        ));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, std::iter::once(y).chain(x.iter().map(|s| s.as_str())).collect::<Vec<_>>().as_slice())?;

    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let y_values = required_numeric(&data, &outcome, y)?;
    let mut x_columns = Vec::with_capacity(x.len());
    for name in x {
        x_columns.push(required_numeric(&data, &outcome, name)?);
    }

    let selection = select_ids(selected)?;
    let mask: Option<Vec<bool>> = selection.as_ref().map(|sel| {
        row_ids.iter().map(|&id| sel.contains(RowId(id))).collect()
    });

    let n_total = row_ids.len();
    let y_vec: Vec<f64> = y_values.iter().map(|v| v.filter(|v| v.is_finite()).unwrap_or(f64::NAN)).collect();
    let x_vec: Vec<Vec<f64>> = (0..n_total).map(|i| {
        x_columns.iter().map(|c| c[i].filter(|v| v.is_finite()).unwrap_or(f64::NAN)).collect()
    }).collect();

    let fam = match family {
        "binomial" => Family::Binomial,
        "poisson" => Family::Poisson,
        other => return Err(leap_core::LeapError::InvalidInput(format!(
            "unknown family {other:?} (expected binomial|poisson)"
        ))),
    };

    let names: Vec<String> = x.to_vec();
    let spec = GlmSpec {
        y: &y_vec,
        x: &x_vec,
        selection: mask.as_deref(),
        intercept: true,
        family: fam,
        x_names: Some(&names),
        max_iter: 100,
        tol: 1e-8,
    };
    let fit = fit_glm(&spec, &CancelToken::new())?;

    let coefs: Vec<serde_json::Value> = fit.coefficients.iter().map(|c| serde_json::json!({
        "name": c.name,
        "estimate": num(c.estimate),
        "std_error": num(c.std_error),
        "z_stat": num(c.z_stat),
        "p_value": num(c.p_value),
        "ci_low": num(c.ci_low),
        "ci_high": num(c.ci_high),
        "ratio": num(c.ratio),
    })).collect();

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "family": family,
        "selected_only": selection.is_some(),
        "n_total": n_total,
        "n_used": fit.n_used,
        "n_excluded_missing": fit.n_excluded_missing,
        "n_excluded_unselected": fit.n_excluded_unselected,
        "converged": fit.converged,
        "iterations": fit.iterations,
        "n_params": fit.n_params,
        "rank": fit.rank,
        "coefficients": coefs,
        "deviance_null": num(fit.deviance_null),
        "deviance_residual": num(fit.deviance_residual),
        "log_likelihood": num(fit.log_likelihood),
        "aic": num(fit.aic),
        "bic": num(fit.bic),
    });
    Ok(json_output(&out, false))
}

fn cmd_pca(
    file: &Path,
    columns: &[String],
    mode: &str,
) -> Result<String, leap_core::LeapError> {
    if columns.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "--columns requires at least one column".into(),
        ));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, columns.iter().map(|s| s.as_str()).collect::<Vec<_>>().as_slice())?;
    let data = read_csv(&outcome)?;

    let mut col_vecs = Vec::with_capacity(columns.len());
    for name in columns {
        let vals = required_numeric(&data, &outcome, name)?;
        col_vecs.push(vals.iter().map(|v| v.unwrap_or(f64::NAN)).collect());
    }

    let pca_mode = match mode {
        "standardized" => PcaMode::Standardized,
        "centered" => PcaMode::Centered,
        other => return Err(leap_core::LeapError::InvalidInput(format!(
            "unknown pca mode {other:?}"
        ))),
    };
    let result = pca(&col_vecs, pca_mode)?;

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": mode,
        "columns": columns,
        "eigenvalues": result.eigenvalues.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "explained_variance_ratio": result.explained_variance_ratio.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "cumulative_variance": result.cumulative_variance.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "loadings": result.loadings,
        "scores": result.scores,
    });
    Ok(json_output(&out, false))
}

fn fmt_params(kind: &str, params: &FittedParams) -> serde_json::Value {
    match params {
        FittedParams::Normal { mean, sd } => serde_json::json!({ "kind": kind, "mean": num(*mean), "sd": num(*sd) }),
        FittedParams::Lognormal { mu, sigma } => serde_json::json!({ "kind": kind, "mu": num(*mu), "sigma": num(*sigma) }),
        FittedParams::Exponential { scale } => serde_json::json!({ "kind": kind, "scale": num(*scale) }),
        FittedParams::Weibull { shape, scale } => serde_json::json!({ "kind": kind, "shape": num(*shape), "scale": num(*scale) }),
    }
}

fn kind_name(k: leap_stats::distribution::DistributionKind) -> &'static str {
    match k {
        leap_stats::distribution::DistributionKind::Normal => "normal",
        leap_stats::distribution::DistributionKind::Lognormal => "lognormal",
        leap_stats::distribution::DistributionKind::Exponential => "exponential",
        leap_stats::distribution::DistributionKind::Weibull => "weibull",
    }
}

fn cmd_distribution(
    file: &Path,
    column: &str,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let values = required_numeric(&data, &outcome, column)?;
    let vals: Vec<f64> = values.iter().flatten().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return Err(leap_core::LeapError::InsufficientData(
            "distribution requires at least one finite observation".into(),
        ));
    }

    let fits = compare_fits(&vals)?;
    let fits_json: Vec<serde_json::Value> = fits.iter().map(|f| serde_json::json!({
        "kind": kind_name(f.kind),
        "params": fmt_params(kind_name(f.kind), &f.params),
        "log_likelihood": num(f.log_likelihood),
        "n_params": f.n_params,
        "aic": num(f.aic),
        "bic": num(f.bic),
        "n": f.n,
    })).collect();

    let ad = anderson_darling_normality(&vals).ok();
    let quantiles = empirical_quantiles(&vals)?;

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "column": column,
        "n": vals.len(),
        "fits": fits_json,
        "anderson_darling": ad.map(|a| serde_json::json!({
            "statistic": num(a.statistic),
            "adjusted_statistic": num(a.adjusted_statistic),
            "p_value": num(a.p_value),
            "n": a.n,
        })),
        "quantiles": {
            "p5": num(quantiles.p5),
            "p25": num(quantiles.p25),
            "p50": num(quantiles.p50),
            "p75": num(quantiles.p75),
            "p95": num(quantiles.p95),
            "n": quantiles.n,
        },
    });
    Ok(json_output(&out, false))
}

fn cmd_formula(
    file: &Path,
    formulas: &[String],
) -> Result<String, leap_core::LeapError> {
    if formulas.is_empty() {
        return Err(leap_core::LeapError::InvalidInput(
            "--formula requires at least one \"name = expression\"".into(),
        ));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let data = read_csv(&outcome)?;

    // Parse "name = expr" definitions.
    let mut defs: Vec<(String, String)> = Vec::new();
    for spec in formulas {
        let eq = spec.find('=').ok_or_else(|| leap_core::LeapError::InvalidInput(
            format!("formula must be of the form \"name = expression\", got {spec:?}"),
        ))?;
        let name = spec[..eq].trim().to_string();
        let expr = spec[eq + 1..].trim().to_string();
        if name.is_empty() || expr.is_empty() {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "formula must be of the form \"name = expression\", got {spec:?}"
            )));
        }
        defs.push((name, expr));
    }

    let formula_set = FormulaSet::build(&defs.iter().map(|(n, e)| (n.clone(), e.clone())).collect::<Vec<_>>())
        .map_err(|e| leap_core::LeapError::InvalidInput(format!("invalid formula set: {e}")))?;

    // Check data columns referenced by formulas exist.
    for col in formula_set.required_data_columns() {
        col_name_of(&outcome, col)?;
    }

    // Pre-extract numeric cells as f64 maps.
    let mut col_cells: std::collections::HashMap<String, Vec<Option<f64>>> = std::collections::HashMap::new();
    for name in formula_set.required_data_columns() {
        if let Some(vals) = numeric_column(&data, name)? {
            col_cells.insert(name.to_string(), vals);
        } else {
            // Non-numeric data column: formulas will resolve it to Missing.
            col_cells.insert(name.to_string(), vec![None; data.rows.len()]);
        }
    }

    let mut result_formulas = Vec::new();
    for (name, expr) in &defs {
        let mut values: Vec<serde_json::Value> = Vec::with_capacity(data.rows.len());
        for row in 0..data.rows.len() {
            let mut env: std::collections::HashMap<String, FormulaValue> = std::collections::HashMap::new();
            for (col_name, cell_vals) in &col_cells {
                let v = cell_vals.get(row).copied().unwrap_or(None);
                env.insert(col_name.clone(), match v {
                    Some(x) if x.is_finite() => FormulaValue::Number(x),
                    _ => FormulaValue::Missing,
                });
            }
            let v = formula_set.evaluate(name, &env)
                .map_err(|e| leap_core::LeapError::InvalidInput(format!("formula {name:?}: {e}")))?;
            values.push(match v {
                FormulaValue::Number(x) if x.is_finite() => serde_json::json!(x),
                FormulaValue::Bool(b) => serde_json::json!(b),
                _ => serde_json::Value::Null,
            });
        }
        result_formulas.push(serde_json::json!({
            "name": name,
            "expression": expr,
            "values": values,
        }));
    }

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "formulas": result_formulas,
    });
    Ok(json_output(&out, false))
}

fn cmd_graph_svg(
    file: &Path,
    kind: &str,
    x: Option<&str>,
    y: Option<&str>,
    column: Option<&str>,
    bins: u32,
    out: &Path,
    selected: Option<&str>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let selection = select_ids(selected)?;

    match kind {
        "histogram" => {
            let column = column.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "histogram mode requires --column".into(),
            ))?;
            required_columns(&outcome, &[column])?;
            let values = required_numeric(&data, &outcome, column)?;
            let vals: Vec<f64> = values.iter().flatten().copied().filter(|v| v.is_finite()).collect();
            if vals.is_empty() {
                return Err(leap_core::LeapError::InvalidInput(
                    "histogram requires at least one finite value".into(),
                ));
            }
            let bin_list = compute_histogram(&vals, bins).map_err(|e| leap_core::LeapError::Numerical(e.to_string()))?;

            let hist_values: Vec<HistogramValue> = values.iter().enumerate()
                .filter_map(|(i, v)| v.filter(|v| v.is_finite()).map(|v| HistogramValue { row_id: RowId(row_ids[i]), value: v }))
                .collect();

            let spec = PlotSpec {
                spec_version: 1,
                kind: PlotKind::Histogram,
                x_col: column.to_string(),
                y_col: None,
                title: None,
                x_label: None,
                y_label: None,
                selection: selection.clone(),
                bins: Some(bins),
                legend: true,
            };
            let svg = render_histogram_svg(&spec, &hist_values, &SvgOptions::default())
                .map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
            write_svg_file(out, &svg).map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;

            let summary = serde_json::json!({
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "out": out.to_string_lossy().to_string(),
                "kind": "histogram",
                "column": column,
                "bins": bins,
                "bin_count": bin_list.len(),
                "values": vals.len(),
                "selected_points": selection.as_ref().map(|s| hist_values.iter().filter(|v| s.contains(v.row_id)).count()),
            });
            Ok(json_output(&summary, false))
        }
        "scatter" | "line" => {
            let (x_name, y_name) = (x.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "scatter/line mode requires --x and --y".into(),
            ))?, y.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "scatter/line mode requires --x and --y".into(),
            ))?);
            required_columns(&outcome, &[y_name, x_name])?;
            let x_values = required_numeric(&data, &outcome, x_name)?;
            let y_values = required_numeric(&data, &outcome, y_name)?;

            let mut points = Vec::new();
            for i in 0..row_ids.len() {
                let (Some(xv), Some(yv)) = (x_values[i], y_values[i]) else { continue };
                if !xv.is_finite() || !yv.is_finite() {
                    continue;
                }
                points.push(PlotPoint { row_id: RowId(row_ids[i]), x: xv, y: yv });
            }
            if points.is_empty() {
                return Err(leap_core::LeapError::InvalidInput(
                    "no finite x/y points to plot".into(),
                ));
            }

            let spec = PlotSpec {
                spec_version: 1,
                kind: if kind == "line" { PlotKind::Line } else { PlotKind::Scatter },
                x_col: x_name.to_string(),
                y_col: Some(y_name.to_string()),
                title: None,
                x_label: None,
                y_label: None,
                selection: selection.clone(),
                bins: None,
                legend: true,
            };
            let svg = render_svg(&spec, &points, &SvgOptions::default())
                .map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
            write_svg_file(out, &svg).map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;

            let summary = serde_json::json!({
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "out": out.to_string_lossy().to_string(),
                "kind": kind,
                "points": points.len(),
                "selected_points": selection.as_ref().map(|s| points.iter().filter(|p| s.contains(p.row_id)).count()),
            });
            Ok(json_output(&summary, false))
        }
        other => Err(leap_core::LeapError::InvalidInput(format!(
            "unknown graph kind {other:?}"
        ))),
    }
}



// ---------------------------------------------------------------------------
// G5 helpers
// ---------------------------------------------------------------------------

fn cell_value_json(v: &CellValue) -> serde_json::Value {
    match v {
        CellValue::Float(x) => num(*x),
        CellValue::Int(i) => serde_json::json!(i),
        CellValue::Text(t) => serde_json::json!(t),
        CellValue::Null => serde_json::Value::Null,
    }
}

fn design_factor_json(f: &leap_core::DesignFactor) -> serde_json::Value {
    let factor_type = match &f.factor_type {
        FactorType::Continuous { low, high } => {
            serde_json::json!({"type": "continuous", "low": num(*low), "high": num(*high)})
        }
        FactorType::Categorical { levels } => {
            serde_json::json!({"type": "categorical", "levels": levels})
        }
    };
    serde_json::json!({ "name": f.name, "factor_type": factor_type })
}

/// Render a scatter SVG of two numeric series (all rows already finite/eligible).
fn write_scatter_svg(
    out: &Path,
    x_col: &str,
    y_col: &str,
    xs: &[f64],
    ys: &[f64],
    ids: &[u64],
) -> Result<(), leap_core::LeapError> {
    let points: Vec<PlotPoint> = xs
        .iter()
        .zip(ys.iter())
        .enumerate()
        .map(|(i, (&x, &y))| PlotPoint { row_id: RowId(ids[i]), x, y })
        .collect();
    let spec = PlotSpec {
        spec_version: 1,
        kind: PlotKind::Scatter,
        x_col: x_col.to_string(),
        y_col: Some(y_col.to_string()),
        title: None,
        x_label: None,
        y_label: None,
        selection: None,
        bins: None,
        legend: true,
    };
    render_to_file(out, &spec, &points, &SvgOptions::default()).map_err(|e| {
        leap_core::LeapError::Storage(format!("SVG export failed: {e}"))
    })
}

/// Render a line SVG of two numeric series in input order.
fn write_line_svg(
    out: &Path,
    x_col: &str,
    y_col: &str,
    xs: &[f64],
    ys: &[f64],
    ids: &[u64],
) -> Result<(), leap_core::LeapError> {
    let points: Vec<PlotPoint> = xs
        .iter()
        .zip(ys.iter())
        .enumerate()
        .map(|(i, (&x, &y))| PlotPoint { row_id: RowId(ids[i]), x, y })
        .collect();
    let spec = PlotSpec {
        spec_version: 1,
        kind: PlotKind::Line,
        x_col: x_col.to_string(),
        y_col: Some(y_col.to_string()),
        title: None,
        x_label: None,
        y_label: None,
        selection: None,
        bins: None,
        legend: true,
    };
    let svg = render_svg(&spec, &points, &SvgOptions::default())
        .map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
    write_svg_file(out, &svg).map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))
}

/// Render a histogram SVG of a numeric series.
fn write_histogram_svg(
    out: &Path,
    column: &str,
    values: &[f64],
    ids: &[u64],
    bins: u32,
) -> Result<(), leap_core::LeapError> {
    let hist_values: Vec<HistogramValue> = values
        .iter()
        .zip(ids.iter())
        .map(|(&v, &id)| HistogramValue { row_id: RowId(id), value: v })
        .collect();
    let spec = PlotSpec {
        spec_version: 1,
        kind: PlotKind::Histogram,
        x_col: column.to_string(),
        y_col: None,
        title: None,
        x_label: None,
        y_label: None,
        selection: None,
        bins: Some(bins),
        legend: true,
    };
    let svg = render_histogram_svg(&spec, &hist_values, &SvgOptions::default())
        .map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
    write_svg_file(out, &svg).map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))
}

/// Parse an event column cell into a bool: 1/true/event/yes/failure => true,
/// 0/false/censored/no/alive => false, unparseable => None.
fn parse_event_cell(cell: &str) -> Option<bool> {
    let t = cell.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    match t.as_str() {
        "1" | "true" | "event" | "yes" | "failed" | "failure" | "fail" => Some(true),
        "0" | "false" | "censored" | "no" | "alive" | "censor" => Some(false),
        _ => match t.parse::<f64>() {
            Ok(v) if v == 1.0 => Some(true),
            Ok(v) if v == 0.0 => Some(false),
            Ok(_) => None,
            Err(_) => None,
        },
    }
}

/// Extract an event column plus the eligible row mask (finite time + parseable event).
fn event_rows(
    data: &CsvData,
    event_col: &str,
) -> Result<(Vec<usize>, Vec<bool>, Vec<bool>), leap_core::LeapError> {
    let col = column_cells(data, event_col).ok_or_else(|| leap_core::LeapError::InvalidInput(
        format!("unknown column {event_col:?}"),
    ))?;
    let keep: Vec<bool> = col.cells.iter().map(|c| parse_event_cell(c).is_some()).collect();
    let mut idx = Vec::new();
    let mut events = Vec::new();
    for (i, c) in col.cells.iter().enumerate() {
        if let Some(e) = parse_event_cell(c) {
            idx.push(i);
            events.push(e);
        }
    }
    Ok((idx, events, keep))
}

// ---------------------------------------------------------------------------
// G5: doe
// ---------------------------------------------------------------------------

fn cmd_doe_generate(
    r#type: &str,
    k: Option<usize>,
    p: Option<usize>,
    runs_opt: Option<usize>,
    factors_opt: Option<usize>,
    variant: &str,
    model: &str,
    criterion: &str,
    replicates: usize,
    center_points: usize,
    blocks: usize,
    low: f64,
    high: f64,
    randomize: bool,
    seed: u64,
    delta: Option<f64>,
    sigma: Option<f64>,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let k = match r#type {
        "pb" => 0usize, // pb derives factors from --factors
        _ => k.ok_or_else(|| leap_core::LeapError::InvalidInput("--k is required for this design type".into()))?,
    };
    let options = FactorialOptions {
        replicates,
        center_points,
        blocks,
        seed,
        randomize,
        low,
        high,
    };

    let mut runs_json: Vec<serde_json::Value> = Vec::new();
    let mut coded_points: Vec<Vec<f64>> = Vec::new();
    let design_name: String;
    let factors: Vec<serde_json::Value>;
    let mut defining: Option<serde_json::Value> = None;
    let mut extras = serde_json::Map::new();

    match r#type {
        "full" => {
            let table = full_factorial_2k(k, &options)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = table.design_name.clone();
            factors = table.factors.iter().map(design_factor_json).collect();
            for r in &table.runs {
                coded_points.push(r.coded.clone());
                runs_json.push(serde_json::json!({
                    "run_order": r.run_order,
                    "std_order": r.std_order,
                    "block": r.block,
                    "is_center_point": r.is_center_point,
                    "coded": r.coded.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                    "natural": r.natural.iter().map(cell_value_json).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("factorial"));
        }
        "fractional" => {
            let p = p.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "fractional design requires --p".into(),
            ))?;
            let table = fractional_factorial_2kp(k, p, &options)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = table.design_name.clone();
            factors = table.factors.iter().map(design_factor_json).collect();
            let rel = defining_relation(k, p)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            defining = Some(serde_json::json!({
                "resolution": rel.resolution,
                "resolution_label": rel.resolution_label,
                "defining_words": rel.defining_words_text,
            }));
            for r in &table.runs {
                coded_points.push(r.coded.clone());
                runs_json.push(serde_json::json!({
                    "run_order": r.run_order,
                    "std_order": r.std_order,
                    "block": r.block,
                    "is_center_point": r.is_center_point,
                    "coded": r.coded.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                    "natural": r.natural.iter().map(cell_value_json).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("fractional_factorial"));
        }
        "pb" => {
            let n = runs_opt.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "pb design requires --runs (12 or 20)".into(),
            ))?;
            let fac = factors_opt.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "pb design requires --factors".into(),
            ))?;
            let table = plackett_burman(n, fac)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = table.design_name.clone();
            factors = table.factors.iter().map(design_factor_json).collect();
            for r in &table.runs {
                coded_points.push(r.coded.clone());
                runs_json.push(serde_json::json!({
                    "run_order": r.run_order,
                    "std_order": r.std_order,
                    "block": r.block,
                    "is_center_point": r.is_center_point,
                    "coded": r.coded.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                    "natural": r.natural.iter().map(cell_value_json).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("plackett_burman"));
        }
        "ccd" => {
            let kind = match variant {
                "rotatable" => CcdType::Rotatable,
                "face-centered" => CcdType::FaceCentered,
                "inscribed" => CcdType::Inscribed,
                _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown ccd variant {variant:?}"))),
            };
            let ccd = central_composite_design(k, kind, center_points, seed)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = format!("CCD k={k} ({})", variant);
            factors = (0..k)
                .map(|j| serde_json::json!({"name": format!("X{}", j + 1), "factor_type": {"type": "continuous", "low": num(-1.0), "high": num(1.0)}}))
                .collect();
            for (i, r) in ccd.points.iter().enumerate() {
                coded_points.push(r.clone());
                runs_json.push(serde_json::json!({
                    "run_order": i + 1,
                    "std_order": i + 1,
                    "block": 0,
                    "is_center_point": r.iter().all(|&v| v == 0.0),
                    "coded": r.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("central_composite"));
            extras.insert("alpha".into(), num(ccd.alpha));
        }
        "bb" => {
            let points = box_behnken_design(k, center_points, seed)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = format!("Box-Behnken k={k}");
            factors = (0..k)
                .map(|j| serde_json::json!({"name": format!("X{}", j + 1), "factor_type": {"type": "continuous", "low": num(-1.0), "high": num(1.0)}}))
                .collect();
            for (i, r) in points.iter().enumerate() {
                coded_points.push(r.clone());
                runs_json.push(serde_json::json!({
                    "run_order": i + 1,
                    "std_order": i + 1,
                    "block": 0,
                    "is_center_point": r.iter().all(|&v| v == 0.0),
                    "coded": r.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("box_behnken"));
        }
        "optimal" => {
            let n = runs_opt.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "optimal design requires --runs".into(),
            ))?;
            let model_order = match model {
                "main" => ModelOrder::MainEffects,
                "main-two-factor" => ModelOrder::MainAndTwoFactor,
                "quadratic" => ModelOrder::Quadratic,
                _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown model {model:?}"))),
            };
            let crit = match criterion {
                "d" => Criterion::D,
                "i" => Criterion::I,
                _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown criterion {criterion:?}"))),
            };
            let spec = DesignSpec { n_starts: 4, max_iterations: 100, ..DesignSpec::new(k, n, model_order, crit) };
            let design = generate_optimal_design(&spec, &CancelToken::new())
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            design_name = format!("{model} {criterion}-optimal k={k} N={n}");
            factors = (0..k)
                .map(|j| serde_json::json!({"name": format!("X{}", j + 1), "factor_type": {"type": "continuous", "low": num(-1.0), "high": num(1.0)}}))
                .collect();
            for (i, r) in design.points.iter().enumerate() {
                coded_points.push(r.clone());
                runs_json.push(serde_json::json!({
                    "run_order": i + 1,
                    "coded": r.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                }));
            }
            extras.insert("title".into(), serde_json::json!("optimal"));
            extras.insert("criterion".into(), serde_json::json!(if crit == Criterion::D { "d" } else { "i" }));
            extras.insert("model".into(), serde_json::json!(model));
            extras.insert("objective".into(), num(design.objective));
            extras.insert("column_names".into(), serde_json::json!(design.column_names));
            extras.insert("iterations".into(), serde_json::json!(design.iterations));
            extras.insert("n_starts_completed".into(), serde_json::json!(design.n_starts_completed));
            let mut diagnostics = serde_json::Value::Null;
            if let (Some(d), Some(s)) = (delta, sigma) {
                let diag_in = DoeDiagnosticsInput {
                    points: &design.points,
                    model: model_order,
                    delta: d,
                    sigma: s,
                    alpha: 0.05,
                    reference: None,
                };
                let d_out = design_diagnostics(&diag_in)
                    .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                diagnostics = serde_json::json!({
                    "n_used": d_out.n_used,
                    "p": d_out.p,
                    "det_root": num(d_out.det_root),
                    "d_efficiency": opt_num_f64(d_out.d_efficiency),
                    "avg_prediction_variance": num(d_out.avg_prediction_variance),
                    "max_prediction_variance": num(d_out.max_prediction_variance),
                    "g_efficiency": opt_num_f64(d_out.g_efficiency),
                    "vif": d_out.vif.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                    "correlation": d_out.correlation.iter().map(|r| r.iter().map(|&v| num(v)).collect::<Vec<_>>()).collect::<Vec<_>>(),
                    "power": num(d_out.power),
                    "column_names": d_out.column_names,
                });
            }
            extras.insert("diagnostics".into(), diagnostics);
        }
        other => return Err(leap_core::LeapError::InvalidInput(format!("unknown doe type {other:?}"))),
    }

    let mut out = serde_json::json!({
        "design_name": design_name,
        "kind": r#type,
        "seed": seed,
        "factors": factors,
        "runs": runs_json,
        "n_runs": coded_points.len(),
    });
    if let Some(rel) = defining { out["defining_relation"] = rel; }
    let obj = out.as_object_mut().unwrap();
    for (key, val) in extras {
        obj.insert(key, val);
    }

    if let Some(svg_path) = svg {
        if k >= 2 {
            let xs: Vec<f64> = coded_points.iter().map(|r| r[0]).collect();
            let ys: Vec<f64> = coded_points.iter().map(|r| r[1]).collect();
            let ids: Vec<u64> = (0..xs.len() as u64).collect();
            write_scatter_svg(svg_path, "X1", "X2", &xs, &ys, &ids)?;
        } else if !coded_points.is_empty() {
            let xs: Vec<f64> = coded_points.iter().map(|r| r[0]).collect();
            let ids: Vec<u64> = (0..xs.len() as u64).collect();
            write_histogram_svg(svg_path, "X1", &xs, &ids, 10)?;
        }
    }
    Ok(json_output(&out, false))
}

fn opt_num_f64(x: Option<f64>) -> serde_json::Value {
    match x {
        Some(v) if v.is_finite() => serde_json::json!(v),
        _ => serde_json::Value::Null,
    }
}

fn cmd_doe_fit(
    file: &Path,
    y_col: &str,
    x_cols: &[String],
    center: Option<&[f64]>,
    step: Option<&[f64]>,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    if x_cols.is_empty() {
        return Err(leap_core::LeapError::InvalidInput("--x requires at least one predictor column".into()));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, std::iter::once(y_col).chain(x_cols.iter().map(|s| s.as_str())).collect::<Vec<_>>().as_slice())?;

    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let y_values = required_numeric(&data, &outcome, y_col)?;
    let mut x_values: Vec<Vec<Option<f64>>> = Vec::with_capacity(x_cols.len());
    for name in x_cols {
        x_values.push(required_numeric(&data, &outcome, name)?);
    }

    let k = x_cols.len();
    if let Some(c) = center {
        if c.len() != k {
            return Err(leap_core::LeapError::InvalidInput("center must have one value per --x column".into()));
        }
    }
    if let Some(s) = step {
        if s.len() != k {
            return Err(leap_core::LeapError::InvalidInput("step must have one value per --x column".into()));
        }
    }
    if center.is_some() != step.is_some() {
        return Err(leap_core::LeapError::InvalidInput("--center and --step must be provided together".into()));
    }

    let mut x_rows: Vec<Vec<f64>> = Vec::new();
    let mut y_vals: Vec<f64> = Vec::new();
    let mut ids_kept: Vec<u64> = Vec::new();
    for i in 0..row_ids.len() {
        let row_ok = x_values.iter().all(|c| c[i].is_some_and(|v| v.is_finite()))
            && y_values[i].is_some_and(|v| v.is_finite());
        if !row_ok {
            continue;
        }
        let row: Vec<f64> = x_values.iter().map(|c| c[i].unwrap()).collect();
        x_rows.push(row);
        y_vals.push(y_values[i].unwrap());
        ids_kept.push(row_ids[i]);
    }
    if x_rows.is_empty() {
        return Err(leap_core::LeapError::InsufficientData("no eligible rows for RSM fit".into()));
    }

    let spec = QuadraticSpec {
        x: &x_rows,
        y: &y_vals,
        center,
        step,
    };
    let fit = fit_rsm_quadratic(&spec)
        .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;

    let canonical = canonical_analysis(&fit.coefficients, k)
        .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;

    let classification_name = match canonical.classification {
        leap_stats::doe_rsm::Classification::Maximum => "maximum",
        leap_stats::doe_rsm::Classification::Minimum => "minimum",
        leap_stats::doe_rsm::Classification::SaddlePoint => "saddle_point",
        leap_stats::doe_rsm::Classification::Ridge => "ridge",
    };

    let coefficients: Vec<serde_json::Value> = fit
        .term_names
        .iter()
        .zip(fit.coefficients.iter())
        .map(|(n, &c)| serde_json::json!({"name": n, "estimate": num(c)}))
        .collect();

    let anova = &fit.anova;
    let anova_json = serde_json::json!({
        "ss_regression": num(anova.ss_regression),
        "df_regression": anova.df_regression,
        "ms_regression": num(anova.ms_regression),
        "f_stat": num(anova.f_stat),
        "p_value": num(anova.p_value),
        "ss_residual": num(anova.ss_residual),
        "df_residual": anova.df_residual,
        "ms_residual": num(anova.ms_residual),
        "ss_total": num(anova.ss_total),
        "df_total": anova.df_total,
        "r_squared": num(anova.r_squared),
        "adjusted_r_squared": num(anova.adjusted_r_squared),
    });

    let lack_of_fit = fit.lack_of_fit.as_ref().map(|l| serde_json::json!({
        "ss_lof": num(l.ss_lof),
        "df_lof": l.df_lof,
        "ms_lof": num(l.ms_lof),
        "ss_pure_error": num(l.ss_pure_error),
        "df_pure_error": l.df_pure_error,
        "ms_pure_error": num(l.ms_pure_error),
        "f_stat": num(l.f_stat),
        "p_value": num(l.p_value),
    })).unwrap_or(serde_json::Value::Null);

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "n_used": fit.n_used,
        "p_params": fit.p_params,
        "residual_sd": num(fit.residual_sd),
        "coefficients": coefficients,
        "anova": anova_json,
        "lack_of_fit": lack_of_fit,
        "canonical": {
            "stationary_point": canonical.stationary_point.iter().map(|&v| num(v)).collect::<Vec<_>>(),
            "eigenvalues": canonical.eigenvalues.iter().map(|&v| num(v)).collect::<Vec<_>>(),
            "classification": classification_name,
            "f_stationary": num(canonical.f_stationary),
        },
        "predicted_coded": fit.predicted_coded.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "predicted_natural": fit.predicted_natural.as_ref().map(|v| v.iter().map(|&x| num(x)).collect::<Vec<_>>()),
    });

    if let Some(svg_path) = svg {
        let xs: Vec<f64> = x_rows.iter().map(|r| r[0]).collect();
        write_scatter_svg(svg_path, "x1", "y", &xs, &y_vals, &ids_kept)?;
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: spc
// ---------------------------------------------------------------------------

fn cmd_spc(
    file: &Path,
    mode: &str,
    column: Option<&str>,
    subgroup_size: Option<usize>,
    span: usize,
    counts_col: Option<&str>,
    ns_col: Option<&str>,
    exposures_col: Option<&str>,
    nelson: bool,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let mut out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": mode,
    });

    // Helper to parse a u64 counts/exposure column.
    let parse_u64_column = |name: &str| -> Result<Vec<u64>, leap_core::LeapError> {
        let cells = column_cells(&data, name).ok_or_else(|| leap_core::LeapError::InvalidInput(
            format!("unknown column {name:?}"),
        ))?;
        let mut vals = Vec::with_capacity(cells.cells.len());
        for (i, cell) in cells.cells.iter().enumerate() {
            let t = cell.trim();
            if t.is_empty() {
                return Err(leap_core::LeapError::InvalidInput(format!("missing value in {name:?} at row {i}")));
            }
            let v: u64 = t.parse().map_err(|e| leap_core::LeapError::InvalidInput(
                format!("invalid u64 at row {i} in {name:?}: {e}"),
            ))?;
            vals.push(v);
        }
        Ok(vals)
    };

    // point-series for Nelson rules: (series, center, sigma, series_label)
    let series: Option<(Vec<f64>, f64, f64, String)>;

    match mode {
        "xbar-r" | "xbar-s" => {
            let column = column.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "xbar-r/xbar-s requires --column".into(),
            ))?;
            let n = subgroup_size.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "xbar-r/xbar-s requires --subgroup-size".into(),
            ))?;
            required_columns(&outcome, &[column])?;
            let values = required_numeric(&data, &outcome, column)?;
            let mut eligible: Vec<f64> = Vec::new();
            for v in values.iter().flatten() {
                if v.is_finite() { eligible.push(*v); }
            }
            if eligible.len() % n != 0 {
                return Err(leap_core::LeapError::InsufficientData(format!(
                    "need a multiple of {} finite values (subgroup size {}), got {}", n, n, eligible.len()
                )));
            }
            let subgroups: Vec<Vec<f64>> = eligible.chunks(n).map(|c| c.to_vec()).collect();
            if mode == "xbar-r" {
                let chart = xbar_r_chart(&subgroups)
                    .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                out["xbar_center"] = num(chart.xbar_center);
                out["xbar_ucl"] = num(chart.xbar_ucl);
                out["xbar_lcl"] = num(chart.xbar_lcl);
                out["r_center"] = num(chart.r_center);
                out["r_ucl"] = num(chart.r_ucl);
                out["r_lcl"] = num(chart.r_lcl);
                out["mean_range"] = num(chart.mean_range);
                out["sigma_hat"] = num(chart.sigma_hat);
                out["subgroup_means"] = serde_json::json!(chart.subgroup_means.iter().map(|&v| num(v)).collect::<Vec<_>>());
                out["subgroup_ranges"] = serde_json::json!(chart.subgroup_ranges.iter().map(|&v| num(v)).collect::<Vec<_>>());
                series = Some((chart.subgroup_means.clone(), chart.xbar_center, (chart.xbar_ucl - chart.xbar_lcl) / 6.0, "subgroup_mean".into()));
            } else {
                let chart = xbar_s_chart(&subgroups)
                    .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                out["xbar_center"] = num(chart.xbar_center);
                out["xbar_ucl"] = num(chart.xbar_ucl);
                out["xbar_lcl"] = num(chart.xbar_lcl);
                out["s_center"] = num(chart.s_center);
                out["s_ucl"] = num(chart.s_ucl);
                out["s_lcl"] = num(chart.s_lcl);
                out["mean_sd"] = num(chart.mean_sd);
                out["sigma_hat"] = num(chart.sigma_hat);
                out["subgroup_means"] = serde_json::json!(chart.subgroup_means.iter().map(|&v| num(v)).collect::<Vec<_>>());
                out["subgroup_sds"] = serde_json::json!(chart.subgroup_sds.iter().map(|&v| num(v)).collect::<Vec<_>>());
                series = Some((chart.subgroup_means.clone(), chart.xbar_center, (chart.xbar_ucl - chart.xbar_lcl) / 6.0, "subgroup_mean".into()));
            }
        }
        "i-mr" => {
            let column = column.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "i-mr requires --column".into(),
            ))?;
            required_columns(&outcome, &[column])?;
            let values = required_numeric(&data, &outcome, column)?;
            let mut eligible: Vec<f64> = Vec::new();
            let mut ids_eligible: Vec<u64> = Vec::new();
            for (i, v) in values.iter().enumerate() {
                if let Some(v) = v {
                    if v.is_finite() {
                        eligible.push(*v);
                        ids_eligible.push(row_ids[i]);
                    }
                }
            }
            let chart = i_mr_chart(&eligible, span)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            out["i_center"] = num(chart.i_center);
            out["i_ucl"] = num(chart.i_ucl);
            out["i_lcl"] = num(chart.i_lcl);
            out["mr_center"] = num(chart.mr_center);
            out["mr_ucl"] = num(chart.mr_ucl);
            out["mr_lcl"] = num(chart.mr_lcl);
            out["sigma_hat"] = num(chart.sigma_hat);
            out["span"] = serde_json::json!(chart.span);
            out["moving_ranges"] = serde_json::json!(chart.moving_ranges.iter().map(|&v| num(v)).collect::<Vec<_>>());
            out["individuals"] = serde_json::json!(eligible.iter().map(|&v| num(v)).collect::<Vec<_>>());
            let _ = ids_eligible;
            series = Some((eligible.clone(), chart.i_center, (chart.i_ucl - chart.i_lcl) / 6.0, "individual".into()));
        }
        "p" | "np" => {
            let counts_col = counts_col.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "p/np requires --counts and --ns".into(),
            ))?;
            let ns_col = ns_col.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "p/np requires --counts and --ns".into(),
            ))?;
            required_columns(&outcome, &[counts_col, ns_col])?;
            let counts = parse_u64_column(counts_col)?;
            let ns = parse_u64_column(ns_col)?;
            if mode == "p" {
                let chart = p_chart(&counts, &ns)
                    .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                out["pbar"] = num(chart.pbar);
                out["proportions"] = serde_json::json!(chart.proportions.iter().map(|&v| num(v)).collect::<Vec<_>>());
                out["limits"] = serde_json::json!(chart.limits.iter().map(|l| serde_json::json!({
                    "center": num(l.center), "ucl": num(l.ucl), "lcl": num(l.lcl)
                })).collect::<Vec<_>>());
                let sigma = chart.limits.iter().map(|l| (l.ucl - l.lcl) / 6.0).sum::<f64>() / chart.limits.len() as f64;
                series = Some((chart.proportions.clone(), chart.pbar, sigma, "proportion".into()));
            } else {
                let chart = np_chart(&counts, &ns)
                    .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                out["pbar"] = num(chart.pbar);
                out["values"] = serde_json::json!(chart.values.iter().map(|&v| num(v)).collect::<Vec<_>>());
                out["limits"] = serde_json::json!(chart.limits.iter().map(|l| serde_json::json!({
                    "center": num(l.center), "ucl": num(l.ucl), "lcl": num(l.lcl)
                })).collect::<Vec<_>>());
                let sigma = chart.limits.iter().map(|l| (l.ucl - l.lcl) / 6.0).sum::<f64>() / chart.limits.len() as f64;
                series = Some((chart.values.clone(), chart.pbar, sigma, "np".into()));
            }
        }
        "c" => {
            let counts_col = counts_col.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "c chart requires --counts".into(),
            ))?;
            required_columns(&outcome, &[counts_col])?;
            let counts = parse_u64_column(counts_col)?;
            let chart = c_chart(&counts)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            out["center"] = num(chart.center);
            out["ucl"] = num(chart.ucl);
            out["lcl"] = num(chart.lcl);
            out["sigma"] = num(chart.sigma);
            out["counts"] = serde_json::json!(counts);
            let series_vals: Vec<f64> = counts.iter().map(|&c| c as f64).collect();
            series = Some((series_vals, chart.center, chart.sigma, "count".into()));
        }
        "u" => {
            let counts_col = counts_col.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "u chart requires --counts and --exposures".into(),
            ))?;
            let exposures_col = exposures_col.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "u chart requires --counts and --exposures".into(),
            ))?;
            required_columns(&outcome, &[counts_col, exposures_col])?;
            let counts = parse_u64_column(counts_col)?;
            let exposures = parse_u64_column(exposures_col)?;
            let chart = u_chart(&counts, &exposures)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            out["center"] = num(chart.center);
            out["limits"] = serde_json::json!(chart.limits.iter().map(|l| serde_json::json!({
                "center": num(l.center), "ucl": num(l.ucl), "lcl": num(l.lcl)
            })).collect::<Vec<_>>());
            out["rates"] = serde_json::json!(counts.iter().zip(exposures.iter()).map(|(&c, &e)| num(c as f64 / e as f64)).collect::<Vec<_>>());
            let rates: Vec<f64> = counts.iter().zip(exposures.iter()).map(|(&c, &e)| c as f64 / e as f64).collect();
            let sigma = chart.limits.iter().map(|l| (l.ucl - l.lcl) / 6.0).sum::<f64>() / chart.limits.len() as f64;
            series = Some((rates, chart.center, sigma, "rate".into()));
        }
        other => return Err(leap_core::LeapError::InvalidInput(format!("unknown spc mode {other:?}"))),
    }

    if nelson {
        if let Some((series_vals, center, sigma, label)) = series.as_ref() {
            if *sigma > 0.0 {
                let violations = check_nelson_rules(series_vals, *center, *sigma);
                out["nelson_rules"] = serde_json::json!({
                    "series": label,
                    "center": num(*center),
                    "sigma": num(*sigma),
                    "violations": violations.iter().map(|v| serde_json::json!({
                        "rule": v.rule,
                        "indices": v.indices,
                    })).collect::<Vec<_>>(),
                });
            } else {
                out["nelson_rules"] = serde_json::json!({"series": label, "violations": [], "warning": "sigma is zero; Nelson rules not evaluated"});
            }
        }
    }

    if let Some(svg_path) = svg {
        if let Some((vals, _, _, label)) = series.as_ref() {
            let xs: Vec<f64> = (0..vals.len()).map(|i| i as f64).collect();
            let ids: Vec<u64> = (0..vals.len() as u64).collect();
            write_line_svg(svg_path, "index", label, &xs, vals, &ids)?;
        } else {
            return Err(leap_core::LeapError::InvalidInput("no series to plot for --svg".into()));
        }
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: capability
// ---------------------------------------------------------------------------

fn cmd_capability(
    file: &Path,
    column: &str,
    mode: &str,
    lsl: Option<f64>,
    usl: Option<f64>,
    target: Option<f64>,
    subgroup_size: Option<usize>,
    method: &str,
    model: &str,
    ppm: bool,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;

    let spec = SpecLimits::new(lsl, usl)
        .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;

    let values = required_numeric(&data, &outcome, column)?;
    let mut eligible: Vec<f64> = Vec::new();
    let mut eligible_ids: Vec<u64> = Vec::new();
    for (i, v) in values.iter().enumerate() {
        if let Some(v) = v {
            if v.is_finite() {
                eligible.push(*v);
                eligible_ids.push(row_ids[i]);
            }
        }
    }

    let mut out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "column": column,
        "mode": mode,
        "lsl": opt_num(lsl),
        "usl": opt_num(usl),
        "n": eligible.len(),
    });

    let mut overall_mean: Option<f64> = None;
    let mut overall_sigma: Option<f64> = None;

    match mode {
        "overall" => {
            if eligible.len() < 2 {
                return Err(leap_core::LeapError::InsufficientData("need >= 2 data points for Pp/Ppk".into()));
            }
            let result = overall_capability(&eligible, &spec, target)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            overall_mean = Some(result.mean);
            overall_sigma = Some(result.sigma);
            out["mean"] = num(result.mean);
            out["sigma"] = num(result.sigma);
            out["pp"] = opt_num(result.pp);
            out["ppu"] = opt_num(result.ppu);
            out["ppl"] = opt_num(result.ppl);
            out["ppk"] = opt_num(result.ppk);
            out["ppm_index"] = opt_num(result.ppm);
            out["pp_exact_ci"] = result.pp_exact_ci.map(|(lo, hi)| serde_json::json!([num(lo), num(hi)])).unwrap_or(serde_json::Value::Null);
            out["ppk_approx_ci"] = result.ppk_approx_ci.map(|(lo, hi)| serde_json::json!([num(lo), num(hi)])).unwrap_or(serde_json::Value::Null);
        }
        "within" => {
            let n = subgroup_size.ok_or_else(|| leap_core::LeapError::InvalidInput(
                "within mode requires --subgroup-size".into(),
            ))?;
            if eligible.len() % n != 0 {
                return Err(leap_core::LeapError::InsufficientData(format!(
                    "need a multiple of {} finite values, got {}", n, eligible.len()
                )));
            }
            let subgroups: Vec<Vec<f64>> = eligible.chunks(n).map(|c| c.to_vec()).collect();
            let sig_method = match method {
                "range" => SigmaMethod::Range,
                "stddev" => SigmaMethod::StdDev,
                "moving-range" => SigmaMethod::MovingRange,
                _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown method {method:?}"))),
            };
            let result = within_subgroup_capability(&subgroups, sig_method, &spec, target)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            overall_mean = Some(result.mean);
            overall_sigma = Some(result.sigma);
            out["method"] = serde_json::json!(method);
            out["mean"] = num(result.mean);
            out["sigma"] = num(result.sigma);
            out["cp"] = opt_num(result.cp);
            out["cpu"] = opt_num(result.cpu);
            out["cpl"] = opt_num(result.cpl);
            out["cpk"] = opt_num(result.cpk);
            out["cpm"] = opt_num(result.cpm);
            out["cp_exact_ci"] = result.cp_exact_ci.map(|(lo, hi)| serde_json::json!([num(lo), num(hi)])).unwrap_or(serde_json::Value::Null);
            out["cpk_approx_ci"] = result.cpk_approx_ci.map(|(lo, hi)| serde_json::json!([num(lo), num(hi)])).unwrap_or(serde_json::Value::Null);
        }
        "non-normal" => {
            let non_normal_model = match model {
                "empirical" => NonNormalModel::Empirical,
                "weibull" => NonNormalModel::Weibull,
                "lognormal" => NonNormalModel::Lognormal,
                _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown model {model:?}"))),
            };
            let result = non_normal_capability(&eligible, &spec, non_normal_model)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            out["model"] = serde_json::json!(model);
            out["q00135"] = num(result.q00135);
            out["q50"] = num(result.q50);
            out["q99865"] = num(result.q99865);
            out["upu"] = opt_num(result.upu);
            out["ppl"] = opt_num(result.ppl);
            out["ppk"] = opt_num(result.ppk);
        }
        other => return Err(leap_core::LeapError::InvalidInput(format!("unknown capability mode {other:?}"))),
    }

    if ppm {
        let (m, s) = if let (Some(m), Some(s)) = (overall_mean, overall_sigma) {
            (m, s)
        } else {
            let mean = eligible.iter().sum::<f64>() / eligible.len() as f64;
            let var = eligible.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / (eligible.len() - 1).max(1) as f64;
            (mean, var.sqrt())
        };
        let est = ppm_estimate(&eligible, m, s, &spec)
            .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
        out["ppm_estimate"] = serde_json::json!({
            "expected_below": opt_num(est.expected_below),
            "expected_above": opt_num(est.expected_above),
            "expected_total": opt_num(est.expected_total),
            "observed_below": opt_num(est.observed_below),
            "observed_above": opt_num(est.observed_above),
            "observed_total": opt_num(est.observed_total),
        });
    }

    if let Some(svg_path) = svg {
        write_histogram_svg(svg_path, column, &eligible, &eligible_ids, 20)?;
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: gage-rr
// ---------------------------------------------------------------------------

fn cmd_gage_rr(
    file: &Path,
    mode: &str,
    part_col: &str,
    operator_col: &str,
    value_col: &str,
    tolerance: Option<&Vec<f64>>,
    alpha_pool: f64,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[part_col, operator_col, value_col])?;
    let data = read_csv(&outcome)?;

    let value_cells = required_numeric(&data, &outcome, value_col)?;
    let part_cells = column_cells(&data, part_col).unwrap();
    let op_cells = column_cells(&data, operator_col).unwrap();

    // Tolerance pair.
    if let Some(tol) = tolerance {
        if tol.len() != 2 || tol[0] <= tol[1] {
            return Err(leap_core::LeapError::InvalidInput("tolerance must be USL,LSL with USL > LSL".into()));
        }
    }

    // Collect rows: skip missing values.
    struct Row { part: String, op: String, value: f64 }
    let mut rows: Vec<Row> = Vec::new();
    for i in 0..data.rows.len() {
        let Some(v) = value_cells[i] else { continue };
        if !v.is_finite() { continue; }
        let p = part_cells.cells[i].trim().to_string();
        let o = op_cells.cells[i].trim().to_string();
        if p.is_empty() || o.is_empty() { continue; }
        rows.push(Row { part: p, op: o, value: v });
    }

    let options = GageRrOptions {
        alpha_pool,
        tolerance: tolerance.map(|t| (t[0], t[1])),
    };

    let mut eligible_values: Vec<f64> = Vec::new();

    let (result, parts_order, operators_order) = match mode {
        "crossed" => {
            let mut parts_set: Vec<String> = Vec::new();
            let mut ops_set: Vec<String> = Vec::new();
            for r in &rows {
                if !parts_set.contains(&r.part) { parts_set.push(r.part.clone()); }
                if !ops_set.contains(&r.op) { ops_set.push(r.op.clone()); }
            }
            parts_set.sort();
            ops_set.sort();
            if parts_set.len() < 2 || ops_set.len() < 2 {
                return Err(leap_core::LeapError::InsufficientData(
                    "crossed Gage R&R requires >= 2 parts and >= 2 operators".into(),
                ));
            }
            let mut grid: Vec<Vec<Vec<f64>>> = parts_set.iter().map(|_| ops_set.iter().map(|_| Vec::new()).collect()).collect();
            for r in &rows {
                let pi = parts_set.iter().position(|p| p == &r.part).unwrap();
                let oi = ops_set.iter().position(|o| o == &r.op).unwrap();
                grid[pi][oi].push(r.value);
            }
            // Check rectangular and equal replicates.
            for (pi, p) in grid.iter().enumerate() {
                for (oi, cell) in p.iter().enumerate() {
                    if cell.is_empty() {
                        return Err(leap_core::LeapError::InsufficientData(format!(
                            "crossed Gage R&R: missing cell part={} op={}",
                            parts_set[pi], ops_set[oi]
                        )));
                    }
                }
            }
            let n = grid[0][0].len();
            for p in &grid {
                for cell in p {
                    if cell.len() != n {
                        return Err(leap_core::LeapError::InsufficientData(
                            "crossed Gage R&R requires equal replicate counts per cell".into(),
                        ));
                    }
                }
            }
            let result = crossed_gage_rr(&grid, &options)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            for p in &grid {
                for cell in p {
                    for &v in cell {
                        eligible_values.push(v);
                    }
                }
            }
            (result, parts_set, ops_set)
        }
        "nested" => {
            let mut ops_set: Vec<String> = Vec::new();
            for r in &rows {
                if !ops_set.contains(&r.op) { ops_set.push(r.op.clone()); }
            }
            ops_set.sort();
            let mut grid: Vec<Vec<Vec<f64>>> = ops_set.iter().map(|_| Vec::new()).collect();
            for (oi, op) in ops_set.iter().enumerate() {
                let mut parts_in_op: Vec<String> = Vec::new();
                for r in rows.iter().filter(|r| &r.op == op) {
                    if !parts_in_op.contains(&r.part) { parts_in_op.push(r.part.clone()); }
                }
                parts_in_op.sort();
                for part in &parts_in_op {
                    let cell: Vec<f64> = rows.iter()
                        .filter(|r| &r.op == op && &r.part == part)
                        .map(|r| r.value)
                        .collect();
                    grid[oi].push(cell);
                }
            }
            if ops_set.len() < 2 {
                return Err(leap_core::LeapError::InsufficientData("nested Gage R&R requires >= 2 operators".into()));
            }
            let first_parts = grid[0].len();
            if first_parts < 2 {
                return Err(leap_core::LeapError::InsufficientData("nested Gage R&R requires >= 2 parts per operator".into()));
            }
            for (oi, op) in grid.iter().enumerate() {
                if op.len() != first_parts {
                    return Err(leap_core::LeapError::InsufficientData(format!(
                        "nested Gage R&R: operator {:?} has {} parts, expected {first_parts}", ops_set[oi], op.len()
                    )));
                }
            }
            let n = grid[0][0].len();
            for op in &grid {
                for cell in op {
                    if cell.len() != n {
                        return Err(leap_core::LeapError::InsufficientData(
                            "nested Gage R&R requires equal replicate counts per cell".into(),
                        ));
                    }
                }
            }
            let result = nested_gage_rr(&grid, &options)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            for op in &grid {
                for cell in op {
                    for &v in cell {
                        eligible_values.push(v);
                    }
                }
            }
            let parts_order: Vec<String> = grid.first().map(|op| op.iter().map(|_| "part".to_string()).collect()).unwrap_or_default();
            (result, parts_order, ops_set)
        }
        other => return Err(leap_core::LeapError::InvalidInput(format!("unknown gage-rr mode {other:?}"))),
    };

    for r in &rows {
        let _ = r;
    }
    for (i, r) in rows.iter().enumerate() {
        let _ = (i, r);
    }
    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": if mode == "crossed" { "crossed" } else { "nested" },
        "crossed": result.crossed,
        "n_parts": result.n_parts,
        "n_operators": result.n_operators,
        "n_replicates": result.n_replicates,
        "parts": parts_order,
        "operators": operators_order,
        "pooled_interaction": result.pooled_interaction,
        "interaction_p_value": opt_num(result.interaction_p_value),
        "sigma_grr": num(result.sigma_grr),
        "sigma_part": num(result.sigma_part),
        "sigma_tv": num(result.sigma_tv),
        "ndc": num(result.ndc),
        "anova": result.anova.iter().map(|r| serde_json::json!({
            "source": r.source,
            "df": r.df,
            "ss": num(r.ss),
            "ms": num(r.ms),
            "f": opt_num(r.f),
            "p_value": opt_num(r.p_value),
        })).collect::<Vec<_>>(),
        "rows": result.rows.iter().map(|r| serde_json::json!({
            "source": r.source.label(),
            "source_key": match r.source {
                leap_stats::gage_rr::VarianceSource::Repeatability => "repeatability",
                leap_stats::gage_rr::VarianceSource::Reproducibility => "reproducibility",
                leap_stats::gage_rr::VarianceSource::Operator => "operator",
                leap_stats::gage_rr::VarianceSource::Interaction => "interaction",
                leap_stats::gage_rr::VarianceSource::TotalGageRr => "total_gage_rr",
                leap_stats::gage_rr::VarianceSource::PartToPart => "part_to_part",
                leap_stats::gage_rr::VarianceSource::TotalVariation => "total_variation",
            },
            "variance": num(r.variance),
            "sd": num(r.sd),
            "study_var": num(r.study_var),
            "pct_contribution": num(r.pct_contribution),
            "pct_study_var": num(r.pct_study_var),
            "pct_tolerance": opt_num(r.pct_tolerance),
        })).collect::<Vec<_>>(),
    });

    if let Some(svg_path) = svg {
        let ids: Vec<u64> = (0..eligible_values.len() as u64).collect();
        write_histogram_svg(svg_path, value_col, &eligible_values, &ids, 20)?;
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: survival
// ---------------------------------------------------------------------------

fn cmd_survival(
    file: &Path,
    time_col: &str,
    event_col: &str,
    group_col: Option<&str>,
    test: &str,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[time_col, event_col])?;
    if let Some(g) = group_col {
        required_columns(&outcome, &[g])?;
    }
    let data = read_csv(&outcome)?;

    let times = required_numeric(&data, &outcome, time_col)?;
    let (idx, events, _keep) = event_rows(&data, event_col)?;

    let group_cells = group_col.map(|g| column_cells(&data, g).unwrap());

    let mut obs: Vec<CensoredObs> = Vec::new();
    for (i, &row_idx) in idx.iter().enumerate() {
        let t = times[row_idx];
        let Some(t) = t else { continue };
        if !t.is_finite() { continue; }
        let event = events[i];
        let group = match &group_cells {
            Some(cells) => {
                let g = cells.cells[row_idx].trim().to_string();
                if g.is_empty() {
                    return Err(leap_core::LeapError::InsufficientData(
                        "group column is empty for at least one eligible row".into(),
                    ));
                }
                Some(g)
            }
            None => None,
        };
        obs.push(CensoredObs {
            time: t,
            censor: if event { CensorKind::Uncensored } else { CensorKind::RightCensored },
            weight: 1.0,
            group,
        });
    }

    if (test == "log-rank" || test == "breslow") && group_col.is_none() {
        return Err(leap_core::LeapError::InvalidInput(
            "log-rank/breslow test requires --group".into(),
        ));
    }

    match test {
        "kaplan-meier" => {
            let result = kaplan_meier(&obs)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            let quantile_json = |q: &leap_stats::survival::QuantileTime| {
                serde_json::json!({
                    "time": opt_num(q.time),
                    "lower": opt_num(q.lower),
                    "upper": opt_num(q.upper),
                })
            };
            let out = serde_json::json!({
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "test": "kaplan-meier",
                "n": obs.len(),
                "times": result.times.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "survival": result.survival.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "se": result.se.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "ci_lower": result.ci_lower.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "ci_upper": result.ci_upper.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "at_risk": result.at_risk,
                "events": result.events,
                "censored": result.censored,
                "median": quantile_json(&result.median),
                "q1": quantile_json(&result.q1),
                "q3": quantile_json(&result.q3),
            });
            if let Some(svg_path) = svg {
                let ids: Vec<u64> = (0..result.times.len() as u64).collect();
                write_line_svg(svg_path, "time", "survival", &result.times, &result.survival, &ids)?;
            }
            Ok(json_output(&out, false))
        }
        "nelson-aalen" => {
            let result = nelson_aalen(&obs)
                .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            let out = serde_json::json!({
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "test": "nelson-aalen",
                "n": obs.len(),
                "times": result.times.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "hazard": result.hazard.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "se": result.se.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "at_risk": result.at_risk,
                "events": result.events,
            });
            if let Some(svg_path) = svg {
                let ids: Vec<u64> = (0..result.times.len() as u64).collect();
                write_line_svg(svg_path, "time", "cumulative_hazard", &result.times, &result.hazard, &ids)?;
            }
            Ok(json_output(&out, false))
        }
        "log-rank" | "breslow" => {
            let result = if test == "log-rank" {
                log_rank_test(&obs)
            } else {
                wilcoxon_breslow_test(&obs)
            }
            .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            let out = serde_json::json!({
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "test": test,
                "n": obs.len(),
                "groups": result.groups,
                "observed": result.observed.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "expected": result.expected.iter().map(|&v| num(v)).collect::<Vec<_>>(),
                "covariance": result.covariance.iter().map(|r| r.iter().map(|&v| num(v)).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "df": result.df,
                "chi2": num(result.chi2),
                "p_value": num(result.p_value),
            });
            Ok(json_output(&out, false))
        }
        other => Err(leap_core::LeapError::InvalidInput(format!("unknown survival test {other:?}"))),
    }
}

// ---------------------------------------------------------------------------
// G5: lifetest
// ---------------------------------------------------------------------------

fn cmd_lifetest(
    file: &Path,
    time_col: &str,
    event_col: &str,
    dist: &str,
    ranks: Option<&str>,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[time_col, event_col])?;
    let data = read_csv(&outcome)?;

    let times = required_numeric(&data, &outcome, time_col)?;
    let (idx, events, _keep) = event_rows(&data, event_col)?;

    let mut obs: Vec<CensoredObs> = Vec::new();
    for (i, &row_idx) in idx.iter().enumerate() {
        let Some(t) = times[row_idx] else { continue };
        if !t.is_finite() { continue; }
        let event = events[i];
        obs.push(CensoredObs {
            time: t,
            censor: if event { CensorKind::Uncensored } else { CensorKind::RightCensored },
            weight: 1.0,
            group: None,
        });
    }

    let ranks_vec: Vec<u32> = match ranks {
        Some(spec) => {
            let mut out_v = Vec::new();
            for part in spec.split(',') {
                let part = part.trim();
                if part.is_empty() { continue; }
                let r: u32 = part.parse().map_err(|e| leap_core::LeapError::InvalidInput(
                    format!("invalid B-rank {part:?}: {e}"),
                ))?;
                if !(1..=99).contains(&r) {
                    return Err(leap_core::LeapError::InvalidInput(format!("B-rank must be in 1..=99, got {r}")));
                }
                out_v.push(r);
            }
            if out_v.is_empty() {
                return Err(leap_core::LeapError::InvalidInput("--ranks must contain at least one rank".into()));
            }
            out_v
        }
        None => default_life_ranks(),
    };

    let opts = FitOptions::default();
    let kinds: Vec<LifeDistKind> = match dist {
        "weibull" => vec![LifeDistKind::Weibull],
        "lognormal" => vec![LifeDistKind::Lognormal],
        "exponential" => vec![LifeDistKind::Exponential],
        "all" => vec![LifeDistKind::Weibull, LifeDistKind::Lognormal, LifeDistKind::Exponential],
        _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown dist {dist:?}"))),
    };

    let mut fits = Vec::new();
    for kind in &kinds {
        let fit = fit_mle(*kind, &obs, &opts)
            .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
        let q_result = life_quantiles(*kind, &fit.params, &fit.log_param_covariance, &ranks_vec)
            .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
        let life_quantiles = q_result.iter().map(|q| serde_json::json!({
            "rank": q.rank,
            "probability": num(q.probability),
            "time": num(q.time),
            "ci_lower": num(q.ci_lower),
            "ci_upper": num(q.ci_upper),
        })).collect::<Vec<_>>();

        fits.push(serde_json::json!({
            "kind": match kind {
                LifeDistKind::Weibull => "weibull",
                LifeDistKind::Lognormal => "lognormal",
                LifeDistKind::Exponential => "exponential",
            },
            "params": fit.params.iter().zip(fit.param_names.iter()).map(|(p, n)| serde_json::json!({
                "name": *n,
                "estimate": num(*p),
            })).collect::<Vec<_>>(),
            "param_se": fit.param_se.iter().map(|&v| num(v)).collect::<Vec<_>>(),
            "param_ci": fit.param_ci.iter().map(|(lo, hi)| serde_json::json!([num(*lo), num(*hi)])).collect::<Vec<_>>(),
            "log_likelihood": num(fit.log_likelihood),
            "n_params": fit.n_params,
            "n_obs": fit.n_obs,
            "aic": num(fit.aic),
            "bic": num(fit.bic),
            "converged": fit.converged,
            "solver": fit.solver,
            "iterations": fit.n_iter,
            "life_quantiles": life_quantiles,
        }));
    }

    // Model comparison (all three, if we have all three).
    let all_fits = if dist == "all" {
        life_compare_fits(&obs, &opts).unwrap_or_default()
    } else {
        Vec::new()
    };
    let comparison = if all_fits.len() == 3 {
        let reference = &all_fits[0];
        let mut v = Vec::new();
        for f in all_fits.iter() {
            let delta_aic = f.aic - reference.aic;
            let delta_bic = f.bic - reference.bic;
            v.push(serde_json::json!({
                "kind": match f.kind {
                    LifeDistKind::Weibull => "weibull",
                    LifeDistKind::Lognormal => "lognormal",
                    LifeDistKind::Exponential => "exponential",
                },
                "delta_aic": num(delta_aic),
                "delta_bic": num(delta_bic),
            }));
        }
        serde_json::json!(v)
    } else {
        serde_json::Value::Null
    };

    let best = fits.iter().min_by(|a, b| {
        let ai = a["aic"].as_f64().unwrap_or(f64::INFINITY);
        let bi = b["aic"].as_f64().unwrap_or(f64::INFINITY);
        ai.partial_cmp(&bi).unwrap_or(std::cmp::Ordering::Equal)
    }).cloned();

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "mode": "lifetest",
        "n": obs.len(),
        "dist": dist,
        "ranks": ranks_vec,
        "fits": fits,
        "model_comparison": comparison,
        "best_by_aic": best.and_then(|b| b["kind"].as_str().map(|s| s.to_string())),
    });

    if let Some(svg_path) = svg {
        let lifetimes: Vec<f64> = obs.iter().map(|o| o.time).collect();
        let ids: Vec<u64> = (0..lifetimes.len() as u64).collect();
        write_histogram_svg(svg_path, time_col, &lifetimes, &ids, 20)?;
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: cox
// ---------------------------------------------------------------------------

fn cmd_cox(
    file: &Path,
    time_col: &str,
    event_col: &str,
    x_cols: &[String],
    ties: &str,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    if x_cols.is_empty() {
        return Err(leap_core::LeapError::InvalidInput("--x requires at least one covariate column".into()));
    }
    let outcome = import_file(file)?;
    required_columns(&outcome, std::iter::once(time_col).chain(std::iter::once(event_col)).chain(x_cols.iter().map(|s| s.as_str())).collect::<Vec<_>>().as_slice())?;
    let data = read_csv(&outcome)?;

    let times_raw = required_numeric(&data, &outcome, time_col)?;
    let (idx, events, _keep) = event_rows(&data, event_col)?;

    let mut x_values: Vec<Vec<Option<f64>>> = Vec::with_capacity(x_cols.len());
    for name in x_cols {
        x_values.push(required_numeric(&data, &outcome, name)?);
    }

    let mut time: Vec<f64> = Vec::new();
    let mut event: Vec<bool> = Vec::new();
    let mut x: Vec<Vec<f64>> = Vec::new();
    for (i, &row_idx) in idx.iter().enumerate() {
        let Some(t) = times_raw[row_idx] else { continue };
        if !t.is_finite() { continue; }
        let row_ok = x_values.iter().all(|c| c[row_idx].is_some_and(|v| v.is_finite()));
        if !row_ok { continue; }
        time.push(t);
        event.push(events[i]);
        x.push(x_values.iter().map(|c| c[row_idx].unwrap()).collect());
    }

    let tie_method = match ties {
        "breslow" => TieHandling::Breslow,
        "efron" => TieHandling::Efron,
        _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown ties {ties:?}"))),
    };

    let names: Vec<String> = x_cols.to_vec();
    let spec = CoxPhSpec {
        time: &time,
        event: &event,
        x: &x,
        ties: tie_method,
        x_names: Some(&names),
        max_iter: 100,
        tol: 1e-8,
    };
    let fit = cox_ph(&spec)
        .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;

    let coefficients: Vec<serde_json::Value> = fit.x_names.iter().enumerate().map(|(i, n)| serde_json::json!({
        "name": n,
        "coef": num(fit.coef[i]),
        "std_error": num(fit.std_error[i]),
        "hazard_ratio": num(fit.hazard_ratio[i]),
        "hr_ci_low": num(fit.hr_ci_low[i]),
        "hr_ci_high": num(fit.hr_ci_high[i]),
        "z": num(fit.wald_z[i]),
        "p_value": num(fit.wald_p[i]),
    })).collect();

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "n": time.len(),
        "ties": ties,
        "coefficients": coefficients,
        "log_likelihood": num(fit.log_likelihood),
        "null_log_likelihood": num(fit.null_log_likelihood),
        "likelihood_ratio": num(fit.likelihood_ratio),
        "lr_p_value": num(fit.lr_p_value),
        "concordance": num(fit.concordance),
        "baseline_times": fit.baseline_times.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "baseline_cum_hazard": fit.baseline_cum_hazard.iter().map(|&v| num(v)).collect::<Vec<_>>(),
        "iterations": fit.iterations,
    });

    if let Some(svg_path) = svg {
        if !fit.baseline_times.is_empty() {
            let ids: Vec<u64> = (0..fit.baseline_times.len() as u64).collect();
            write_line_svg(svg_path, "time", "cumulative_hazard", &fit.baseline_times, &fit.baseline_cum_hazard, &ids)?;
        }
    }

    Ok(json_output(&out, false))
}

// ---------------------------------------------------------------------------
// G5: alt
// ---------------------------------------------------------------------------

fn cmd_alt(
    file: &Path,
    lifetime_col: &str,
    event_col: &str,
    model: &str,
    distribution: &str,
    temperature_k: Option<&str>,
    stress: Option<&str>,
    test_condition: f64,
    use_condition: f64,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[lifetime_col, event_col])?;
    if let Some(tk) = temperature_k {
        required_columns(&outcome, &[tk])?;
    }
    if let Some(s) = stress {
        required_columns(&outcome, &[s])?;
    }
    let data = read_csv(&outcome)?;

    let lifetimes_raw = required_numeric(&data, &outcome, lifetime_col)?;
    let (idx, events, _keep) = event_rows(&data, event_col)?;

    let temps: Vec<Option<f64>> = match temperature_k {
        Some(tk) => required_numeric(&data, &outcome, tk)?,
        None => Vec::new(),
    };
    let stresses: Vec<Option<f64>> = match stress {
        Some(s) => required_numeric(&data, &outcome, s)?,
        None => Vec::new(),
    };

    let mut lifetime: Vec<f64> = Vec::new();
    let mut event: Vec<bool> = Vec::new();
    let mut temperature_k_out: Vec<f64> = Vec::new();
    let mut stress_out: Vec<f64> = Vec::new();
    for (i, &row_idx) in idx.iter().enumerate() {
        let Some(t) = lifetimes_raw[row_idx] else { continue };
        if !t.is_finite() || t <= 0.0 { continue; }
        let event_flag = events[i];
        match model {
            "Arrhenius" => {
                let Some(tk) = temps.get(row_idx).copied().flatten() else { continue };
                if !tk.is_finite() || tk <= 0.0 { continue; }
                temperature_k_out.push(tk);
            }
            "InversePowerLaw" => {
                let Some(s) = stresses.get(row_idx).copied().flatten() else { continue };
                if !s.is_finite() || s <= 0.0 { continue; }
                stress_out.push(s);
            }
            _ => unreachable!(),
        }
        lifetime.push(t);
        event.push(event_flag);
    }

    let alt_model = match model {
        "Arrhenius" => AltModel::Arrhenius,
        "InversePowerLaw" => AltModel::InversePowerLaw,
        _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown model {model:?}"))),
    };
    let alt_dist = match distribution {
        "weibull" => AltDistribution::Weibull,
        "lognormal" => AltDistribution::Lognormal,
        _ => return Err(leap_core::LeapError::InvalidInput(format!("unknown distribution {distribution:?}"))),
    };

    if model == "Arrhenius" && temperature_k.is_none() {
        return Err(leap_core::LeapError::InvalidInput("Arrhenius requires --temperature-k".into()));
    }
    if model == "InversePowerLaw" && stress.is_none() {
        return Err(leap_core::LeapError::InvalidInput("InversePowerLaw requires --stress".into()));
    }

    let spec = AltSpec {
        lifetime: &lifetime,
        event: &event,
        model: alt_model,
        distribution: alt_dist,
        temperature_k: if model == "Arrhenius" { Some(&temperature_k_out) } else { None },
        stress: if model == "InversePowerLaw" { Some(&stress_out) } else { None },
        test_condition,
        use_condition,
        max_iter: 100,
        tol: 1e-8,
    };
    let result = fit_alt(&spec)
        .map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;

    let out = serde_json::json!({
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "model": model,
        "distribution": distribution,
        "n": lifetime.len(),
        "b0": num(result.b0),
        "b0_se": num(result.b0_se),
        "b1": num(result.b1),
        "b1_se": num(result.b1_se),
        "shape": num(result.shape),
        "shape_se": num(result.shape_se),
        "activation_energy_ev": opt_num(result.activation_energy_ev),
        "acceleration_power": opt_num(result.acceleration_power),
        "b1_ci_low": num(result.b1_ci_low),
        "b1_ci_high": num(result.b1_ci_high),
        "predicted_scale_at_use": num(result.predicted_scale_at_use),
        "predicted_scale_log_se": num(result.predicted_scale_log_se),
        "b10_at_use": num(result.b10_at_use),
        "b50_at_use": num(result.b50_at_use),
        "acceleration_factor": num(result.acceleration_factor),
        "acceleration_factor_log_se": num(result.acceleration_factor_log_se),
        "log_likelihood": num(result.log_likelihood),
        "iterations": result.iterations,
    });

    if let Some(svg_path) = svg {
        let ids: Vec<u64> = (0..lifetime.len() as u64).collect();
        write_histogram_svg(svg_path, lifetime_col, &lifetime, &ids, 20)?;
    }

    Ok(json_output(&out, false))
}


// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// G7 helpers
// ---------------------------------------------------------------------------

/// Extract the finite numeric values of a column (missing/non-numeric -> skip).
fn finite_numeric_column(data: &CsvData, name: &str) -> Result<Vec<f64>, leap_core::LeapError> {
    let values = numeric_column(data, name)?
        .ok_or_else(|| leap_core::LeapError::InvalidInput(format!("column {name:?} is not numeric (or is empty)")))?;
    let mut out = Vec::with_capacity(values.len());
    for v in &values {
        if let Some(v) = v {
            if v.is_finite() {
                out.push(*v);
            }
        }
    }
    Ok(out)
}

/// Write a line SVG of `(x, y)` points.
fn write_series_svg(out: &Path, points: &[(f64, f64)], title: &str) -> Result<(), leap_core::LeapError> {
    if points.is_empty() {
        return Err(leap_core::LeapError::InvalidInput("no points to plot".into()));
    }
    let plot_points: Vec<PlotPoint> = points
        .iter()
        .enumerate()
        .map(|(i, &(_, y))| PlotPoint { row_id: RowId(i as u64), x: i as f64, y })
        .collect();
    let spec = PlotSpec {
        spec_version: 1,
        kind: PlotKind::Line,
        x_col: "x".to_string(),
        y_col: Some(title.to_string()),
        title: Some(title.to_string()),
        x_label: Some("index".to_string()),
        y_label: Some(title.to_string()),
        selection: None,
        bins: None,
        legend: true,
    };
    let svg = render_svg(&spec, &plot_points, &SvgOptions::default())
        .map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
    write_svg_file(out, &svg).map_err(|e| leap_core::LeapError::Storage(format!("SVG export failed: {e}")))?;
    Ok(())
}

fn map_filter_kind(kind: &str) -> FilterType {
    match kind {
        "lp" => FilterType::Lowpass,
        "hp" => FilterType::Highpass,
        "bp" => FilterType::Bandpass,
        _ => FilterType::Lowpass,
    }
}

fn map_window(window: &str) -> Window {
    match window {
        "rectangular" => Window::Rectangular,
        "hann" => Window::Hann,
        "hamming" => Window::Hamming,
        "blackman-harris" => Window::BlackmanHarris,
        "flat-top" => Window::FlatTop,
        _ => Window::Hann,
    }
}

fn map_hw_model(model: &str) -> HoltWintersModel {
    match model {
        "simple" => HoltWintersModel::Simple,
        "holt" => HoltWintersModel::Holt,
        "triple-additive" => HoltWintersModel::TripleAdditive,
        "triple-multiplicative" => HoltWintersModel::TripleMultiplicative,
        _ => HoltWintersModel::Simple,
    }
}

fn map_adj_model(model: &str) -> AdjModel {
    match model {
        "constant-trend" => AdjModel::ConstantTrend,
        "none" => AdjModel::None,
        _ => AdjModel::Constant,
    }
}

fn json_err(err: impl std::fmt::Display) -> leap_core::LeapError {
    leap_core::LeapError::Numerical(err.to_string())
}

// ---------------------------------------------------------------------------
// G7: mixed
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn cmd_mixed(
    file: &Path,
    y: &str,
    x: &[String],
    group: &str,
    slope: Option<&str>,
    mode: &str,
    selected: Option<&str>,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    if x.is_empty() {
        return Err(leap_core::LeapError::InvalidInput("--x requires at least one predictor column".into()));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    let mut cols_needed: Vec<&str> = vec![y, group];
    cols_needed.extend(x.iter().map(|s| s.as_str()));
    if let Some(s) = slope { cols_needed.push(s); }
    required_columns(&outcome, cols_needed.as_slice())?;

    let data = read_csv(&outcome)?;
    let row_ids = row_ids_u64(&data)?;
    let y_values = required_numeric(&data, &outcome, y)?;
    let mut x_columns: Vec<Vec<Option<f64>>> = Vec::with_capacity(x.len());
    for name in x {
        x_columns.push(required_numeric(&data, &outcome, name)?);
    }
    let slope_values = match slope {
        Some(s) => Some(required_numeric(&data, &outcome, s)?),
        None => None,
    };
    let group_col = column_cells(&data, group)
        .ok_or_else(|| leap_core::LeapError::InvalidInput(format!("unknown column {group:?}")))?;

    let selection = select_ids(selected)?;
    let mask: Option<Vec<bool>> = selection.as_ref().map(|sel| {
        row_ids.iter().map(|&id| sel.contains(RowId(id))).collect()
    });

    // Eligible rows: finite y, all x, non-empty group label.
    let mut eligible: Vec<usize> = Vec::new();
    for i in 0..row_ids.len() {
        if let Some(m) = &mask { if !m[i] { continue; } }
        let g = group_col.cells.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
        if g.is_empty() { continue; }
        let y_ok = y_values[i].is_some_and(|v| v.is_finite());
        let x_ok = x_columns.iter().all(|c| c.get(i).map(|v| v.is_some_and(|v| v.is_finite())).unwrap_or(false));
        if y_ok && x_ok {
            eligible.push(i);
        }
    }
    if eligible.is_empty() {
        return Err(leap_core::LeapError::InsufficientData("no eligible rows for mixed-effects fit".into()));
    }

    // Remap group labels to 0..g-1.
    let mut group_map: BTreeMap<String, usize> = BTreeMap::new();
    for &i in &eligible {
        let g = group_col.cells[i].trim().to_string();
        let next = group_map.len();
        group_map.entry(g).or_insert(next);
    }

    let n = eligible.len();
    let mut y_vec = Vec::with_capacity(n);
    let mut x_vec: Vec<Vec<f64>> = Vec::with_capacity(n);
    let mut groups = Vec::with_capacity(n);
    let mut slopes_vec: Option<Vec<f64>> = slope.map(|_| Vec::with_capacity(n));
    for &i in &eligible {
        y_vec.push(y_values[i].unwrap());
        let mut row = vec![1.0f64]; // intercept
        for c in &x_columns { row.push(c[i].unwrap_or(f64::NAN)); }
        x_vec.push(row);
        groups.push(group_map[group_col.cells[i].trim()]);
        if let Some(sv) = &mut slopes_vec {
            let s = slope_values.as_ref().unwrap()[i].unwrap_or(f64::NAN);
            if !s.is_finite() {
                return Err(leap_core::LeapError::InvalidInput("slope column contains non-finite values".into()));
            }
            sv.push(s);
        }
    }

    let mode = match mode {
        "ml" => EstimationMode::Ml,
        _ => EstimationMode::Reml,
    };
    let spec = MixedSpec {
        y: &y_vec,
        x: &x_vec,
        groups: &groups,
        slopes: slopes_vec.as_deref(),
        mode,
    };
    let fit = fit_mixed(&spec, &CancelToken::new())?;

    if let Some(out) = svg {
        let blup: Vec<(f64, f64)> = fit.blup_intercept.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
        write_series_svg(out, &blup, "BLUP (random intercept)")?;
    }

    let mut beta_rows = Vec::with_capacity(fit.beta_rows.len());
    let names: Vec<String> = std::iter::once("(Intercept)".to_string())
        .chain(x.iter().cloned())
        .collect();
    for (j, row) in fit.beta_rows.iter().enumerate() {
        beta_rows.push(serde_json::json!({
            "name": names.get(j).map(|s| s.as_str()).unwrap_or("(?)"),
            "estimate": num(row.estimate),
            "std_error": opt_num(Some(row.std_error)),
            "t_stat": num(row.t_stat),
            "df": opt_num(Some(row.df)),
            "p_value": opt_num(Some(row.p_value)),
        }));
    }

    let summary = serde_json::json!({
        "mode": "mixed",
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "estimation": if mode == EstimationMode::Ml { "ml" } else { "reml" },
        "n_used": fit.n_used,
        "n_excluded_missing": fit.n_excluded_missing,
        "n_groups": fit.n_groups,
        "p_fixed": fit.p_fixed,
        "beta": fit.beta.iter().map(|v| num(*v)).collect::<Vec<_>>(),
        "beta_rows": beta_rows,
        "sigma_u0_sq": num(fit.sigma_u0_sq),
        "sigma_u1_sq": fit.sigma_u1_sq.map(num),
        "sigma_e_sq": num(fit.sigma_e_sq),
        "theta": fit.theta.iter().map(|v| num(*v)).collect::<Vec<_>>(),
        "icc": num(fit.icc),
        "log_likelihood": num(fit.log_likelihood),
        "aic": num(fit.aic),
        "bic": num(fit.bic),
        "blup_intercept": fit.blup_intercept.iter().map(|v| num(*v)).collect::<Vec<_>>(),
        "blup_slope": fit.blup_slope.as_ref().map(|v| v.iter().map(|x| num(*x)).collect::<Vec<_>>()),
    });
    Ok(json_output(&summary, false))
}

// ---------------------------------------------------------------------------
// G7: timeseries
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn cmd_timeseries(
    file: &Path,
    column: &str,
    mode: &str,
    max_lag: usize,
    period: Option<usize>,
    hw_model: &str,
    alpha: Option<f64>,
    beta: Option<f64>,
    gamma: Option<f64>,
    h: usize,
    adf_model: &str,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let series = finite_numeric_column(&data, column)?;

    if let Some(out) = svg {
        let pts: Vec<(f64, f64)> = series.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
        write_series_svg(out, &pts, column)?;
    }

    match mode {
        "acf" => {
            let res = acf_with_bounds(&series, max_lag).map_err(json_err)?;
            let lags: Vec<serde_json::Value> = res.acf.iter().enumerate().map(|(i, v)| serde_json::json!({"lag": i, "acf": num(*v)})).collect();
            let summary = serde_json::json!({
                "mode": "timeseries",
                "analysis": "acf",
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "column": column,
                "n": series.len(),
                "bounds": num(res.bounds),
                "lags": lags,
            });
            Ok(json_output(&summary, false))
        }
        "pacf" => {
            let vals = pacf(&series, max_lag).map_err(json_err)?;
            let lags: Vec<serde_json::Value> = vals.iter().enumerate().map(|(i, v)| serde_json::json!({"lag": i, "pacf": num(*v)})).collect();
            let summary = serde_json::json!({
                "mode": "timeseries",
                "analysis": "pacf",
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "column": column,
                "n": series.len(),
                "lags": lags,
            });
            Ok(json_output(&summary, false))
        }
        "ljung-box" => {
            let res = ljung_box_test(&series, max_lag).map_err(json_err)?;
            let summary = serde_json::json!({
                "mode": "timeseries",
                "analysis": "ljung-box",
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "column": column,
                "n": series.len(),
                "q": num(res.q),
                "df": res.df,
                "p_value": num(res.p_value),
                "tested_lags": res.tested_lags,
            });
            Ok(json_output(&summary, false))
        }
        "adf" => {
            let res = adf_test(&series, map_adj_model(adf_model)).map_err(json_err)?;
            let summary = serde_json::json!({
                "mode": "timeseries",
                "analysis": "adf",
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "column": column,
                "adf_model": adf_model,
                "n_obs": res.n_obs,
                "tau": num(res.tau),
                "critical_values": res.critical_values.iter().map(|v| num(*v)).collect::<Vec<_>>(),
                "reject_unit_root_5pct": res.reject_unit_root_5pct,
            });
            Ok(json_output(&summary, false))
        }
        "holt-winters" => {
            let model = map_hw_model(hw_model);
            let needs_period = matches!(model, HoltWintersModel::TripleAdditive | HoltWintersModel::TripleMultiplicative);
            let period = if needs_period {
                period.ok_or_else(|| leap_core::LeapError::InvalidInput("--period is required for triple-* models".into()))?
            } else {
                period.unwrap_or(2)
            };
            let explicit = if alpha.is_some() || beta.is_some() || gamma.is_some() {
                Some(HoltWintersParams {
                    alpha: alpha.unwrap_or(0.5),
                    beta: beta.unwrap_or(0.1),
                    gamma: gamma.unwrap_or(0.1),
                })
            } else {
                None
            };
            let out = holt_winters(&series, model, explicit, period).map_err(json_err)?;
            let mut forecast = Vec::new();
            let mut intervals = Vec::new();
            if h > 0 {
                let fc = holt_winters_forecast(&out, model, h, period).map_err(json_err)?;
                let inter = holt_winters_predict_interval(&out, model, h, period, 0.95).map_err(json_err)?;
                for i in 0..h {
                    forecast.push(num(fc[i]));
                    intervals.push(serde_json::json!({
                        "h": i + 1,
                        "forecast": num(fc[i]),
                        "lower": num(inter[i].lower),
                        "upper": num(inter[i].upper),
                    }));
                }
            }
            let summary = serde_json::json!({
                "mode": "timeseries",
                "analysis": "holt-winters",
                "file": file.to_string_lossy().to_string(),
                "format": format,
                "column": column,
                "hw_model": hw_model,
                "period": period,
                "params": {"alpha": num(out.params.alpha), "beta": num(out.params.beta), "gamma": num(out.params.gamma)},
                "sse": num(out.sse),
                "fitted": out.fitted.iter().map(|v| num(*v)).collect::<Vec<_>>(),
                "level": num(out.level),
                "trend": num(out.trend),
                "seasonal_indices": out.seasonal_indices.iter().map(|v| num(*v)).collect::<Vec<_>>(),
                "forecast": forecast,
                "intervals_95": intervals,
            });
            Ok(json_output(&summary, false))
        }
        other => Err(leap_core::LeapError::InvalidInput(format!("unknown timeseries mode {other:?}"))),
    }
}

// ---------------------------------------------------------------------------
// G7: arima
// ---------------------------------------------------------------------------

fn cmd_arima(
    file: &Path,
    column: &str,
    p: usize,
    d: usize,
    q: usize,
    horizon: usize,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let series = finite_numeric_column(&data, column)?;

    let spec = ArimaSpec::new(p, d, q)?;
    let fit = fit_arima(&series, &spec, &CancelToken::new())?;

    let mut forecasts = Vec::new();
    if horizon > 0 {
        let fc = arima_forecast(&fit, horizon, &CancelToken::new())?;
        for fp in fc {
            forecasts.push(serde_json::json!({
                "h": fp.h,
                "mean": num(fp.mean),
                "variance": num(fp.variance),
                "lo80": num(fp.lo80),
                "hi80": num(fp.hi80),
                "lo95": num(fp.lo95),
                "hi95": num(fp.hi95),
            }));
        }
    }

    if let Some(out) = svg {
        let mut pts: Vec<(f64, f64)> = series.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
        let n = series.len() as f64;
        for (i, fp) in forecasts.iter().enumerate() {
            let mean = fp["mean"].as_f64().unwrap_or(f64::NAN);
            if mean.is_finite() {
                pts.push((n + i as f64 + 1.0, mean));
            }
        }
        write_series_svg(out, &pts, "ARIMA fit + forecast")?;
    }

    let summary = serde_json::json!({
        "mode": "arima",
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "column": column,
        "p": spec.p,
        "d": spec.d,
        "q": spec.q,
        "phi": fit.phi.iter().map(|v| num(*v)).collect::<Vec<_>>(),
        "theta": fit.theta.iter().map(|v| num(*v)).collect::<Vec<_>>(),
        "sigma2": num(fit.sigma2),
        "mean": num(fit.mean),
        "n_used": fit.n_used,
        "log_likelihood": num(fit.log_likelihood),
        "aic": num(fit.aic),
        "aicc": num(fit.aicc),
        "bic": num(fit.bic),
        "k": fit.k,
        "ar_stationary": fit.ar_stationary,
        "ma_invertible": fit.ma_invertible,
        "ar_roots": fit.ar_roots.iter().map(|&(re, im)| serde_json::json!({"re": num(re), "im": num(im)})).collect::<Vec<_>>(),
        "ma_roots": fit.ma_roots.iter().map(|&(re, im)| serde_json::json!({"re": num(re), "im": num(im)})).collect::<Vec<_>>(),
        "forecasts": forecasts,
    });
    Ok(json_output(&summary, false))
}

// ---------------------------------------------------------------------------
// G7: fft
// ---------------------------------------------------------------------------

fn cmd_fft(
    file: &Path,
    column: &str,
    fs: f64,
    mode: &str,
    segment_len: Option<usize>,
    overlap_frac: f64,
    window: &str,
    threshold_frac: f64,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    if !(fs > 0.0) || !fs.is_finite() {
        return Err(leap_core::LeapError::InvalidInput("--fs must be positive".into()));
    }
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let series = finite_numeric_column(&data, column)?;
    if series.is_empty() {
        return Err(leap_core::LeapError::InsufficientData("no finite values".into()));
    }
    let win = map_window(window);

    let mut out_json = serde_json::json!({
        "mode": "fft",
        "analysis": mode,
        "file": file.to_string_lossy().to_string(),
        "format": format,
        "column": column,
        "fs": num(fs),
        "n": series.len(),
        "window": window,
    });

    if mode == "psd" || mode == "all" {
        let seg = segment_len.unwrap_or((series.len() / 2).max(8)).max(1);
        let overlap = ((seg as f64) * overlap_frac.clamp(0.0, 0.95)).floor() as usize;
        let psd = welch_psd(&series, fs, seg, overlap, win);
        let freqs: Vec<f64> = psd.iter().enumerate().map(|(i, _)| i as f64 * fs / seg as f64).collect();
        let bins: Vec<serde_json::Value> = psd.iter().enumerate().map(|(i, v)| serde_json::json!({"freq_hz": num(freqs[i]), "power": num(*v)})).collect();
        out_json["segment_len"] = serde_json::json!(seg);
        out_json["overlap"] = serde_json::json!(overlap);
        out_json["psd"] = serde_json::json!(bins);
        if let Some(out) = svg {
            let pts: Vec<(f64, f64)> = psd.iter().enumerate().map(|(i, v)| (freqs[i], *v)).collect();
            write_series_svg(out, &pts, "PSD")?;
        }
    }

    if mode == "peaks" || mode == "all" {
        let peaks = spectral_peaks(&series, fs, threshold_frac);
        let peak_json: Vec<serde_json::Value> = peaks.iter().map(|pk| serde_json::json!({
            "freq_hz": num(pk.freq_hz),
            "magnitude": num(pk.magnitude),
            "power": num(pk.power),
        })).collect();
        out_json["peaks"] = serde_json::json!(peak_json);
        if svg.is_some() && mode == "peaks" {
            // plot the one-sided magnitude spectrum
            let n = series.len();
            let half = n / 2 + 1;
            // simple magnitude from Welch-like DFT is not exposed; use PSD as fallback spectrum
            let seg = segment_len.unwrap_or((series.len() / 2).max(8)).max(1);
            let overlap = ((seg as f64) * overlap_frac.clamp(0.0, 0.95)).floor() as usize;
            let psd = welch_psd(&series, fs, seg, overlap, win);
            let pts: Vec<(f64, f64)> = psd.iter().enumerate().take(half).map(|(i, v)| (i as f64 * fs / seg as f64, *v)).collect();
            write_series_svg(svg.unwrap(), &pts, "spectrum")?;
        }
    }

    if mode == "thd" || mode == "all" {
        out_json["thd_pct"] = num(total_harmonic_distortion(&series, fs));
    }

    if mode == "snr" || mode == "all" {
        out_json["snr_db"] = num(signal_to_noise_ratio(&series, fs));
    }

    Ok(json_output(&out_json, false))
}

// ---------------------------------------------------------------------------
// G7: filter
// ---------------------------------------------------------------------------

fn cmd_filter(
    file: &Path,
    column: &str,
    mode: &str,
    kind: &str,
    order: usize,
    cutoff: Option<f64>,
    cutoff_high: Option<f64>,
    window_length: Option<usize>,
    poly_order: usize,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;
    required_columns(&outcome, &[column])?;
    let data = read_csv(&outcome)?;
    let series = finite_numeric_column(&data, column)?;
    if series.is_empty() {
        return Err(leap_core::LeapError::InsufficientData("no finite values".into()));
    }

    let (filtered, meta) = match mode {
        "butterworth" => {
            let filter_kind = map_filter_kind(kind);
            let cutoffs: Vec<f64> = match filter_kind {
                FilterType::Bandpass => {
                    let low = cutoff.ok_or_else(|| leap_core::LeapError::InvalidInput("--cutoff is required for bandpass".into()))?;
                    let high = cutoff_high.ok_or_else(|| leap_core::LeapError::InvalidInput("--cutoff-high is required for bandpass".into()))?;
                    vec![low, high]
                }
                _ => vec![cutoff.ok_or_else(|| leap_core::LeapError::InvalidInput("--cutoff is required".into()))?],
            };
            let design = butterworth(order, &cutoffs, 1.0, filter_kind).map_err(json_err)?;
            let filtered = design.filtfilt(&series);
            (filtered, serde_json::json!({
                "filter_type": "butterworth",
                "order": order,
                "kind": match filter_kind { FilterType::Lowpass => "lp", FilterType::Highpass => "hp", FilterType::Bandpass => "bp" },
                "cutoffs": cutoffs,
            }))
        }
        "savgol" => {
            let window = window_length.ok_or_else(|| leap_core::LeapError::InvalidInput("--window-length is required for savgol".into()))?;
            let res = savgol_filter(&series, window, poly_order).map_err(json_err)?;
            (res.smoothed, serde_json::json!({
                "filter_type": "savgol",
                "window_length": window,
                "poly_order": poly_order,
            }))
        }
        other => return Err(leap_core::LeapError::InvalidInput(format!("unknown filter mode {other:?}"))),
    };

    if let Some(out) = svg {
        let pts: Vec<(f64, f64)> = filtered.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
        write_series_svg(out, &pts, "filtered")?;
    }

    let mut meta = meta;
    meta["mode"] = serde_json::json!("filter");
    meta["file"] = serde_json::json!(file.to_string_lossy().to_string());
    meta["format"] = serde_json::json!(format);
    meta["column"] = serde_json::json!(column);
    meta["n"] = serde_json::json!(series.len());
    meta["output"] = serde_json::json!(filtered.iter().map(|v| num(*v)).collect::<Vec<_>>());
    Ok(json_output(&meta, false))
}

// ---------------------------------------------------------------------------
// G7: bayes
// ---------------------------------------------------------------------------

fn fit_numeric_column_stats(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let var = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (mean, var.max(0.0).sqrt())
}

#[allow(clippy::too_many_arguments)]
fn cmd_bayes(
    file: &Path,
    mode: &str,
    kind: &str,
    y: Option<&str>,
    x: &[String],
    logistic: bool,
    sigma: Option<f64>,
    exposure: Option<f64>,
    group: Option<&str>,
    value: Option<&str>,
    ab_kind: &str,
    prior_mean: f64,
    prior_sd: f64,
    prior_alpha: f64,
    prior_beta: f64,
    prior_shape: f64,
    prior_rate: f64,
    mu0: f64,
    kappa0: f64,
    alpha0: f64,
    beta0: f64,
    alpha: f64,
    chains: usize,
    warmup: usize,
    draws: usize,
    seed: u64,
    n_draws: usize,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let format = format_of(file)?;
    let outcome = import_file(file)?;

    let data = read_csv(&outcome)?;
    let primary_column = match mode {
        "conjugate" => y.unwrap_or("y"),
        "mcmc" => y.unwrap_or("y"),
        "ab" => value.unwrap_or("value"),
        _ => "y",
    };

    if mode != "ab" {
        required_columns(&outcome, &[primary_column])?;
    }

    let mut out_json = serde_json::json!({
        "mode": "bayes",
        "analysis": mode,
        "file": file.to_string_lossy().to_string(),
        "format": format,
    });

    match mode {
        "conjugate" => {
            let values = finite_numeric_column(&data, primary_column)?;
            if values.is_empty() {
                return Err(leap_core::LeapError::InsufficientData("no finite values".into()));
            }
            out_json["kind"] = serde_json::json!(kind);
            out_json["primary_column"] = serde_json::json!(primary_column);
            out_json["n"] = serde_json::json!(values.len());
            match kind {
                "beta-binomial" => {
                    // Binary successes: a row counts as a success when its value > 0.5.
                    let trials = values.len() as u64;
                    let successes = values.iter().filter(|v| **v > 0.5).count() as u64;
                    let bb = BetaBinomial::new(prior_alpha, prior_beta, successes, trials).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let summary = bb.summary(alpha).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let post = bb.posterior();
                    let rope_prob = bb.rope_probability(0.0, 1.0).unwrap_or(f64::NAN);
                    let predictive = bb.predictive(1).unwrap_or(leap_stats::bayes_conjugate::Predictive { mean: None, variance: None, mode: None });
                    let a = post.shape_a();
                    let b = post.shape_b();
                    let mean = if a + b > 0.0 { a / (a + b) } else { f64::NAN };
                    let variance = if a + b + 1.0 > 0.0 { a * b / ((a + b).powi(2) * (a + b + 1.0)) } else { f64::NAN };
                    out_json["posterior"] = serde_json::json!({
                        "alpha": num(a),
                        "beta": num(b),
                        "mean": num(mean),
                        "variance": num(variance),
                    });
                    out_json["summary"] = serde_json::json!({
                        "mean": summary.mean.map(num),
                        "median": num(summary.median),
                        "mode": summary.mode.map(num),
                        "equal_tailed": [num(summary.equal_tailed.0), num(summary.equal_tailed.1)],
                        "hdi": [num(summary.hdi.0), num(summary.hdi.1)],
                        "alpha": num(summary.alpha),
                    });
                    out_json["rope_probability"] = num(rope_prob);
                    out_json["predictive"] = serde_json::json!({
                        "mean": predictive.mean.map(num),
                        "variance": predictive.variance.map(num),
                        "mode": predictive.mode.map(num),
                    });
                }
                "gamma-poisson" => {
                    let events = values.iter().sum::<f64>();
                    let exposure = exposure.unwrap_or(values.len() as f64);
                    let gp = GammaPoisson::new(prior_shape, prior_rate, events, exposure).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let summary = gp.summary(alpha).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let post = gp.posterior();
                    let rope_prob = gp.rope_probability(0.0, 5.0).unwrap_or(f64::NAN);
                    let predictive = gp.predictive(1.0).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let shape = post.shape();
                    let rate = post.rate();
                    let mean = if rate > 0.0 { shape / rate } else { f64::NAN };
                    let variance = if rate > 0.0 { shape / (rate * rate) } else { f64::NAN };
                    out_json["posterior"] = serde_json::json!({
                        "shape": num(shape),
                        "rate": num(rate),
                        "mean": num(mean),
                        "variance": num(variance),
                    });
                    out_json["summary"] = serde_json::json!({
                        "mean": summary.mean.map(num),
                        "median": num(summary.median),
                        "mode": summary.mode.map(num),
                        "equal_tailed": [num(summary.equal_tailed.0), num(summary.equal_tailed.1)],
                        "hdi": [num(summary.hdi.0), num(summary.hdi.1)],
                        "alpha": num(summary.alpha),
                    });
                    out_json["rope_probability"] = num(rope_prob);
                    out_json["predictive"] = serde_json::json!({
                        "mean": predictive.mean.map(num),
                        "variance": predictive.variance.map(num),
                        "mode": predictive.mode.map(num),
                    });
                }
                "normal-normal" => {
                    let sigma_v = sigma.ok_or_else(|| leap_core::LeapError::InvalidInput("--sigma is required for normal-normal".into()))?;
                    let (mean, _sd) = fit_numeric_column_stats(&values);
                    let nn = NormalNormal::new(prior_mean, prior_sd, sigma_v, values.len() as u64, mean).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let summary = nn.summary(alpha).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let rope_prob = nn.rope_probability(f64::NEG_INFINITY, f64::INFINITY).unwrap_or(f64::NAN);
                    let predictive = nn.predictive();
                    out_json["posterior"] = serde_json::json!({
                        "mean": num(nn.posterior_mean()),
                        "variance": num(nn.posterior_variance()),
                    });
                    out_json["summary"] = serde_json::json!({
                        "mean": summary.mean.map(num),
                        "median": num(summary.median),
                        "mode": summary.mode.map(num),
                        "equal_tailed": [num(summary.equal_tailed.0), num(summary.equal_tailed.1)],
                        "hdi": [num(summary.hdi.0), num(summary.hdi.1)],
                        "alpha": num(summary.alpha),
                    });
                    out_json["rope_probability"] = num(rope_prob);
                    out_json["predictive"] = serde_json::json!({
                        "mean": predictive.mean.map(num),
                        "variance": predictive.variance.map(num),
                        "mode": predictive.mode.map(num),
                    });
                }
                "normal-inverse-gamma" => {
                    let n = values.len() as u64;
                    let (mean, _sd) = fit_numeric_column_stats(&values);
                    let sum_sq_dev: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
                    let niv = NormalInverseGamma::new(mu0, kappa0, alpha0, beta0, n, mean, sum_sq_dev).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let summary = niv.summary(alpha).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
                    let rope_prob = niv.rope_probability(f64::NEG_INFINITY, f64::INFINITY).unwrap_or(f64::NAN);
                    let predictive = niv.predictive();
                    out_json["posterior"] = serde_json::json!({
                        "mu_n": num(niv.mu_n()),
                        "kappa_n": num(niv.kappa_n()),
                        "alpha_n": num(niv.alpha_n()),
                        "beta_n": num(niv.beta_n()),
                        "nu": num(niv.nu()),
                        "scale_mu_n": num(niv.scale_mu_n()),
                        "predictive_mean": num(niv.mu_n()),
                        "predictive_variance": num({
                            let nu = niv.nu();
                            let s2 = niv.scale_mu_n() * niv.scale_mu_n();
                            if nu > 2.0 { s2 * nu / (nu - 2.0) } else { f64::NAN }
                        }),
                    });
                    out_json["summary"] = serde_json::json!({
                        "mean": summary.mean.map(num),
                        "median": num(summary.median),
                        "mode": summary.mode.map(num),
                        "equal_tailed": [num(summary.equal_tailed.0), num(summary.equal_tailed.1)],
                        "hdi": [num(summary.hdi.0), num(summary.hdi.1)],
                        "alpha": num(summary.alpha),
                    });
                    out_json["rope_probability"] = num(rope_prob);
                    out_json["predictive"] = serde_json::json!({
                        "mean": predictive.mean.map(num),
                        "variance": predictive.variance.map(num),
                        "mode": predictive.mode.map(num),
                    });
                }
                other => return Err(leap_core::LeapError::InvalidInput(format!("unknown conjugate kind {other:?}"))),
            }
            if let Some(out) = svg {
                let pts: Vec<(f64, f64)> = values.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
                write_series_svg(out, &pts, primary_column)?;
            }
            Ok(json_output(&out_json, false))
        }
        "mcmc" => {
            let y_name = y.ok_or_else(|| leap_core::LeapError::InvalidInput("mcmc mode requires --y".into()))?;
            let ys_all = required_numeric(&data, &outcome, y_name)?;
            let mut eligible: Vec<usize> = Vec::new();
            let mut x_columns: Vec<Vec<Option<f64>>> = Vec::with_capacity(x.len());
            for name in x {
                x_columns.push(required_numeric(&data, &outcome, name)?);
            }
            for i in 0..ys_all.len() {
                let y_ok = ys_all[i].is_some_and(|v| v.is_finite());
                let x_ok = x_columns.iter().all(|c| c.get(i).map(|v| v.is_some_and(|v| v.is_finite())).unwrap_or(false));
                if y_ok && x_ok { eligible.push(i); }
            }
            if eligible.is_empty() {
                return Err(leap_core::LeapError::InsufficientData("no eligible rows".into()));
            }
            let mut x_mat: Vec<Vec<f64>> = Vec::with_capacity(eligible.len());
            let mut y_vec: Vec<f64> = Vec::with_capacity(eligible.len());
            for &i in &eligible {
                let mut row = vec![1.0f64]; // intercept
                for c in &x_columns { row.push(c[i].unwrap_or(f64::NAN)); }
                x_mat.push(row);
                y_vec.push(ys_all[i].unwrap());
            }
            let svg_values = y_vec.clone();
            let rdata = RegressionData::new(x_mat, y_vec).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
            let config = HmcConfig { chains, warmup, draws, seed, ..Default::default() };
            let fit = if logistic {
                fit_logistic(&rdata, &config).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?
            } else {
                mcmc_fit_ols(&rdata, &config).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?
            };
            out_json["logistic"] = serde_json::json!(logistic);
            out_json["param_names"] = serde_json::json!(fit.param_names);
            out_json["mean"] = serde_json::json!(fit.mean.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["sd"] = serde_json::json!(fit.sd.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["hdi95"] = serde_json::json!(fit.hdi95.iter().map(|(lo, hi)| serde_json::json!([num(*lo), num(*hi)])).collect::<Vec<_>>());
            out_json["ci95"] = serde_json::json!(fit.ci95.iter().map(|(lo, hi)| serde_json::json!([num(*lo), num(*hi)])).collect::<Vec<_>>());
            out_json["rhat"] = serde_json::json!(fit.rhat.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["ess"] = serde_json::json!(fit.ess.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["lppd"] = num(fit.lppd);
            out_json["p_waic"] = num(fit.p_waic);
            out_json["waic"] = num(fit.waic);
            out_json["draws_per_chain"] = serde_json::json!(fit.draws_per_chain);
            out_json["elapsed_secs"] = num(fit.elapsed_secs);
            if let Some(out) = svg {
                let pts: Vec<(f64, f64)> = svg_values.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect();
                write_series_svg(out, &pts, y_name)?;
            }
            Ok(json_output(&out_json, false))
        }
        "ab" => {
            let group_name = group.ok_or_else(|| leap_core::LeapError::InvalidInput("ab mode requires --group".into()))?;
            let value_name = value.ok_or_else(|| leap_core::LeapError::InvalidInput("ab mode requires --value".into()))?;
            required_columns(&outcome, &[group_name, value_name])?;
            let group_col = column_cells(&data, group_name)
                .ok_or_else(|| leap_core::LeapError::InvalidInput(format!("unknown column {group_name:?}")))?;
            let values = required_numeric(&data, &outcome, value_name)?;
            let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for (i, cell) in group_col.cells.iter().enumerate() {
                let label = cell.trim().to_string();
                if label.is_empty() { continue; }
                if let Some(v) = values[i] {
                    if v.is_finite() {
                        groups.entry(label).or_default().push(v);
                    }
                }
            }
            if groups.len() < 2 {
                return Err(leap_core::LeapError::InsufficientData("ab mode requires at least 2 groups".into()));
            }
            let mut labels: Vec<String> = groups.keys().cloned().collect();
            labels.sort();
            let mut variant_names = Vec::new();
            let mut variants_json = Vec::new();
            let result = match ab_kind {
                "binomial" => {
                    let mut variants = Vec::new();
                    for label in &labels {
                        let vals = &groups[label];
                        let trials = vals.len() as u64;
                        let successes = vals.iter().filter(|v| **v > 0.5).count() as u64;
                        variants.push(BinomialVariant { successes, trials });
                        variant_names.push(label.clone());
                        variants_json.push(serde_json::json!({
                            "label": label,
                            "successes": successes,
                            "trials": trials,
                        }));
                    }
                    bayesian_ab_binomial(&variants, prior_alpha, prior_beta, n_draws, seed).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?
                }
                "normal" => {
                    let mut variants = Vec::new();
                    for label in &labels {
                        let vals = &groups[label];
                        let n = vals.len();
                        if n < 2 {
                            return Err(leap_core::LeapError::InsufficientData(format!("group {label:?} has fewer than 2 observations")));
                        }
                        let (mean, sd) = fit_numeric_column_stats(vals);
                        let se = sd / (n as f64).sqrt();
                        variants.push(NormalVariant { mean, se });
                        variant_names.push(label.clone());
                        variants_json.push(serde_json::json!({
                            "label": label,
                            "mean": num(mean),
                            "se": num(se),
                            "n": n,
                        }));
                    }
                    bayesian_ab_normal(&variants, prior_mean, prior_sd, n_draws, seed).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?
                }
                other => return Err(leap_core::LeapError::InvalidInput(format!("unknown ab_kind {other:?}"))),
            };
            out_json["ab_kind"] = serde_json::json!(ab_kind);
            out_json["n_draws"] = serde_json::json!(result.n_draws);
            out_json["variants"] = serde_json::json!(variants_json);
            out_json["posterior_mean"] = serde_json::json!(result.posterior_mean.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["posterior_sd"] = serde_json::json!(result.posterior_sd.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["p_best"] = serde_json::json!(result.p_best.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["p_beats_control"] = serde_json::json!(result.p_beats_control.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["expected_relative_uplift"] = serde_json::json!(result.expected_relative_uplift.iter().map(|v| num(*v)).collect::<Vec<_>>());
            out_json["relative_uplift_hdi95"] = serde_json::json!(result.relative_uplift_hdi95.iter().map(|(lo, hi)| serde_json::json!([num(*lo), num(*hi)])).collect::<Vec<_>>());
            out_json["expected_loss"] = serde_json::json!(result.expected_loss.iter().map(|v| num(*v)).collect::<Vec<_>>());
            if let Some(out) = svg {
                let svg_values: Vec<(f64, f64)> = values.iter().enumerate()
                    .filter_map(|(i, v)| v.map(|v| (i as f64, v)))
                    .collect();
                write_series_svg(out, &svg_values, value_name)?;
            }
            Ok(json_output(&out_json, false))
        }
        other => Err(leap_core::LeapError::InvalidInput(format!("unknown bayes mode {other:?}"))),
    }
}

// ---------------------------------------------------------------------------
// G7: plugin
// ---------------------------------------------------------------------------

fn plugin_load(root: &Path) -> Result<Vec<leap_data::plugin_registry::LoadedPlugin>, leap_core::LeapError> {
    plugin_discover(root).map_err(|e| leap_core::LeapError::InvalidInput(format!("plugin registry error: {e}")))
}

fn plugin_find<'a>(plugins: &'a [leap_data::plugin_registry::LoadedPlugin], id: &str) -> Result<&'a leap_data::plugin_registry::LoadedPlugin, leap_core::LeapError> {
    plugins.iter().find(|p| p.manifest.id == id).ok_or_else(|| leap_core::LeapError::InvalidInput(format!("unknown plugin id {id:?}")))
}

fn plugin_trust_state(root: &Path, plugin: &leap_data::plugin_registry::LoadedPlugin) -> PluginTrustState {
    let store = TrustStore::load(root.join("trust.json")).ok();
    match store {
        Some(s) => s.trust_state(&plugin.manifest.id, &plugin.sha256),
        None => PluginTrustState::Untrusted,
    }
}

fn cmd_plugin_list(root: &Path) -> Result<String, leap_core::LeapError> {
    let plugins = plugin_load(root)?;
    let mut entries = Vec::new();
    for p in &plugins {
        let state = plugin_trust_state(root, p);
        entries.push(serde_json::json!({
            "id": p.manifest.id,
            "name": p.manifest.name,
            "version": p.manifest.version,
            "command": p.manifest.command,
            "capabilities": p.manifest.capabilities.iter().map(|c| serde_json::to_value(c).unwrap_or(serde_json::Value::Null)).collect::<Vec<_>>(),
            "timeout_ms": p.manifest.timeout_ms,
            "max_output_bytes": p.manifest.max_output_bytes,
            "sha256": p.sha256,
            "trust_state": if state == PluginTrustState::TrustedPinned { "trusted_pinned" } else { "untrusted" },
        }));
    }
    let summary = serde_json::json!({
        "mode": "plugin",
        "action": "list",
        "root": root.to_string_lossy().to_string(),
        "plugins": entries,
        "count": entries.len(),
    });
    Ok(json_output(&summary, false))
}

fn cmd_plugin_trust(root: &Path, plugin_id: &str) -> Result<String, leap_core::LeapError> {
    let plugins = plugin_load(root)?;
    let plugin = plugin_find(&plugins, plugin_id)?;
    let mut store = TrustStore::load(root.join("trust.json")).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
    store.trust(&plugin.manifest.id, &plugin.sha256);
    store.save().map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
    let summary = serde_json::json!({
        "mode": "plugin",
        "action": "trust",
        "root": root.to_string_lossy().to_string(),
        "id": plugin.manifest.id,
        "sha256": plugin.sha256,
        "trust_state": "trusted_pinned",
    });
    Ok(json_output(&summary, false))
}

fn cmd_plugin_revoke(root: &Path, plugin_id: &str, sha256: Option<&str>) -> Result<String, leap_core::LeapError> {
    let plugins = plugin_load(root)?;
    let plugin = plugin_find(&plugins, plugin_id)?;
    let mut store = TrustStore::load(root.join("trust.json")).map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
    store.revoke(&plugin.manifest.id, sha256);
    store.save().map_err(|e| leap_core::LeapError::InvalidInput(e.to_string()))?;
    let summary = serde_json::json!({
        "mode": "plugin",
        "action": "revoke",
        "root": root.to_string_lossy().to_string(),
        "id": plugin.manifest.id,
        "sha256_filter": sha256,
        "trust_state": "untrusted",
    });
    Ok(json_output(&summary, false))
}

fn cmd_plugin_run(
    root: &Path,
    plugin_id: &str,
    params: &str,
    data_file: Option<&Path>,
    svg: Option<&Path>,
) -> Result<String, leap_core::LeapError> {
    let plugins = plugin_load(root)?;
    let plugin = plugin_find(&plugins, plugin_id)?;
    let trust_state = plugin_trust_state(root, plugin);

    let params_json: serde_json::Value = serde_json::from_str(params)
        .map_err(|e| leap_core::LeapError::InvalidInput(format!("--params is not valid JSON: {e}")))?;

    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<CellValue>> = Vec::new();
    if let Some(df) = data_file {
        let outcome = import_file(df)?;
        required_columns(&outcome, &[])?; // validates file is loadable
        let data = read_csv(&outcome)?;
        columns = data.header.clone();
        for r in &data.rows {
            let mut row: Vec<CellValue> = Vec::with_capacity(columns.len());
            for cell in r {
                let trimmed = cell.trim();
                if trimmed.is_empty() {
                    row.push(CellValue::Null);
                    continue;
                }
                if let Ok(iv) = trimmed.parse::<i64>() {
                    row.push(CellValue::Int(iv));
                } else if let Ok(fv) = trimmed.parse::<f64>() {
                    row.push(CellValue::Float(fv));
                } else {
                    row.push(CellValue::Text(trimmed.to_string()));
                }
            }
            rows.push(row);
        }
    }

    let request = PluginRequest {
        protocol_version: 1,
        plugin_id: plugin.manifest.id.clone(),
        method: "run".to_string(),
        params: params_json,
        rows,
        columns,
    };

    let response = run_plugin(&plugin.manifest, &request, trust_state)
        .map_err(|e| leap_core::LeapError::InvalidInput(format!("plugin run failed: {e}")))?;

    let mut table_json = serde_json::Value::Null;
    if let Some(table) = &response.table {
        let rows_json: Vec<Vec<serde_json::Value>> = table.iter().map(|r| r.iter().map(cell_value_json).collect()).collect();
        table_json = serde_json::json!(rows_json);
        if let Some(out) = svg {
            // Plot the first numeric column of the emitted table.
            if !table.is_empty() && !table[0].is_empty() {
                let mut first_num_col: Option<usize> = None;
                for j in 0..table[0].len() {
                    let ok = table.iter().all(|r| match r.get(j) {
                        Some(CellValue::Float(_)) | Some(CellValue::Int(_)) => true,
                        _ => false,
                    });
                    if ok { first_num_col = Some(j); break; }
                }
                if let Some(j) = first_num_col {
                    let pts: Vec<(f64, f64)> = table.iter().enumerate()
                        .filter_map(|(i, r)| match r.get(j) {
                            Some(CellValue::Float(v)) => Some((i as f64, *v)),
                            Some(CellValue::Int(v)) => Some((i as f64, *v as f64)),
                            _ => None,
                        })
                        .collect();
                    if !pts.is_empty() {
                        write_series_svg(out, &pts, "plugin table")?;
                    }
                }
            }
        }
    }

    let summary = serde_json::json!({
        "mode": "plugin",
        "action": "run",
        "root": root.to_string_lossy().to_string(),
        "id": plugin.manifest.id,
        "trust_state": if trust_state == PluginTrustState::TrustedPinned { "trusted_pinned" } else { "untrusted" },
        "ok": response.ok,
        "metrics": response.metrics,
        "table": table_json,
        "warnings": response.warnings,
        "error": response.error,
    });
    Ok(json_output(&summary, false))
}

fn run() -> Result<String, leap_core::LeapError> {
    let cli = Cli::parse();
    match cli.command {
        Command::Inspect { file } => cmd_inspect(&file),
        Command::FitOls { file, y, x, selected, json } => {
            cmd_fit_ols(&file, &y, &x, selected.as_deref(), json)
        }
        Command::ExportSvg { file, x, y, out, selected } => {
            cmd_export_svg(&file, &x, &y, &out, selected.as_deref())
        }
        Command::Project { cmd } => match cmd {
            ProjectCommand::Save { input, out } => cmd_project_save(&input, &out),
            ProjectCommand::Open { project } => cmd_project_open(&project),
        },
        Command::Workspace { cmd } => match cmd {
            WorkspaceCommand::Inspect { path } => cmd_workspace_inspect(&path),
        },
        Command::Ttest { file, mode, column, a, b, mu0, alpha, alternative, equal_var } => {
            cmd_ttest(&file, &mode, column.as_deref(), a.as_deref(), b.as_deref(), mu0, alpha, &alternative, equal_var)
        }
        Command::Nonparametric { file, mode, a, b, value, group, x, y, continuity_correction } => {
            cmd_nonparametric(&file, &mode, a.as_deref(), b.as_deref(), value.as_deref(), group.as_deref(), x.as_deref(), y.as_deref(), continuity_correction)
        }
        Command::Contingency { file, rows, cols, confidence } => {
            cmd_contingency(&file, &rows, &cols, confidence)
        }
        Command::Glm { file, y, x, family, selected } => {
            cmd_glm(&file, &y, &x, &family, selected.as_deref())
        }
        Command::Pca { file, columns, mode } => {
            cmd_pca(&file, &columns, &mode)
        }
        Command::Distribution { file, column } => {
            cmd_distribution(&file, &column)
        }
        Command::Formula { file, formula } => {
            cmd_formula(&file, &formula)
        }
        Command::GraphSvg { file, kind, x, y, column, bins, out, selected } => {
            cmd_graph_svg(&file, &kind, x.as_deref(), y.as_deref(), column.as_deref(), bins, &out, selected.as_deref())
        }
        Command::Doe { cmd } => match cmd {
            DoeCommand::Generate { r#type, k, p, runs, factors, variant, model, criterion, replicates, center_points, blocks, low, high, randomize, seed, delta, sigma, svg } => {
                cmd_doe_generate(&r#type, k, p, runs, factors, &variant, &model, &criterion, replicates, center_points, blocks, low, high, randomize, seed, delta, sigma, svg.as_deref())
            }
            DoeCommand::Fit { file, y, x, center, step, svg } => {
                cmd_doe_fit(&file, &y, &x, center.as_deref(), step.as_deref(), svg.as_deref())
            }
        },
        Command::Spc { file, mode, column, subgroup_size, span, counts, ns, exposures, nelson, svg } => {
            cmd_spc(&file, &mode, column.as_deref(), subgroup_size, span, counts.as_deref(), ns.as_deref(), exposures.as_deref(), nelson, svg.as_deref())
        }
        Command::Capability { file, column, mode, lsl, usl, target, subgroup_size, method, model, ppm, svg } => {
            cmd_capability(&file, &column, &mode, lsl, usl, target, subgroup_size, &method, &model, ppm, svg.as_deref())
        }
        Command::GageRr { file, mode, part, operator, value, tolerance, alpha_pool, svg } => {
            cmd_gage_rr(&file, &mode, &part, &operator, &value, tolerance.as_ref(), alpha_pool, svg.as_deref())
        }
        Command::Survival { file, time, event, group, test, svg } => {
            cmd_survival(&file, &time, &event, group.as_deref(), &test, svg.as_deref())
        }
        Command::Lifetest { file, time, event, dist, ranks, svg } => {
            cmd_lifetest(&file, &time, &event, &dist, ranks.as_deref(), svg.as_deref())
        }
        Command::Cox { file, time, event, x, ties, svg } => {
            cmd_cox(&file, &time, &event, &x, &ties, svg.as_deref())
        }
        Command::Alt { file, lifetime, event, model, distribution, temperature_k, stress, test_condition, use_condition, svg } => {
            cmd_alt(&file, &lifetime, &event, &model, &distribution, temperature_k.as_deref(), stress.as_deref(), test_condition, use_condition, svg.as_deref())
        }
        Command::Mixed { file, y, x, group, slope, mode, selected, svg } => {
            cmd_mixed(&file, &y, &x, &group, slope.as_deref(), &mode, selected.as_deref(), svg.as_deref())
        }
        Command::Timeseries { file, column, mode, max_lag, period, hw_model, alpha, beta, gamma, h, adf_model, svg } => {
            cmd_timeseries(&file, &column, &mode, max_lag, period, &hw_model, alpha, beta, gamma, h, &adf_model, svg.as_deref())
        }
        Command::Arima { file, column, p, d, q, horizon, svg } => {
            cmd_arima(&file, &column, p, d, q, horizon, svg.as_deref())
        }
        Command::Fft { file, column, fs, mode, segment_len, overlap_frac, window, threshold_frac, svg } => {
            cmd_fft(&file, &column, fs, &mode, segment_len, overlap_frac, &window, threshold_frac, svg.as_deref())
        }
        Command::Filter { file, column, mode, kind, order, cutoff, cutoff_high, window_length, poly_order, svg } => {
            cmd_filter(&file, &column, &mode, &kind, order, cutoff, cutoff_high, window_length, poly_order, svg.as_deref())
        }
        Command::Bayes { file, mode, kind, y, x, logistic, sigma, exposure, group, value, ab_kind, prior_mean, prior_sd, prior_alpha, prior_beta, prior_shape, prior_rate, mu0, kappa0, alpha0, beta0, alpha, chains, warmup, draws, seed, n_draws, svg } => {
            cmd_bayes(&file, &mode, &kind, y.as_deref(), &x, logistic, sigma, exposure, group.as_deref(), value.as_deref(), &ab_kind, prior_mean, prior_sd, prior_alpha, prior_beta, prior_shape, prior_rate, mu0, kappa0, alpha0, beta0, alpha, chains, warmup, draws, seed, n_draws, svg.as_deref())
        }
        Command::Plugin { root, cmd } => match cmd {
            PluginCommand::List => cmd_plugin_list(&root),
            PluginCommand::Trust { plugin_id } => cmd_plugin_trust(&root, &plugin_id),
            PluginCommand::Revoke { plugin_id, sha256 } => cmd_plugin_revoke(&root, &plugin_id, sha256.as_deref()),
            PluginCommand::Run { plugin_id, params, data, svg } => cmd_plugin_run(&root, &plugin_id, &params, data.as_deref(), svg.as_deref()),
        },
        Command::GraphImage {
            file,
            kind,
            x,
            y,
            column,
            bins,
            format,
            width,
            height,
            scale,
            theme,
            out,
            selected,
        } => cmd_graph_image(
            &file,
            &kind,
            x.as_deref(),
            y.as_deref(),
            column.as_deref(),
            bins,
            format.as_deref(),
            width,
            height,
            scale,
            &theme,
            &out,
            selected.as_deref(),
        ),
        Command::Bench { cmd } => bench::run_bench_command(cmd),
        Command::Mcp { socket } => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            mcp::run_stdio_mcp(socket.as_deref(), stdin.lock(), stdout.lock())
                .map_err(leap_core::LeapError::Storage)?;
            Ok(String::new())
        }
        Command::Update(args) => update::run_update_command(args),
    }
}

fn resolve_graph_image_format(
    explicit: Option<&str>,
    out: &Path,
) -> Result<leap_plot::export::ExportFormat, leap_core::LeapError> {
    use leap_plot::export::ExportFormat;

    if let Some(raw) = explicit {
        return ExportFormat::parse(raw).ok_or_else(|| {
            leap_core::LeapError::InvalidInput(format!("unsupported format {raw:?}"))
        });
    }
    match out.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("svg") => Ok(ExportFormat::Svg),
        Some(ext) if ext.eq_ignore_ascii_case("png") => Ok(ExportFormat::Png),
        _ => Ok(ExportFormat::Png),
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_graph_image(
    file: &Path,
    kind: &str,
    x_col: Option<&str>,
    y_col: Option<&str>,
    hist_col: Option<&str>,
    bins: u32,
    format: Option<&str>,
    width: u32,
    height: u32,
    scale: u32,
    theme: &str,
    out: &Path,
    selected: Option<&str>,
) -> Result<String, leap_core::LeapError> {
    use leap_core::CompactRowStates;
    use leap_data::table::ColumnarTable;
    use leap_plot::export::{
        padded_bounds, write_scene_file, ChartFrame, FrameConfig, PlotScene, PlotTheme,
    };
    use leap_plot::lod::DENSE_SCATTER_THRESHOLD;

    let outcome = import_file(file)?;
    let fmt = resolve_graph_image_format(format, out)?;
    let sel = select_ids(selected)?.unwrap_or_default();
    let plot_theme = PlotTheme::parse(theme).unwrap_or(PlotTheme::Light);
    let mut scene = PlotScene::new(width.clamp(320, 3840), height.clamp(240, 2160), plot_theme);
    let pal = scene.palette;
    let scene_w = f64::from(scene.width);
    let scene_h = f64::from(scene.height);

    let table = ColumnarTable::from_import_outcome(outcome)?;

    let resolve_col = |name: &str| -> Result<usize, leap_core::LeapError> {
        table.column_index(name).ok_or_else(|| {
            leap_core::LeapError::InvalidInput(format!(
                "unknown column {name:?} (available: {})",
                table
                    .columns()
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
    };

    match kind {
        "histogram" => {
            let col = hist_col.or(y_col).or(x_col).ok_or_else(|| {
                leap_core::LeapError::InvalidInput(
                    "histogram requires --column (or --y/--x)".into(),
                )
            })?;
            let col_idx = resolve_col(col)?;
            let raw: Vec<f64> = if let Some(slice) = table.f64_slice_if_dense(col_idx) {
                slice.iter().copied().filter(|v| v.is_finite()).collect()
            } else {
                (0..table.row_count())
                    .filter_map(|i| table.cell_f64(i, col_idx))
                    .filter(|v| v.is_finite())
                    .collect()
            };
            if raw.is_empty() {
                return Err(leap_core::LeapError::InvalidInput(format!(
                    "column {col:?} is not numeric (or is empty)"
                )));
            }
            let hist_bins = compute_histogram(&raw, bins.max(1))
                .map_err(|e| leap_core::LeapError::Numerical(format!("histogram failed: {e}")))?;
            let x_lo = hist_bins.first().map(|b| b.x_start).unwrap_or(0.0);
            let x_hi = hist_bins.last().map(|b| b.x_end).unwrap_or(1.0);
            let max_c = hist_bins.iter().map(|b| b.count).max().unwrap_or(1).max(1) as f64;
            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w: scene_w,
                    h: scene_h,
                    title: format!("Histogram — {col}"),
                    x_label: col.to_string(),
                    y_label: "Count".to_string(),
                    x_range: (x_lo, x_hi),
                    y_range: (0.0, max_c * 1.12),
                    x_categories: None,
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);
            for b in &hist_bins {
                if b.count == 0 {
                    continue;
                }
                let gap = (b.x_end - b.x_start) * 0.06;
                frame.draw_bar(
                    &mut scene,
                    b.x_start + gap,
                    b.x_end - gap,
                    0.0,
                    b.count as f64,
                    pal.primary,
                    Some((pal.bg, 0.8)),
                );
            }
            frame.pop_clip(&mut scene);
        }
        "scatter" | "line" => {
            let (Some(xc), Some(yc)) = (x_col, y_col) else {
                return Err(leap_core::LeapError::InvalidInput(
                    "scatter/line requires both --x and --y".into(),
                ));
            };
            let x_idx = resolve_col(xc)?;
            let y_idx = resolve_col(yc)?;

            let mut x_min = f64::INFINITY;
            let mut x_max = f64::NEG_INFINITY;
            let mut y_min = f64::INFINITY;
            let mut y_max = f64::NEG_INFINITY;
            let mut finite_count = 0usize;
            table.for_each_finite_xy(x_idx, y_idx, None, |_, x, y| {
                if x < x_min {
                    x_min = x;
                }
                if x > x_max {
                    x_max = x;
                }
                if y < y_min {
                    y_min = y;
                }
                if y > y_max {
                    y_max = y;
                }
                finite_count += 1;
            });
            if finite_count == 0 {
                return Err(leap_core::LeapError::InsufficientData(
                    "no finite (x, y) points to render".into(),
                ));
            }

            let frame = ChartFrame::begin(
                &mut scene,
                &FrameConfig {
                    x: 0.0,
                    y: 0.0,
                    w: scene_w,
                    h: scene_h,
                    title: format!("{yc} vs {xc}"),
                    x_label: xc.to_string(),
                    y_label: yc.to_string(),
                    x_range: padded_bounds([x_min, x_max], 0.06),
                    y_range: padded_bounds([y_min, y_max], 0.08),
                    x_categories: None,
                    y_categories: None,
                    compact: false,
                },
            );
            frame.push_clip(&mut scene);

            let row_states = if sel.is_empty() {
                None
            } else {
                let mut rs = CompactRowStates::new(table.row_count());
                rs.apply_selection_set(&sel, table.ids());
                Some(rs)
            };

            if kind == "scatter" && finite_count > DENSE_SCATTER_THRESHOLD {
                if let (Some(xs), Some(ys)) = (
                    table.f64_slice_if_dense(x_idx),
                    table.f64_slice_if_dense(y_idx),
                ) {
                    frame.draw_dense_scatter_iter(
                        &mut scene,
                        xs.iter().copied().zip(ys.iter().copied()).enumerate().map(
                            |(i, (x, y))| {
                                let is_sel = row_states.as_ref().is_some_and(|rs| rs.is_selected(i));
                                (x, y, is_sel)
                            },
                        ),
                        pal.primary,
                        pal.accent,
                    );
                } else {
                    let n = table.row_count();
                    frame.draw_dense_scatter_iter(
                        &mut scene,
                        (0..n).filter_map(|i| {
                            let x = table.cell_f64(i, x_idx)?;
                            let y = table.cell_f64(i, y_idx)?;
                            let is_sel = row_states.as_ref().is_some_and(|rs| rs.is_selected(i));
                            Some((x, y, is_sel))
                        }),
                        pal.primary,
                        pal.accent,
                    );
                }
            } else {
                let mut unsel: Vec<(f64, f64)> = Vec::with_capacity(finite_count);
                let mut selected_pts: Vec<(f64, f64)> = Vec::new();
                let mut poly: Vec<(f64, f64)> = if kind == "line" {
                    Vec::with_capacity(finite_count)
                } else {
                    Vec::new()
                };
                table.for_each_finite_xy(x_idx, y_idx, None, |i, x, y| {
                    if kind == "line" {
                        poly.push((x, y));
                    }
                    if row_states.as_ref().is_some_and(|rs| rs.is_selected(i)) {
                        selected_pts.push((x, y));
                    } else if kind == "scatter" {
                        unsel.push((x, y));
                    }
                });
                if kind == "line" {
                    frame.draw_polyline(&mut scene, &poly, pal.primary, 2.0, false);
                }
                if kind == "scatter" {
                    frame.draw_points(&mut scene, &unsel, 3.0, pal.primary, None);
                }
                frame.draw_points(&mut scene, &selected_pts, 4.5, pal.accent, Some((pal.bg, 1.0)));
            }
            frame.pop_clip(&mut scene);
        }
        other => {
            return Err(leap_core::LeapError::InvalidInput(format!(
                "unsupported plot kind {other:?}"
            )));
        }
    }

    let res = write_scene_file(out, &scene, fmt, scale)
        .map_err(|e| leap_core::LeapError::Storage(format!("cannot export plot: {e}")))?;
    let summary = serde_json::json!({
        "out": out.display().to_string(),
        "format": res.format,
        "width_px": res.width_px,
        "height_px": res.height_px,
        "bytes": res.bytes,
    });
    Ok(json_output(&summary, false))
}

fn main() -> ExitCode {
    match run() {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parser_basic_and_quoted() {
        let text = "a,b\n1,2\n\"x,y\",3\n\"he said \"\"hi\"\"\",4\n";
        let rows = parse_csv_text(text);
        assert_eq!(rows, vec![
            vec!["a".to_string(), "b".to_string()],
            vec!["1".to_string(), "2".to_string()],
            vec!["x,y".to_string(), "3".to_string()],
            vec!["he said \"hi\"".to_string(), "4".to_string()],
        ]);
    }

    #[test]
    fn csv_parser_embedded_newline() {
        let text = "a,b\n\"line1\nline2\",x\n";
        let rows = parse_csv_text(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0], "line1\nline2");
    }

    #[test]
    fn csv_parser_crlf_and_trailing_newline() {
        let text = "a,b\r\n1,2\r\n3,4\r\n";
        let rows = parse_csv_text(text);
        assert_eq!(rows, vec![
            vec!["a".to_string(), "b".to_string()],
            vec!["1".to_string(), "2".to_string()],
            vec!["3".to_string(), "4".to_string()],
        ]);
    }

    #[test]
    fn numeric_column_parsing() {
        let data = CsvData {
            header: vec!["v".to_string()],
            rows: vec![
                vec!["1.5".to_string()],
                vec!["".to_string()],
                vec!["2.5".to_string()],
            ],
        };
        let out = numeric_column(&data, "v").unwrap().unwrap();
        assert_eq!(out, vec![Some(1.5), None, Some(2.5)]);
    }

    #[test]
    fn numeric_column_rejects_all_text() {
        let data = CsvData {
            header: vec!["s".to_string()],
            rows: vec![vec!["abc".to_string()], vec!["def".to_string()]],
        };
        assert!(numeric_column(&data, "s").unwrap().is_none());
    }

    #[test]
    fn select_ids_parsing() {
        let sel = select_ids(Some("0, 2,4 ,2")).unwrap().unwrap();
        let ids: Vec<u64> = sel.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![0, 2, 4]);
        assert!(select_ids(Some("")).is_err());
        assert!(select_ids(Some("x")).is_err());
        assert!(select_ids(None).unwrap().is_none());
    }

    #[test]
    fn num_helper_handles_non_finite() {
        assert_eq!(num(f64::NAN), serde_json::Value::Null);
        assert_eq!(num(f64::INFINITY), serde_json::Value::Null);
        assert_eq!(num(1.5), serde_json::json!(1.5));
    }

    #[test]
    fn normalize_path_collapses_parent_and_current_dirs() {
        assert_eq!(
            normalize_path(Path::new("/tmp/work/sub/../data/./sample.csv")),
            PathBuf::from("/tmp/work/data/sample.csv")
        );
        assert_eq!(
            normalize_path(Path::new("./../data/sample.csv")),
            PathBuf::from("../data/sample.csv")
        );
        assert_eq!(normalize_path(Path::new(".")), PathBuf::from("."));
    }

    #[test]
    fn summarize_row_states_handles_array_and_object_shapes() {
        let dense = serde_json::json!([
            { "selected": true, "excluded": false, "hidden": false, "labeled": true },
            { "selected": false, "excluded": true, "hidden": true, "labeled": false },
            { "selected": true, "excluded": false, "hidden": true, "labeled": true }
        ]);
        assert_eq!(
            summarize_row_states(Some(&dense)).unwrap(),
            WorkspaceRowStateCounts {
                selected: 2,
                excluded: 1,
                hidden: 2,
                labeled: 2,
            }
        );

        let sparse = serde_json::json!({
            "selected": [0, 2],
            "excluded": [1],
            "hidden": [1, 2],
            "labeled": [0, 2]
        });
        assert_eq!(
            summarize_row_states(Some(&sparse)).unwrap(),
            WorkspaceRowStateCounts {
                selected: 2,
                excluded: 1,
                hidden: 2,
                labeled: 2,
            }
        );

        assert!(summarize_row_states(Some(&serde_json::json!("bad"))).is_err());
    }

    #[test]
    fn graph_image_infers_format_from_extension_and_respects_explicit_override() {
        use leap_plot::export::ExportFormat;

        assert_eq!(
            resolve_graph_image_format(None, Path::new("plot.svg")).unwrap(),
            ExportFormat::Svg
        );
        assert_eq!(
            resolve_graph_image_format(None, Path::new("PLOT.SVG")).unwrap(),
            ExportFormat::Svg
        );
        assert_eq!(
            resolve_graph_image_format(None, Path::new("plot.png")).unwrap(),
            ExportFormat::Png
        );
        assert_eq!(
            resolve_graph_image_format(None, Path::new("plot.out")).unwrap(),
            ExportFormat::Png
        );
        assert_eq!(
            resolve_graph_image_format(Some("png"), Path::new("plot.svg")).unwrap(),
            ExportFormat::Png
        );
        assert_eq!(
            resolve_graph_image_format(Some("svg"), Path::new("plot.png")).unwrap(),
            ExportFormat::Svg
        );
        assert!(resolve_graph_image_format(Some("bmp"), Path::new("plot.svg")).is_err());
    }

    #[test]
    fn graph_image_exports_inferred_svg_and_png_via_columnar_table() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("xy.csv");
        std::fs::write(&csv, "x,y\n1.0,2.0\n2.0,4.5\n3.0,5.5\n4.0,8.0\n").unwrap();

        let svg_out = dir.path().join("scatter.svg");
        let svg_json = cmd_graph_image(
            &csv,
            "scatter",
            Some("x"),
            Some("y"),
            None,
            16,
            None,
            640,
            400,
            1,
            "light",
            &svg_out,
            Some("1,2"),
        )
        .unwrap();
        let svg_meta: serde_json::Value = serde_json::from_str(&svg_json).unwrap();
        assert_eq!(svg_meta["format"], "svg");
        let svg_text = std::fs::read_to_string(&svg_out).unwrap();
        assert!(svg_text.starts_with("<svg"));

        let png_out = dir.path().join("scatter.png");
        let png_json = cmd_graph_image(
            &csv,
            "scatter",
            Some("x"),
            Some("y"),
            None,
            16,
            None,
            640,
            400,
            1,
            "dark",
            &png_out,
            None,
        )
        .unwrap();
        let png_meta: serde_json::Value = serde_json::from_str(&png_json).unwrap();
        assert_eq!(png_meta["format"], "png");
        let png_bytes = std::fs::read(&png_out).unwrap();
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");
    }
}
