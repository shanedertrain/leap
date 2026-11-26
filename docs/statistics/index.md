# Core Statistical Analyses — LEAP

LEAP (Linked Exploratory Analysis & Plotting, GPL-3.0-or-later) ships five core statistics platforms, all launched from the Launch Dialog (the analyses menu and keyboard shortcuts) and rendered as floating, linked report windows with collapsible outlines.

![Launch Dialog](../assets/screenshots/22_launch_dialog.png)

![Tiled reports with brushing](../assets/screenshots/06_tiled_reports_brushing.png)

## Platforms

| Platform | Hotkey | Required roles | Optional roles | Modeling type |
|---|---|---|---|---|
| Distribution (Ctrl+D) | `Ctrl+D` | Y, Response | Weight, Freq | Continuous |
| Fit Y by X (Ctrl+F) | `Ctrl+F` | Y, Response; X, Factor | By, Weight, Freq | Continuous (Y and X) |
| Fit Model (Ctrl+M) | `Ctrl+M` | Y, Response (multiple); X, Factor (multiple) | By, Weight, Freq | Continuous; binary/count Y |
| Multivariate (Ctrl+Alt+M) | `Ctrl+Alt+M` | Y, Response (≥ 2 columns) | By, Weight, Freq | Continuous |
| Contingency (Ctrl+Alt+C) | `Ctrl+Alt+C` | Y, Response; X, Factor | By, Weight, Freq | Nominal / Ordinal |

## Shared workflow

1. Press the platform hotkey to open the Launch Dialog.
2. The dialog shows the platform selector, a left column picker with modeling-type badges (continuous / ordinal / nominal) and a search filter, and right-side role drop-zones.
3. Click a role zone to activate it, then click columns in the picker to assign them. A column may occupy at most one zone at a time. Single zones (Y in Distribution/Fit Y by X/Contingency, Weight, Freq) replace the existing assignment; multi zones (Y for Fit Model/Multivariate, X for Fit Model, By) accumulate.
4. Fix the validation message (`Required: X, Y`) until the Run button is enabled; use Recall / Clear / Cancel to manage the dialog.
5. Run opens a floating, collapsible report window wired to the data table: hidden rows are omitted from visuals, selections are brushed/linked across report windows, and the `...` menu exposes section-scoped actions (`Toggle CI/PI`, `Save Residuals`, `Save Script to Table`, `Export SVG`, `Export JSON`).

## Linked brushing & exclusions

Report windows share the app's `SelectionSet` and row state. Brushing inside any scatter plot replaces the current selection (dots are drawn as unselected in the background color and selected in the accent color). Rows flagged hidden are omitted from all rendered visuals. Clicking a plot with no drag clears the selection. Exclusions are honored by launching a platform again, not by editing the window.

## Screenshots

![Launch Dialog](../assets/screenshots/22_launch_dialog.png)

![Tiled reports, brushing](../assets/screenshots/06_tiled_reports_brushing.png)

## See also

- [Distribution](distribution.md)
- [Fit Y by X](fit-y-by-x.md)
- [Fit Model](fit-model.md)
- [Multivariate](multivariate.md)
- [Contingency](contingency.md)
