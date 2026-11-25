//! LEAP — Linked Exploratory Analysis & Plotting (GPL-3.0-or-later).
//!
//! Subcommands (G3):
//! - `leap inspect <file>`            — CSV/Parquet summary JSON
//! - `leap fit-ols <file> --y <col> --x <col1,col2> [--selected <ids>] [--json]`
//! - `leap export-svg <file> --x <col> --y <col> --out <file.svg> [--selected <ids>]`
//! - `leap project save <input> --out <proj.leap>`
//! - `leap project open <proj.leap>`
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
use leap_plot::svg::{
    compute_histogram, render_histogram_svg, render_svg, render_to_file, write_svg_file,
    HistogramValue, PlotPoint, SvgOptions,
};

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
// Main
// ---------------------------------------------------------------------------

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
    }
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
}
