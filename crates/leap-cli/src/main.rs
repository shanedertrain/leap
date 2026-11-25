//! Leap CLI — offline statistical analysis command line (GPL-3.0-or-later).
//!
//! Subcommands:
//! - `leap inspect <file>`            — CSV/Parquet summary JSON
//! - `leap fit-ols <file> --y <col> --x <col1,col2> [--selected <ids>] [--json]`
//! - `leap export-svg <file> --x <col> --y <col> --out <file.svg> [--selected <ids>]`
//! - `leap project save <input> --out <proj.leap>`
//! - `leap project open <proj.leap>`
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
use leap_data::io::{export_csv, import_csv, import_parquet, ImportOutcome};
use leap_data::project::{Project, ProjectStore};
use leap_stats::descriptives::{descriptives, SeriesPoint};
use leap_stats::diagnostics::{residual_diagnostics, DiagnosticsInput};
use leap_stats::ols::{fit_ols, Basis, OlsSpec};
use leap_stats::profiler::{even_grid, OlsProfileModel, PredictorSpec};
use leap_plot::svg::{render_to_file, PlotPoint, SvgOptions};

#[derive(Parser)]
#[command(name = "leap", version, about = "Leap — offline statistical analysis CLI")]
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
