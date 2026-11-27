//! Universal deterministic 2D plot scene renderer for SVG and high-DPI PNG export
//! (GPL-3.0-or-later).
//!
//! Clean-room implementation (ADR-0006): zero external runtime binaries, zero
//! system font dependencies, zero network crates. Every LEAP plot family builds
//! a [`PlotScene`] once and exports either publication-grade vector SVG
//! ([`PlotScene::to_svg`]) or crisp anti-aliased high-DPI PNG
//! ([`PlotScene::to_png`]) from the exact same geometry.

use std::fmt::Write as FmtWrite;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Maximum raster dimension in pixels along either axis (prevents accidental OOM).
const MAX_RASTER_DIM: u32 = 8192;

/// Errors returned during scene rendering or file export.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("no finite data points to render")]
    EmptyData,
    #[error("invalid export dimensions: {0}")]
    InvalidDimensions(String),
    #[error("PNG encoding error: {0}")]
    Png(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Output image format for universal plot export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    #[default]
    Svg,
    Png,
}

impl ExportFormat {
    /// Parse a format string (`"svg"` or `"png"`, case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "svg" => Some(Self::Svg),
            "png" => Some(Self::Png),
            _ => None,
        }
    }

    /// Canonical lowercase file extension without leading dot.
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
        }
    }
}

/// Visual theme for exported charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlotTheme {
    #[default]
    Light,
    Dark,
}

impl PlotTheme {
    /// Parse `"light"` or `"dark"` (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// Export options shared across GUI dialogs, CLI commands, and MCP tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOptions {
    pub width: u32,
    pub height: u32,
    /// Raster scale factor (`1`..=`4`) applied for PNG exports.
    pub scale: u32,
    pub theme: PlotTheme,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            width: 900,
            height: 560,
            scale: 2,
            theme: PlotTheme::Light,
        }
    }
}

/// Metadata reported after writing an exported plot image to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOutcome {
    pub format: ExportFormat,
    pub width_px: u32,
    pub height_px: u32,
    pub bytes: usize,
}

/// Straight-alpha RGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    #[must_use]
    pub fn svg_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    #[must_use]
    pub fn svg_opacity(self) -> f64 {
        f64::from(self.a) / 255.0
    }
}

/// Theme-aware color palette for deterministic exported charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlotPalette {
    pub bg: Rgba,
    pub plot_bg: Rgba,
    pub border: Rgba,
    pub grid: Rgba,
    pub axis: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub primary: Rgba,
    pub accent: Rgba,
    pub green: Rgba,
    pub violet: Rgba,
    pub danger: Rgba,
    pub series: [Rgba; 6],
}

impl PlotPalette {
    #[must_use]
    pub const fn for_theme(theme: PlotTheme) -> Self {
        match theme {
            PlotTheme::Light => Self {
                bg: Rgba::rgb(0xff, 0xff, 0xff),
                plot_bg: Rgba::rgb(0xfa, 0xfb, 0xfd),
                border: Rgba::rgb(0xd0, 0xd7, 0xde),
                grid: Rgba::rgb(0xe8, 0xec, 0xf1),
                axis: Rgba::rgb(0x47, 0x55, 0x69),
                text: Rgba::rgb(0x1f, 0x29, 0x37),
                muted: Rgba::rgb(0x64, 0x74, 0x8b),
                primary: Rgba::rgb(0x4a, 0x7b, 0xbb),
                accent: Rgba::rgb(0xe3, 0x6b, 0x2c),
                green: Rgba::rgb(0x2e, 0x8b, 0x57),
                violet: Rgba::rgb(0x8a, 0x5a, 0xd9),
                danger: Rgba::rgb(0xd9, 0x3d, 0x2c),
                series: [
                    Rgba::rgb(0x2a, 0x9d, 0x8f),
                    Rgba::rgb(0xe9, 0xa1, 0x3b),
                    Rgba::rgb(0x7b, 0x61, 0xff),
                    Rgba::rgb(0x3f, 0x8f, 0xb8),
                    Rgba::rgb(0xc7, 0x69, 0x8e),
                    Rgba::rgb(0x68, 0x9e, 0x4f),
                ],
            },
            PlotTheme::Dark => Self {
                bg: Rgba::rgb(0x16, 0x1b, 0x22),
                plot_bg: Rgba::rgb(0x1d, 0x24, 0x2e),
                border: Rgba::rgb(0x3b, 0x45, 0x54),
                grid: Rgba::rgb(0x2a, 0x33, 0x42),
                axis: Rgba::rgb(0x9a, 0xa7, 0xb8),
                text: Rgba::rgb(0xe6, 0xed, 0xf3),
                muted: Rgba::rgb(0x8b, 0x94, 0x9e),
                primary: Rgba::rgb(0x6e, 0xa2, 0xd8),
                accent: Rgba::rgb(0xf0, 0x7f, 0x42),
                green: Rgba::rgb(0x45, 0xb8, 0x77),
                violet: Rgba::rgb(0xa7, 0x84, 0xf2),
                danger: Rgba::rgb(0xef, 0x58, 0x4a),
                series: [
                    Rgba::rgb(0x3d, 0xc2, 0xb2),
                    Rgba::rgb(0xf2, 0xb4, 0x52),
                    Rgba::rgb(0x9b, 0x87, 0xff),
                    Rgba::rgb(0x5c, 0xb3, 0xe0),
                    Rgba::rgb(0xe0, 0x80, 0xa6),
                    Rgba::rgb(0x82, 0xc2, 0x65),
                ],
            },
        }
    }
}

/// Horizontal text alignment anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAnchor {
    Start,
    Middle,
    End,
}

/// One legend entry rendered in the upper-right corner of a chart frame.
#[derive(Debug, Clone, PartialEq)]
pub struct LegendItem {
    pub label: String,
    pub color: Rgba,
    pub kind: LegendKind,
}

/// Legend swatch shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegendKind {
    Dot,
    Line,
    Box,
}

/// Low-level 2D vector drawing primitive shared by SVG and PNG backends.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    },
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: Rgba,
        width: f64,
        dashed: bool,
    },
    Polyline {
        points: Vec<(f64, f64)>,
        color: Rgba,
        width: f64,
        dashed: bool,
    },
    Polygon {
        points: Vec<(f64, f64)>,
        fill: Rgba,
        stroke: Option<(Rgba, f64)>,
    },
    Circle {
        cx: f64,
        cy: f64,
        r: f64,
        fill: Rgba,
        stroke: Option<(Rgba, f64)>,
    },
    Plus {
        cx: f64,
        cy: f64,
        r: f64,
        color: Rgba,
        width: f64,
    },
    Text {
        x: f64,
        y: f64,
        text: String,
        size: f64,
        color: Rgba,
        anchor: TextAnchor,
        bold: bool,
        vertical: bool,
    },
    ClipPush {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    },
    ClipPop,
    /// Pre-rasterized straight-alpha RGBA8 image composited into `(x, y, w, h)`
    /// in scene coordinates.
    RasterImage {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        img_w: u32,
        img_h: u32,
        rgba: Vec<u8>,
    },
}

/// Backend-neutral 2D plot scene that compiles identically to SVG and PNG.
#[derive(Debug, Clone)]
pub struct PlotScene {
    pub width: u32,
    pub height: u32,
    pub palette: PlotPalette,
    pub commands: Vec<DrawCmd>,
}

impl PlotScene {
    /// Create a blank scene filled with the theme background.
    #[must_use]
    pub fn new(width: u32, height: u32, theme: PlotTheme) -> Self {
        let width = width.max(64);
        let height = height.max(64);
        let palette = PlotPalette::for_theme(theme);
        let mut scene = Self {
            width,
            height,
            palette,
            commands: Vec::with_capacity(256),
        };
        scene.push_rect(0.0, 0.0, f64::from(width), f64::from(height), Some(palette.bg), None);
        scene
    }

    pub fn push(&mut self, cmd: DrawCmd) {
        self.commands.push(cmd);
    }

    pub fn push_rect(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    ) {
        self.commands.push(DrawCmd::Rect {
            x,
            y,
            w,
            h,
            fill,
            stroke,
        });
    }

    pub fn push_line(
        &mut self,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: Rgba,
        width: f64,
        dashed: bool,
    ) {
        self.commands.push(DrawCmd::Line {
            x1,
            y1,
            x2,
            y2,
            color,
            width,
            dashed,
        });
    }

    pub fn push_polyline(
        &mut self,
        points: Vec<(f64, f64)>,
        color: Rgba,
        width: f64,
        dashed: bool,
    ) {
        if points.len() >= 2 {
            self.commands.push(DrawCmd::Polyline {
                points,
                color,
                width,
                dashed,
            });
        }
    }

    pub fn push_polygon(&mut self, points: Vec<(f64, f64)>, fill: Rgba, stroke: Option<(Rgba, f64)>) {
        if points.len() >= 3 {
            self.commands.push(DrawCmd::Polygon {
                points,
                fill,
                stroke,
            });
        }
    }

    pub fn push_circle(&mut self, cx: f64, cy: f64, r: f64, fill: Rgba, stroke: Option<(Rgba, f64)>) {
        self.commands.push(DrawCmd::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
        });
    }

    pub fn push_plus(&mut self, cx: f64, cy: f64, r: f64, color: Rgba, width: f64) {
        self.commands.push(DrawCmd::Plus {
            cx,
            cy,
            r,
            color,
            width,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_text(
        &mut self,
        x: f64,
        y: f64,
        text: impl Into<String>,
        size: f64,
        color: Rgba,
        anchor: TextAnchor,
        bold: bool,
        vertical: bool,
    ) {
        self.commands.push(DrawCmd::Text {
            x,
            y,
            text: text.into(),
            size,
            color,
            anchor,
            bold,
            vertical,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_raster_image(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        img_w: u32,
        img_h: u32,
        rgba: Vec<u8>,
    ) {
        self.commands.push(DrawCmd::RasterImage {
            x,
            y,
            w,
            h,
            img_w,
            img_h,
            rgba,
        });
    }

    #[must_use]
    fn is_dark_theme(&self) -> bool {
        let sum = u16::from(self.palette.bg.r)
            + u16::from(self.palette.bg.g)
            + u16::from(self.palette.bg.b);
        sum < 384
    }

    /// Emit deterministic, publication-grade vector SVG XML.
    #[must_use]
    pub fn to_svg(&self) -> String {
        let mut defs = String::new();
        let mut body = String::with_capacity(self.commands.len() * 64);
        let mut clip_counter = 0usize;

        for cmd in &self.commands {
            match cmd {
                DrawCmd::ClipPush { x, y, w, h } => {
                    clip_counter += 1;
                    let id = format!("clip{clip_counter}");
                    let _ = write!(
                        defs,
                        "<clipPath id=\"{id}\"><rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\"/></clipPath>"
                    );
                    let _ = write!(body, "<g clip-path=\"url(#{id})\">");
                }
                DrawCmd::ClipPop => {
                    body.push_str("</g>");
                }
                DrawCmd::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                } => {
                    let _ = write!(
                        body,
                        "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\""
                    );
                    write_svg_fill(&mut body, *fill);
                    write_svg_stroke(&mut body, *stroke, false);
                    body.push_str("/>\n");
                }
                DrawCmd::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    color,
                    width,
                    dashed,
                } => {
                    let _ = write!(
                        body,
                        "<line x1=\"{x1:.2}\" y1=\"{y1:.2}\" x2=\"{x2:.2}\" y2=\"{y2:.2}\""
                    );
                    write_svg_stroke(&mut body, Some((*color, *width)), *dashed);
                    body.push_str("/>\n");
                }
                DrawCmd::Polyline {
                    points,
                    color,
                    width,
                    dashed,
                } => {
                    body.push_str("<polyline fill=\"none\" points=\"");
                    for (i, (px, py)) in points.iter().enumerate() {
                        if i > 0 {
                            body.push(' ');
                        }
                        let _ = write!(body, "{px:.2},{py:.2}");
                    }
                    body.push('"');
                    write_svg_stroke(&mut body, Some((*color, *width)), *dashed);
                    body.push_str(" stroke-linejoin=\"round\" stroke-linecap=\"round\"/>\n");
                }
                DrawCmd::Polygon {
                    points,
                    fill,
                    stroke,
                } => {
                    body.push_str("<polygon points=\"");
                    for (i, (px, py)) in points.iter().enumerate() {
                        if i > 0 {
                            body.push(' ');
                        }
                        let _ = write!(body, "{px:.2},{py:.2}");
                    }
                    body.push('"');
                    write_svg_fill(&mut body, Some(*fill));
                    write_svg_stroke(&mut body, *stroke, false);
                    body.push_str("/>\n");
                }
                DrawCmd::Circle {
                    cx,
                    cy,
                    r,
                    fill,
                    stroke,
                } => {
                    let _ = write!(
                        body,
                        "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{r:.2}\""
                    );
                    write_svg_fill(&mut body, Some(*fill));
                    write_svg_stroke(&mut body, *stroke, false);
                    body.push_str("/>\n");
                }
                DrawCmd::Plus {
                    cx,
                    cy,
                    r,
                    color,
                    width,
                } => {
                    let _ = write!(
                        body,
                        "<line x1=\"{:.2}\" y1=\"{cy:.2}\" x2=\"{:.2}\" y2=\"{cy:.2}\"",
                        cx - r,
                        cx + r
                    );
                    write_svg_stroke(&mut body, Some((*color, *width)), false);
                    body.push_str("/>\n");
                    let _ = write!(
                        body,
                        "<line x1=\"{cx:.2}\" y1=\"{:.2}\" x2=\"{cx:.2}\" y2=\"{:.2}\"",
                        cy - r,
                        cy + r
                    );
                    write_svg_stroke(&mut body, Some((*color, *width)), false);
                    body.push_str("/>\n");
                }
                DrawCmd::Text {
                    x,
                    y,
                    text,
                    size,
                    color,
                    anchor,
                    bold,
                    vertical,
                } => {
                    let anchor_str = match anchor {
                        TextAnchor::Start => "start",
                        TextAnchor::Middle => "middle",
                        TextAnchor::End => "end",
                    };
                    let weight = if *bold { " font-weight=\"600\"" } else { "" };
                    let transform = if *vertical {
                        format!(" transform=\"rotate(-90 {x:.2} {y:.2})\"")
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        body,
                        "<text x=\"{x:.2}\" y=\"{y:.2}\" font-family=\"Inter, system-ui, -apple-system, Segoe UI, sans-serif\" font-size=\"{size:.1}\"{weight} text-anchor=\"{anchor_str}\" dominant-baseline=\"central\" fill=\"{}\"{transform}>{}</text>\n",
                        color.svg_hex(),
                        escape_xml(text)
                    );
                }
                DrawCmd::RasterImage {
                    x,
                    y,
                    w,
                    h,
                    img_w,
                    img_h,
                    rgba,
                } => {
                    if *img_w > 0
                        && *img_h > 0
                        && let Ok(png_bytes) = crate::lod::encode_rgba_png(rgba, *img_w, *img_h)
                    {
                        let b64 = crate::lod::encode_base64(&png_bytes);
                        let _ = write!(
                            body,
                            "<image x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" preserveAspectRatio=\"none\" href=\"data:image/png;base64,{b64}\"/>\n"
                        );
                    }
                }
            }
        }

        let mut out = String::with_capacity(defs.len() + body.len() + 256);
        let _ = write!(
            out,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">\n",
            self.width, self.height, self.width, self.height
        );
        if !defs.is_empty() {
            let _ = write!(out, "<defs>{defs}</defs>\n");
        }
        out.push_str(&body);
        out.push_str("</svg>\n");
        out
    }

    /// Rasterize this scene to deterministic high-DPI RGBA PNG bytes at `scale` (`1`..=`4`).
    ///
    /// # Errors
    /// Returns [`ExportError::InvalidDimensions`] if the scaled image exceeds
    /// [`MAX_RASTER_DIM`] on either side, or [`ExportError::Png`] on encoder error.
    pub fn to_png(&self, scale: u32) -> Result<Vec<u8>, ExportError> {
        let scale = scale.clamp(1, 4);
        let w = self
            .width
            .checked_mul(scale)
            .ok_or_else(|| ExportError::InvalidDimensions("width overflow".into()))?;
        let h = self
            .height
            .checked_mul(scale)
            .ok_or_else(|| ExportError::InvalidDimensions("height overflow".into()))?;
        if w == 0 || h == 0 || w > MAX_RASTER_DIM || h > MAX_RASTER_DIM {
            return Err(ExportError::InvalidDimensions(format!(
                "{w}x{h} exceeds max {MAX_RASTER_DIM}x{MAX_RASTER_DIM}"
            )));
        }
        let s = f64::from(scale);
        let mut fb = Framebuffer::new(w, h, self.palette.bg);

        for cmd in &self.commands {
            match cmd {
                DrawCmd::ClipPush { x, y, w, h } => {
                    fb.push_clip(*x * s, *y * s, *w * s, *h * s);
                }
                DrawCmd::ClipPop => fb.pop_clip(),
                DrawCmd::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                } => {
                    let (sx, sy, sw, sh) = (*x * s, *y * s, *w * s, *h * s);
                    if let Some(c) = *fill {
                        fb.fill_rect(sx, sy, sw, sh, c);
                    }
                    if let Some((c, lw)) = *stroke {
                        let t = (lw * s).max(1.0);
                        fb.draw_line(sx, sy, sx + sw, sy, c, t, false);
                        fb.draw_line(sx + sw, sy, sx + sw, sy + sh, c, t, false);
                        fb.draw_line(sx + sw, sy + sh, sx, sy + sh, c, t, false);
                        fb.draw_line(sx, sy + sh, sx, sy, c, t, false);
                    }
                }
                DrawCmd::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    color,
                    width,
                    dashed,
                } => {
                    fb.draw_line(
                        *x1 * s,
                        *y1 * s,
                        *x2 * s,
                        *y2 * s,
                        *color,
                        (*width * s).max(1.0),
                        *dashed,
                    );
                }
                DrawCmd::Polyline {
                    points,
                    color,
                    width,
                    dashed,
                } => {
                    let t = (*width * s).max(1.0);
                    for pair in points.windows(2) {
                        fb.draw_line(
                            pair[0].0 * s,
                            pair[0].1 * s,
                            pair[1].0 * s,
                            pair[1].1 * s,
                            *color,
                            t,
                            *dashed,
                        );
                    }
                }
                DrawCmd::Polygon {
                    points,
                    fill,
                    stroke,
                } => {
                    let scaled: Vec<(f64, f64)> =
                        points.iter().map(|&(px, py)| (px * s, py * s)).collect();
                    fb.fill_polygon(&scaled, *fill);
                    if let Some((c, lw)) = *stroke {
                        let t = (lw * s).max(1.0);
                        for i in 0..scaled.len() {
                            let a = scaled[i];
                            let b = scaled[(i + 1) % scaled.len()];
                            fb.draw_line(a.0, a.1, b.0, b.1, c, t, false);
                        }
                    }
                }
                DrawCmd::Circle {
                    cx,
                    cy,
                    r,
                    fill,
                    stroke,
                } => {
                    let scx = *cx * s;
                    let scy = *cy * s;
                    let sr = (*r * s).max(1.0);
                    fb.fill_circle(scx, scy, sr, *fill);
                    if let Some((c, lw)) = *stroke {
                        fb.stroke_circle(scx, scy, sr, c, (lw * s).max(1.0));
                    }
                }
                DrawCmd::Plus {
                    cx,
                    cy,
                    r,
                    color,
                    width,
                } => {
                    let scx = *cx * s;
                    let scy = *cy * s;
                    let sr = (*r * s).max(2.0);
                    let t = (*width * s).max(1.0);
                    fb.draw_line(scx - sr, scy, scx + sr, scy, *color, t, false);
                    fb.draw_line(scx, scy - sr, scx, scy + sr, *color, t, false);
                }
                DrawCmd::Text {
                    x,
                    y,
                    text,
                    size,
                    color,
                    anchor,
                    bold,
                    vertical,
                } => {
                    fb.draw_text(
                        *x * s,
                        *y * s,
                        text,
                        *size * s,
                        *color,
                        *anchor,
                        *bold,
                        *vertical,
                    );
                }
                DrawCmd::RasterImage {
                    x,
                    y,
                    w,
                    h,
                    img_w,
                    img_h,
                    rgba,
                } => {
                    fb.blit_rgba(*x * s, *y * s, *w * s, *h * s, *img_w, *img_h, rgba);
                }
            }
        }

        fb.encode_png()
    }
}

/// Write a [`PlotScene`] to disk as SVG or PNG and return output dimensions and size.
///
/// # Errors
/// Returns [`ExportError`] if parent directory creation, rasterization, or file
/// write fails.
pub fn write_scene_file(
    path: &Path,
    scene: &PlotScene,
    format: ExportFormat,
    scale: u32,
) -> Result<ExportOutcome, ExportError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    match format {
        ExportFormat::Svg => {
            let svg = scene.to_svg();
            let bytes = svg.len();
            std::fs::write(path, svg)?;
            Ok(ExportOutcome {
                format,
                width_px: scene.width,
                height_px: scene.height,
                bytes,
            })
        }
        ExportFormat::Png => {
            let scale = scale.clamp(1, 4);
            let png_bytes = scene.to_png(scale)?;
            let bytes = png_bytes.len();
            std::fs::write(path, &png_bytes)?;
            Ok(ExportOutcome {
                format,
                width_px: scene.width * scale,
                height_px: scene.height * scale,
                bytes,
            })
        }
    }
}

// ── Cartesian chart frame builder ───────────────────────────────────────────

/// Coordinate mapping & axis scaffolding for a 2D cartesian chart inside a [`PlotScene`].
#[derive(Debug, Clone)]
pub struct ChartFrame {
    pub plot_x: f64,
    pub plot_y: f64,
    pub plot_w: f64,
    pub plot_h: f64,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

/// Configuration for one cartesian panel.
#[derive(Debug, Clone)]
pub struct FrameConfig {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub title: String,
    pub x_label: String,
    pub y_label: String,
    pub x_range: (f64, f64),
    pub y_range: (f64, f64),
    pub x_categories: Option<Vec<String>>,
    pub y_categories: Option<Vec<String>>,
    pub compact: bool,
}

impl ChartFrame {
    /// Draw frame background, gridlines, axes, ticks, title, and labels onto `scene`.
    #[must_use]
    pub fn begin(scene: &mut PlotScene, cfg: &FrameConfig) -> Self {
        let pal = scene.palette;
        let pad_left = if cfg.compact { 54.0 } else { 72.0 };
        let pad_right = if cfg.compact { 16.0 } else { 24.0 };
        let pad_top = if cfg.title.is_empty() {
            16.0
        } else if cfg.compact {
            30.0
        } else {
            42.0
        };
        let pad_bottom = if cfg.compact { 40.0 } else { 54.0 };

        let plot_x = cfg.x + pad_left;
        let plot_y = cfg.y + pad_top;
        let plot_w = (cfg.w - pad_left - pad_right).max(32.0);
        let plot_h = (cfg.h - pad_top - pad_bottom).max(32.0);

        let (x_min, x_max) = normalize_range(cfg.x_range.0, cfg.x_range.1);
        let (y_min, y_max) = normalize_range(cfg.y_range.0, cfg.y_range.1);

        let frame = Self {
            plot_x,
            plot_y,
            plot_w,
            plot_h,
            x_min,
            x_max,
            y_min,
            y_max,
        };

        // Title.
        if !cfg.title.is_empty() {
            let title_size = if cfg.compact { 12.0 } else { 15.0 };
            scene.push_text(
                cfg.x + cfg.w * 0.5,
                cfg.y + pad_top * 0.5,
                &cfg.title,
                title_size,
                pal.text,
                TextAnchor::Middle,
                true,
                false,
            );
        }

        // Plot interior background & border.
        scene.push_rect(
            plot_x,
            plot_y,
            plot_w,
            plot_h,
            Some(pal.plot_bg),
            Some((pal.border, 1.0)),
        );

        let tick_size = if cfg.compact { 9.5 } else { 11.0 };

        // X grid & ticks.
        if let Some(ref cats) = cfg.x_categories {
            for (i, label) in cats.iter().enumerate() {
                let px = frame.map_x(i as f64);
                if px >= plot_x - 1.0 && px <= plot_x + plot_w + 1.0 {
                    scene.push_line(px, plot_y, px, plot_y + plot_h, pal.grid, 1.0, false);
                    scene.push_line(px, plot_y + plot_h, px, plot_y + plot_h + 4.0, pal.axis, 1.0, false);
                    let short = truncate_label(label, 14);
                    scene.push_text(
                        px,
                        plot_y + plot_h + 14.0,
                        short,
                        tick_size,
                        pal.muted,
                        TextAnchor::Middle,
                        false,
                        false,
                    );
                }
            }
        } else {
            let x_ticks = nice_ticks(x_min, x_max, if cfg.compact { 4 } else { 6 });
            for tick in x_ticks {
                let px = frame.map_x(tick);
                if px >= plot_x - 0.5 && px <= plot_x + plot_w + 0.5 {
                    scene.push_line(px, plot_y, px, plot_y + plot_h, pal.grid, 1.0, false);
                    scene.push_line(px, plot_y + plot_h, px, plot_y + plot_h + 4.0, pal.axis, 1.0, false);
                    scene.push_text(
                        px,
                        plot_y + plot_h + 14.0,
                        format_tick(tick),
                        tick_size,
                        pal.muted,
                        TextAnchor::Middle,
                        false,
                        false,
                    );
                }
            }
        }

        // Y grid & ticks.
        if let Some(ref cats) = cfg.y_categories {
            for (i, label) in cats.iter().enumerate() {
                let py = frame.map_y(i as f64);
                if py >= plot_y - 1.0 && py <= plot_y + plot_h + 1.0 {
                    scene.push_line(plot_x, py, plot_x + plot_w, py, pal.grid, 1.0, false);
                    scene.push_line(plot_x - 4.0, py, plot_x, py, pal.axis, 1.0, false);
                    scene.push_text(
                        plot_x - 8.0,
                        py,
                        truncate_label(label, 12),
                        tick_size,
                        pal.muted,
                        TextAnchor::End,
                        false,
                        false,
                    );
                }
            }
        } else {
            let y_ticks = nice_ticks(y_min, y_max, if cfg.compact { 4 } else { 6 });
            for tick in y_ticks {
                let py = frame.map_y(tick);
                if py >= plot_y - 0.5 && py <= plot_y + plot_h + 0.5 {
                    scene.push_line(plot_x, py, plot_x + plot_w, py, pal.grid, 1.0, false);
                    scene.push_line(plot_x - 4.0, py, plot_x, py, pal.axis, 1.0, false);
                    scene.push_text(
                        plot_x - 8.0,
                        py,
                        format_tick(tick),
                        tick_size,
                        pal.muted,
                        TextAnchor::End,
                        false,
                        false,
                    );
                }
            }
        }

        // Axes border lines.
        scene.push_line(plot_x, plot_y + plot_h, plot_x + plot_w, plot_y + plot_h, pal.axis, 1.2, false);
        scene.push_line(plot_x, plot_y, plot_x, plot_y + plot_h, pal.axis, 1.2, false);

        // Axis labels.
        let axis_label_size = if cfg.compact { 10.5 } else { 12.0 };
        if !cfg.x_label.is_empty() {
            scene.push_text(
                plot_x + plot_w * 0.5,
                cfg.y + cfg.h - 14.0,
                &cfg.x_label,
                axis_label_size,
                pal.text,
                TextAnchor::Middle,
                false,
                false,
            );
        }
        if !cfg.y_label.is_empty() {
            scene.push_text(
                cfg.x + 15.0,
                plot_y + plot_h * 0.5,
                &cfg.y_label,
                axis_label_size,
                pal.text,
                TextAnchor::Middle,
                false,
                true,
            );
        }

        frame
    }

    #[must_use]
    pub fn map_x(&self, x: f64) -> f64 {
        let frac = (x - self.x_min) / (self.x_max - self.x_min);
        self.plot_x + frac * self.plot_w
    }

    #[must_use]
    pub fn map_y(&self, y: f64) -> f64 {
        let frac = (y - self.y_min) / (self.y_max - self.y_min);
        self.plot_y + self.plot_h - frac * self.plot_h
    }

    /// Push a clip region covering the interior plot box.
    pub fn push_clip(&self, scene: &mut PlotScene) {
        scene.push(DrawCmd::ClipPush {
            x: self.plot_x,
            y: self.plot_y,
            w: self.plot_w,
            h: self.plot_h,
        });
    }

    pub fn pop_clip(&self, scene: &mut PlotScene) {
        scene.push(DrawCmd::ClipPop);
    }

    pub fn draw_polyline(
        &self,
        scene: &mut PlotScene,
        pts: &[(f64, f64)],
        color: Rgba,
        width: f64,
        dashed: bool,
    ) {
        if pts.len() > 20_000 && is_x_monotonic(pts) {
            let pixel_w = (self.plot_w.ceil() as usize).max(1);
            let decimated =
                crate::lod::decimate_line_m4_iter(pts.iter().map(|&(x, y)| [x, y]), pixel_w);
            let mapped: Vec<(f64, f64)> = decimated
                .into_iter()
                .map(|[x, y]| (self.map_x(x), self.map_y(y)))
                .collect();
            scene.push_polyline(mapped, color, width, dashed);
            return;
        }
        let mapped: Vec<(f64, f64)> = pts
            .iter()
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .map(|&(x, y)| (self.map_x(x), self.map_y(y)))
            .collect();
        scene.push_polyline(mapped, color, width, dashed);
    }

    pub fn draw_band(
        &self,
        scene: &mut PlotScene,
        lower: &[(f64, f64)],
        upper: &[(f64, f64)],
        fill: Rgba,
    ) {
        if lower.len() < 2 || upper.len() < 2 {
            return;
        }
        let mut poly: Vec<(f64, f64)> = Vec::with_capacity(lower.len() + upper.len());
        for &(x, y) in upper {
            if x.is_finite() && y.is_finite() {
                poly.push((self.map_x(x), self.map_y(y)));
            }
        }
        for &(x, y) in lower.iter().rev() {
            if x.is_finite() && y.is_finite() {
                poly.push((self.map_x(x), self.map_y(y)));
            }
        }
        scene.push_polygon(poly, fill, None);
    }

    pub fn draw_points(
        &self,
        scene: &mut PlotScene,
        pts: &[(f64, f64)],
        radius: f64,
        fill: Rgba,
        stroke: Option<(Rgba, f64)>,
    ) {
        if pts.len() > crate::lod::DENSE_SCATTER_THRESHOLD {
            self.draw_dense_scatter_iter(
                scene,
                pts.iter().map(|&(x, y)| (x, y, false)),
                fill,
                fill,
            );
            return;
        }
        for &(x, y) in pts {
            if x.is_finite() && y.is_finite() {
                scene.push_circle(self.map_x(x), self.map_y(y), radius, fill, stroke);
            }
        }
    }

    /// Render a dense scatter cloud from an `(x, y, is_selected)` iterator into
    /// a 2D pixel-grid density raster composited inside this frame.
    pub fn draw_dense_scatter_iter<I>(
        &self,
        scene: &mut PlotScene,
        iter: I,
        base_color: Rgba,
        selected_color: Rgba,
    ) where
        I: Iterator<Item = (f64, f64, bool)>,
    {
        let img_w = (self.plot_w.round() as usize).clamp(1, MAX_RASTER_DIM as usize);
        let img_h = (self.plot_h.round() as usize).clamp(1, MAX_RASTER_DIM as usize);
        let grid = crate::lod::bin_scatter_2d_iter(
            iter,
            (self.x_min, self.x_max),
            (self.y_min, self.y_max),
            img_w,
            img_h,
        );
        if grid.total_points == 0 {
            return;
        }
        let rgba = crate::lod::render_density_rgba(
            &grid,
            scene.is_dark_theme(),
            [base_color.r, base_color.g, base_color.b],
            [selected_color.r, selected_color.g, selected_color.b],
        );
        scene.push_raster_image(
            self.plot_x,
            self.plot_y,
            self.plot_w,
            self.plot_h,
            img_w as u32,
            img_h as u32,
            rgba,
        );
    }

    pub fn draw_plus_markers(
        &self,
        scene: &mut PlotScene,
        pts: &[(f64, f64)],
        radius: f64,
        color: Rgba,
        width: f64,
    ) {
        for &(x, y) in pts {
            if x.is_finite() && y.is_finite() {
                scene.push_plus(self.map_x(x), self.map_y(y), radius, color, width);
            }
        }
    }

    /// Draw a bar spanning `[x0, x1]` vertically from `y_base` to `y_top`.
    pub fn draw_bar(
        &self,
        scene: &mut PlotScene,
        x0: f64,
        x1: f64,
        y_base: f64,
        y_top: f64,
        fill: Rgba,
        stroke: Option<(Rgba, f64)>,
    ) {
        let px0 = self.map_x(x0).min(self.map_x(x1));
        let px1 = self.map_x(x0).max(self.map_x(x1));
        let py0 = self.map_y(y_top).min(self.map_y(y_base));
        let py1 = self.map_y(y_top).max(self.map_y(y_base));
        scene.push_rect(px0, py0, (px1 - px0).max(1.0), (py1 - py0).max(1.0), Some(fill), stroke);
    }

    /// Draw a horizontal bar spanning `[x_base, x_end]` centered at `y` with half-height `dy`.
    pub fn draw_hbar(
        &self,
        scene: &mut PlotScene,
        x_base: f64,
        x_end: f64,
        y_center: f64,
        half_y: f64,
        fill: Rgba,
        stroke: Option<(Rgba, f64)>,
    ) {
        let px0 = self.map_x(x_base).min(self.map_x(x_end));
        let px1 = self.map_x(x_base).max(self.map_x(x_end));
        let py0 = self.map_y(y_center + half_y).min(self.map_y(y_center - half_y));
        let py1 = self.map_y(y_center + half_y).max(self.map_y(y_center - half_y));
        scene.push_rect(px0, py0, (px1 - px0).max(1.0), (py1 - py0).max(1.0), Some(fill), stroke);
    }

    /// Draw a vertical box-and-whisker element at `x` with half-width `half_w`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_box_whisker(
        &self,
        scene: &mut PlotScene,
        x: f64,
        half_w: f64,
        min: f64,
        q1: f64,
        med: f64,
        q3: f64,
        max: f64,
        fill: Rgba,
        stroke: Rgba,
    ) {
        let px = self.map_x(x);
        let px0 = self.map_x(x - half_w);
        let px1 = self.map_x(x + half_w);
        let py_min = self.map_y(min);
        let py_q1 = self.map_y(q1);
        let py_med = self.map_y(med);
        let py_q3 = self.map_y(q3);
        let py_max = self.map_y(max);

        // Whiskers & caps.
        scene.push_line(px, py_min, px, py_q1, stroke, 1.5, false);
        scene.push_line(px, py_q3, px, py_max, stroke, 1.5, false);
        let cap = ((px1 - px0) * 0.35).max(4.0);
        scene.push_line(px - cap, py_min, px + cap, py_min, stroke, 1.5, false);
        scene.push_line(px - cap, py_max, px + cap, py_max, stroke, 1.5, false);
        // Box IQR.
        let top = py_q3.min(py_q1);
        let height = (py_q1 - py_q3).abs().max(2.0);
        scene.push_rect(
            px0,
            top,
            (px1 - px0).max(4.0),
            height,
            Some(fill),
            Some((stroke, 1.5)),
        );
        // Median bar.
        scene.push_line(px0, py_med, px1, py_med, stroke, 2.2, false);
    }

    pub fn draw_hline(&self, scene: &mut PlotScene, y: f64, color: Rgba, width: f64, dashed: bool) {
        if y.is_finite() {
            let py = self.map_y(y);
            scene.push_line(self.plot_x, py, self.plot_x + self.plot_w, py, color, width, dashed);
        }
    }

    pub fn draw_vline(&self, scene: &mut PlotScene, x: f64, color: Rgba, width: f64, dashed: bool) {
        if x.is_finite() {
            let px = self.map_x(x);
            scene.push_line(px, self.plot_y, px, self.plot_y + self.plot_h, color, width, dashed);
        }
    }

    pub fn draw_point_label(&self, scene: &mut PlotScene, x: f64, y: f64, label: &str, color: Rgba) {
        if x.is_finite() && y.is_finite() {
            scene.push_text(
                self.map_x(x) + 5.0,
                self.map_y(y) - 6.0,
                label,
                9.5,
                color,
                TextAnchor::Start,
                false,
                false,
            );
        }
    }

    /// Render a compact legend card in the upper-right inside the plot frame.
    pub fn draw_legend(&self, scene: &mut PlotScene, items: &[LegendItem]) {
        if items.is_empty() {
            return;
        }
        let pal = scene.palette;
        let max_chars = items.iter().map(|i| i.label.len()).max().unwrap_or(6).min(24);
        let box_w = (max_chars as f64 * 8.2 + 40.0).clamp(96.0, self.plot_w * 0.48);
        let row_h = 16.0;
        let box_h = items.len() as f64 * row_h + 10.0;
        let lx = self.plot_x + self.plot_w - box_w - 8.0;
        let ly = self.plot_y + 8.0;

        scene.push_rect(
            lx,
            ly,
            box_w,
            box_h,
            Some(pal.bg.with_alpha(225)),
            Some((pal.border, 1.0)),
        );
        for (idx, item) in items.iter().enumerate() {
            let cy = ly + 5.0 + (idx as f64 + 0.5) * row_h;
            match item.kind {
                LegendKind::Dot => scene.push_circle(lx + 12.0, cy, 3.8, item.color, None),
                LegendKind::Line => {
                    scene.push_line(lx + 6.0, cy, lx + 18.0, cy, item.color, 2.2, false)
                }
                LegendKind::Box => {
                    scene.push_rect(lx + 7.0, cy - 4.5, 10.0, 9.0, Some(item.color), None)
                }
            }
            scene.push_text(
                lx + 24.0,
                cy,
                truncate_label(&item.label, 24),
                10.0,
                pal.text,
                TextAnchor::Start,
                false,
                false,
            );
        }
    }
}

/// Compute padded `(min, max)` bounds from finite values.
#[must_use]
pub fn padded_bounds(values: impl IntoIterator<Item = f64>, pad_frac: f64) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for v in values {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    let span = hi - lo;
    if span.abs() < 1e-12 {
        let delta = lo.abs().max(1.0) * 0.1;
        return (lo - delta, hi + delta);
    }
    let pad = span * pad_frac.max(0.0);
    (lo - pad, hi + pad)
}

fn normalize_range(lo: f64, hi: f64) -> (f64, f64) {
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    if (b - a).abs() < 1e-12 {
        (a - 0.5, b + 0.5)
    } else {
        (a, b)
    }
}

fn nice_ticks(min: f64, max: f64, target_count: usize) -> Vec<f64> {
    let span = max - min;
    if !span.is_finite() || span <= 0.0 {
        return vec![min];
    }
    let raw_step = span / target_count.max(2) as f64;
    let mag = 10f64.powf(raw_step.log10().floor());
    let norm = raw_step / mag;
    let nice_mult = if norm <= 1.5 {
        1.0
    } else if norm <= 3.0 {
        2.0
    } else if norm <= 7.0 {
        5.0
    } else {
        10.0
    };
    let step = nice_mult * mag;
    let first = (min / step).ceil() * step;
    let mut ticks = Vec::new();
    let mut cur = first;
    let eps = step * 1e-6;
    while cur <= max + eps && ticks.len() < 16 {
        let val = if cur.abs() < eps { 0.0 } else { cur };
        ticks.push(val);
        cur += step;
    }
    if ticks.is_empty() {
        ticks.push(min);
        ticks.push(max);
    }
    ticks
}

fn format_tick(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let a = v.abs();
    if !(1e-3..1e5).contains(&a) {
        return format!("{v:.2e}");
    }
    let s = if a >= 100.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    };
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('~');
    out
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn write_svg_fill(out: &mut String, fill: Option<Rgba>) {
    match fill {
        None => out.push_str(" fill=\"none\""),
        Some(c) => {
            let _ = write!(out, " fill=\"{}\"", c.svg_hex());
            if c.a < 255 {
                let _ = write!(out, " fill-opacity=\"{:.3}\"", c.svg_opacity());
            }
        }
    }
}

fn write_svg_stroke(out: &mut String, stroke: Option<(Rgba, f64)>, dashed: bool) {
    if let Some((c, w)) = stroke {
        let _ = write!(out, " stroke=\"{}\" stroke-width=\"{w:.2}\"", c.svg_hex());
        if c.a < 255 {
            let _ = write!(out, " stroke-opacity=\"{:.3}\"", c.svg_opacity());
        }
        if dashed {
            out.push_str(" stroke-dasharray=\"6,4\"");
        }
    }
}

// ── Pure-Rust anti-aliased RGBA software rasterizer ─────────────────────────

#[derive(Clone, Copy)]
struct ClipRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

struct Framebuffer {
    w: u32,
    h: u32,
    pixels: Vec<u8>,
    clips: Vec<ClipRect>,
}

impl Framebuffer {
    fn new(w: u32, h: u32, bg: Rgba) -> Self {
        let count = (w as usize) * (h as usize);
        let mut pixels = Vec::with_capacity(count * 4);
        for _ in 0..count {
            pixels.extend_from_slice(&[bg.r, bg.g, bg.b, 255]);
        }
        Self {
            w,
            h,
            pixels,
            clips: Vec::new(),
        }
    }

    fn current_clip(&self) -> ClipRect {
        self.clips.last().copied().unwrap_or(ClipRect {
            x0: 0,
            y0: 0,
            x1: self.w as i32,
            y1: self.h as i32,
        })
    }

    fn push_clip(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let cur = self.current_clip();
        let nx0 = (x.floor() as i32).max(cur.x0).clamp(0, self.w as i32);
        let ny0 = (y.floor() as i32).max(cur.y0).clamp(0, self.h as i32);
        let nx1 = ((x + w).ceil() as i32).min(cur.x1).clamp(0, self.w as i32);
        let ny1 = ((y + h).ceil() as i32).min(cur.y1).clamp(0, self.h as i32);
        self.clips.push(ClipRect {
            x0: nx0,
            y0: ny0,
            x1: nx1.max(nx0),
            y1: ny1.max(ny0),
        });
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, color: Rgba, coverage: f64) {
        let clip = self.current_clip();
        if x < clip.x0 || x >= clip.x1 || y < clip.y0 || y >= clip.y1 {
            return;
        }
        let alpha = (f64::from(color.a) / 255.0) * coverage.clamp(0.0, 1.0);
        if alpha <= 0.001 {
            return;
        }
        let idx = ((y as usize) * (self.w as usize) + (x as usize)) * 4;
        let inv = 1.0 - alpha;
        self.pixels[idx] = (f64::from(color.r) * alpha + f64::from(self.pixels[idx]) * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
        self.pixels[idx + 1] = (f64::from(color.g) * alpha + f64::from(self.pixels[idx + 1]) * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
        self.pixels[idx + 2] = (f64::from(color.b) * alpha + f64::from(self.pixels[idx + 2]) * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
        self.pixels[idx + 3] = 255;
    }

    fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgba) {
        let clip = self.current_clip();
        let x0 = (x.floor() as i32).max(clip.x0);
        let y0 = (y.floor() as i32).max(clip.y0);
        let x1 = ((x + w).ceil() as i32).min(clip.x1);
        let y1 = ((y + h).ceil() as i32).min(clip.y1);
        for py in y0..y1 {
            let cy = (f64::from(py + 1).min(y + h) - f64::from(py).max(y)).clamp(0.0, 1.0);
            for px in x0..x1 {
                let cx = (f64::from(px + 1).min(x + w) - f64::from(px).max(x)).clamp(0.0, 1.0);
                self.blend_px(px, py, color, cx * cy);
            }
        }
    }

    fn draw_line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Rgba, width: f64, dashed: bool) {
        let dx = x2 - x1;
        let dy = y2 - y1;
        let len = (dx * dx + dy * dy).sqrt();
        if !len.is_finite() || len < 1e-6 {
            self.fill_circle(x1, y1, width * 0.5, color);
            return;
        }
        if dashed {
            let dash_on = (width * 4.5).max(8.0);
            let dash_off = (width * 3.0).max(5.0);
            let period = dash_on + dash_off;
            let mut pos = 0.0;
            while pos < len {
                let end = (pos + dash_on).min(len);
                let t0 = pos / len;
                let t1 = end / len;
                self.draw_solid_segment(
                    x1 + dx * t0,
                    y1 + dy * t0,
                    x1 + dx * t1,
                    y1 + dy * t1,
                    color,
                    width,
                );
                pos += period;
            }
        } else {
            self.draw_solid_segment(x1, y1, x2, y2, color, width);
        }
    }

    fn draw_solid_segment(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Rgba, width: f64) {
        let half = (width * 0.5).max(0.5);
        let clip = self.current_clip();
        let min_x = (x1.min(x2) - half - 1.5).floor() as i32;
        let max_x = (x1.max(x2) + half + 1.5).ceil() as i32;
        let min_y = (y1.min(y2) - half - 1.5).floor() as i32;
        let max_y = (y1.max(y2) + half + 1.5).ceil() as i32;

        let x0 = min_x.max(clip.x0);
        let x1i = max_x.min(clip.x1);
        let y0 = min_y.max(clip.y0);
        let y1i = max_y.min(clip.y1);

        let dx = x2 - x1;
        let dy = y2 - y1;
        let len_sq = dx * dx + dy * dy;

        for py in y0..y1i {
            let fy = f64::from(py) + 0.5;
            for px in x0..x1i {
                let fx = f64::from(px) + 0.5;
                let t = if len_sq > 1e-9 {
                    (((fx - x1) * dx + (fy - y1) * dy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let proj_x = x1 + t * dx;
                let proj_y = y1 + t * dy;
                let dist = ((fx - proj_x).powi(2) + (fy - proj_y).powi(2)).sqrt();
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f64, cy: f64, r: f64, color: Rgba) {
        let clip = self.current_clip();
        let x0 = ((cx - r - 1.5).floor() as i32).max(clip.x0);
        let x1 = ((cx + r + 1.5).ceil() as i32).min(clip.x1);
        let y0 = ((cy - r - 1.5).floor() as i32).max(clip.y0);
        let y1 = ((cy + r + 1.5).ceil() as i32).min(clip.y1);
        for py in y0..y1 {
            let dy = f64::from(py) + 0.5 - cy;
            for px in x0..x1 {
                let dx = f64::from(px) + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: f64, cy: f64, r: f64, color: Rgba, width: f64) {
        let half = (width * 0.5).max(0.5);
        let clip = self.current_clip();
        let outer = r + half + 1.5;
        let x0 = ((cx - outer).floor() as i32).max(clip.x0);
        let x1 = ((cx + outer).ceil() as i32).min(clip.x1);
        let y0 = ((cy - outer).floor() as i32).max(clip.y0);
        let y1 = ((cy + outer).ceil() as i32).min(clip.y1);
        for py in y0..y1 {
            let dy = f64::from(py) + 0.5 - cy;
            for px in x0..x1 {
                let dx = f64::from(px) + 0.5 - cx;
                let dist = ((dx * dx + dy * dy).sqrt() - r).abs();
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    fn fill_polygon(&mut self, pts: &[(f64, f64)], color: Rgba) {
        if pts.len() < 3 {
            return;
        }
        let clip = self.current_clip();
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(_, y) in pts {
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let y0 = (min_y.floor() as i32).max(clip.y0);
        let y1 = (max_y.ceil() as i32).min(clip.y1);
        let mut nodes = Vec::with_capacity(pts.len());
        for py in y0..y1 {
            let fy = f64::from(py) + 0.5;
            nodes.clear();
            let mut j = pts.len() - 1;
            for i in 0..pts.len() {
                let (xi, yi) = pts[i];
                let (xj, yj) = pts[j];
                if (yi < fy && yj >= fy) || (yj < fy && yi >= fy) {
                    let denom = yj - yi;
                    if denom.abs() > 1e-12 {
                        nodes.push(xi + (fy - yi) / denom * (xj - xi));
                    }
                }
                j = i;
            }
            nodes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in nodes.chunks_exact(2) {
                let x0 = (pair[0].ceil() as i32).max(clip.x0);
                let x1 = (pair[1].floor() as i32).min(clip.x1 - 1);
                for px in x0..=x1 {
                    self.blend_px(px, py, color, 1.0);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        x: f64,
        y: f64,
        text: &str,
        size: f64,
        color: Rgba,
        anchor: TextAnchor,
        bold: bool,
        vertical: bool,
    ) {
        let cell = (size / 7.5).max(1.0);
        let char_adv = cell * 6.0;
        let chars: Vec<char> = text.chars().collect();
        let total_w = chars.len() as f64 * char_adv - cell;
        let total_h = cell * 7.0;

        let start_along = match anchor {
            TextAnchor::Start => 0.0,
            TextAnchor::Middle => -total_w * 0.5,
            TextAnchor::End => -total_w,
        };
        let start_across = -total_h * 0.5;

        for (ci, ch) in chars.iter().enumerate() {
            let glyph = glyph_5x7(*ch);
            let gx = start_along + ci as f64 * char_adv;
            for (row, &bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if (bits >> (4 - col)) & 1 != 0 {
                        let lx = gx + col as f64 * cell;
                        let ly = start_across + row as f64 * cell;
                        let stroke_w = if bold { cell * 1.25 } else { cell };
                        if vertical {
                            // Rotate -90 deg (counter-clockwise) around (x, y).
                            let rx = x + ly;
                            let ry = y - lx - cell;
                            self.fill_rect(rx, ry, cell, stroke_w, color);
                        } else {
                            self.fill_rect(x + lx, y + ly, stroke_w, cell, color);
                        }
                    }
                }
            }
        }
    }

    fn encode_png(&self) -> Result<Vec<u8>, ExportError> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.w, self.h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc
                .write_header()
                .map_err(|e| ExportError::Png(e.to_string()))?;
            writer
                .write_image_data(&self.pixels)
                .map_err(|e| ExportError::Png(e.to_string()))?;
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn blit_rgba(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        img_w: u32,
        img_h: u32,
        rgba: &[u8],
    ) {
        if img_w == 0 || img_h == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let sw = img_w as usize;
        let sh = img_h as usize;
        if rgba.len() < sw.saturating_mul(sh).saturating_mul(4) {
            return;
        }

        let clip = self.current_clip();
        let dx0 = (x.floor() as i32).max(clip.x0);
        let dy0 = (y.floor() as i32).max(clip.y0);
        let dx1 = ((x + w).ceil() as i32).min(clip.x1);
        let dy1 = ((y + h).ceil() as i32).min(clip.y1);
        if dx0 >= dx1 || dy0 >= dy1 {
            return;
        }

        let fb_w = self.w as usize;
        let scale_x = sw as f64 / w;
        let scale_y = sh as f64 / h;

        for py in dy0..dy1 {
            let v = (f64::from(py) + 0.5 - y) * scale_y;
            if v < 0.0 || v >= sh as f64 {
                continue;
            }
            let sy = (v.floor() as usize).min(sh - 1);
            let src_row = sy * sw;
            let dst_row = (py as usize) * fb_w;

            for px in dx0..dx1 {
                let u = (f64::from(px) + 0.5 - x) * scale_x;
                if u < 0.0 || u >= sw as f64 {
                    continue;
                }
                let sx = (u.floor() as usize).min(sw - 1);
                let sidx = (src_row + sx) * 4;
                let sa = rgba[sidx + 3];
                if sa == 0 {
                    continue;
                }
                let didx = (dst_row + px as usize) * 4;
                if sa == 255 {
                    self.pixels[didx] = rgba[sidx];
                    self.pixels[didx + 1] = rgba[sidx + 1];
                    self.pixels[didx + 2] = rgba[sidx + 2];
                    self.pixels[didx + 3] = 255;
                } else {
                    let alpha = f64::from(sa) / 255.0;
                    let inv = 1.0 - alpha;
                    self.pixels[didx] =
                        (f64::from(rgba[sidx]) * alpha + f64::from(self.pixels[didx]) * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    self.pixels[didx + 1] =
                        (f64::from(rgba[sidx + 1]) * alpha + f64::from(self.pixels[didx + 1]) * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    self.pixels[didx + 2] =
                        (f64::from(rgba[sidx + 2]) * alpha + f64::from(self.pixels[didx + 2]) * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    self.pixels[didx + 3] = 255;
                }
            }
        }
    }
}

fn is_x_monotonic(pts: &[(f64, f64)]) -> bool {
    let mut prev_x: Option<f64> = None;
    for &(x, y) in pts {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        if let Some(px) = prev_x
            && x < px
        {
            return false;
        }
        prev_x = Some(x);
    }
    true
}

/// Clean-room 5x7 monochrome bitmap font covering printable ASCII `0x20..=0x7E`.
/// Each `[u8; 7]` entry stores 7 rows, bit 4 (MSB of low 5 bits) on the left.
fn glyph_5x7(ch: char) -> [u8; 7] {
    let code = if ch.is_ascii() && (0x20..=0x7E).contains(&(ch as u8)) {
        ch as u8
    } else {
        match ch {
            '—' | '–' | '−' => b'-',
            '±' => b'~',
            '²' => b'2',
            '·' => b'.',
            _ => b'?',
        }
    };
    FONT_5X7[(code - 0x20) as usize]
}

const FONT_5X7: [[u8; 7]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04], // '!'
    [0x0a, 0x0a, 0x0a, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x0a, 0x0a, 0x1f, 0x0a, 0x1f, 0x0a, 0x0a], // '#'
    [0x04, 0x0f, 0x14, 0x0e, 0x05, 0x1e, 0x04], // '$'
    [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03], // '%'
    [0x0c, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0d], // '&'
    [0x06, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00], // '\''
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02], // '('
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08], // ')'
    [0x00, 0x04, 0x15, 0x0e, 0x15, 0x04, 0x00], // '*'
    [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08], // ','
    [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06], // '.'
    [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10], // '/'
    [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e], // '0'
    [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e], // '1'
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f], // '2'
    [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e], // '3'
    [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02], // '4'
    [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e], // '5'
    [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e], // '6'
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // '7'
    [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e], // '8'
    [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c], // '9'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00], // ':'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08], // ';'
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02], // '<'
    [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00], // '='
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08], // '>'
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04], // '?'
    [0x0e, 0x11, 0x01, 0x0d, 0x15, 0x15, 0x0e], // '@'
    [0x0e, 0x11, 0x11, 0x11, 0x1f, 0x11, 0x11], // 'A'
    [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e], // 'B'
    [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e], // 'C'
    [0x1c, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1c], // 'D'
    [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f], // 'E'
    [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10], // 'F'
    [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f], // 'G'
    [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11], // 'H'
    [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e], // 'I'
    [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c], // 'J'
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11], // 'K'
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f], // 'L'
    [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11], // 'M'
    [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11], // 'N'
    [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e], // 'O'
    [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10], // 'P'
    [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d], // 'Q'
    [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11], // 'R'
    [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e], // 'S'
    [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // 'T'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e], // 'U'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04], // 'V'
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0a], // 'W'
    [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11], // 'X'
    [0x11, 0x11, 0x11, 0x0a, 0x04, 0x04, 0x04], // 'Y'
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f], // 'Z'
    [0x0e, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0e], // '['
    [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01], // '\\'
    [0x0e, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0e], // ']'
    [0x04, 0x0a, 0x11, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f], // '_'
    [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x0e, 0x01, 0x0f, 0x11, 0x0f], // 'a'
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1e], // 'b'
    [0x00, 0x00, 0x0e, 0x10, 0x10, 0x11, 0x0e], // 'c'
    [0x01, 0x01, 0x0d, 0x13, 0x11, 0x11, 0x0f], // 'd'
    [0x00, 0x00, 0x0e, 0x11, 0x1f, 0x10, 0x0e], // 'e'
    [0x06, 0x09, 0x08, 0x1c, 0x08, 0x08, 0x08], // 'f'
    [0x00, 0x00, 0x0f, 0x11, 0x0f, 0x01, 0x0e], // 'g'
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11], // 'h'
    [0x04, 0x00, 0x0c, 0x04, 0x04, 0x04, 0x0e], // 'i'
    [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0c], // 'j'
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12], // 'k'
    [0x0c, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e], // 'l'
    [0x00, 0x00, 0x1a, 0x15, 0x15, 0x11, 0x11], // 'm'
    [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11], // 'n'
    [0x00, 0x00, 0x0e, 0x11, 0x11, 0x11, 0x0e], // 'o'
    [0x00, 0x00, 0x1e, 0x11, 0x1e, 0x10, 0x10], // 'p'
    [0x00, 0x00, 0x0d, 0x13, 0x0f, 0x01, 0x01], // 'q'
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10], // 'r'
    [0x00, 0x00, 0x0e, 0x10, 0x0e, 0x01, 0x1e], // 's'
    [0x08, 0x08, 0x1c, 0x08, 0x08, 0x09, 0x06], // 't'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0d], // 'u'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0a, 0x04], // 'v'
    [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0a], // 'w'
    [0x00, 0x00, 0x11, 0x0a, 0x04, 0x0a, 0x11], // 'x'
    [0x00, 0x00, 0x11, 0x11, 0x0f, 0x01, 0x0e], // 'y'
    [0x00, 0x00, 0x1f, 0x02, 0x04, 0x08, 0x1f], // 'z'
    [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02], // '{'
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // '|'
    [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08], // '}'
    [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00], // '~'
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scene(theme: PlotTheme) -> PlotScene {
        let mut scene = PlotScene::new(480, 320, theme);
        let pal = scene.palette;
        let frame = ChartFrame::begin(
            &mut scene,
            &FrameConfig {
                x: 0.0,
                y: 0.0,
                w: 480.0,
                h: 320.0,
                title: "Sample Export".to_string(),
                x_label: "Temperature [C]".to_string(),
                y_label: "Yield [%]".to_string(),
                x_range: (10.0, 50.0),
                y_range: (60.0, 95.0),
                x_categories: None,
                y_categories: None,
                compact: false,
            },
        );
        frame.push_clip(&mut scene);
        frame.draw_band(
            &mut scene,
            &[(10.0, 62.0), (50.0, 86.0)],
            &[(10.0, 68.0), (50.0, 92.0)],
            pal.green.with_alpha(60),
        );
        frame.draw_polyline(&mut scene, &[(10.0, 65.0), (50.0, 89.0)], pal.accent, 2.0, false);
        frame.draw_points(
            &mut scene,
            &[(15.0, 68.0), (25.0, 75.0), (40.0, 84.0)],
            3.5,
            pal.primary,
            None,
        );
        frame.pop_clip(&mut scene);
        frame.draw_legend(
            &mut scene,
            &[
                LegendItem {
                    label: "Data".into(),
                    color: pal.primary,
                    kind: LegendKind::Dot,
                },
                LegendItem {
                    label: "OLS Fit".into(),
                    color: pal.accent,
                    kind: LegendKind::Line,
                },
            ],
        );
        scene
    }

    #[test]
    fn svg_and_png_are_valid_and_deterministic() {
        let scene = sample_scene(PlotTheme::Light);
        let svg1 = scene.to_svg();
        let svg2 = scene.to_svg();
        assert_eq!(svg1, svg2);
        assert!(svg1.starts_with("<svg "));
        assert!(svg1.contains("Sample Export"));
        assert!(svg1.contains("Temperature [C]"));
        assert!(svg1.ends_with("</svg>\n"));

        let png1 = scene.to_png(2).expect("2x png");
        let png2 = scene.to_png(2).expect("2x png repeat");
        assert_eq!(png1, png2);
        assert!(png1.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Verify decoded PNG dimensions match 2x scale (960x640).
        let decoder = png::Decoder::new(std::io::Cursor::new(&png1));
        let reader = decoder.read_info().expect("png header");
        assert_eq!(reader.info().width, 960);
        assert_eq!(reader.info().height, 640);
    }

    #[test]
    fn dark_theme_differs_from_light_theme() {
        let light = sample_scene(PlotTheme::Light).to_svg();
        let dark = sample_scene(PlotTheme::Dark).to_svg();
        assert_ne!(light, dark);
        assert!(dark.contains("#161b22"));
        assert!(light.contains("#ffffff"));
    }

    #[test]
    fn write_scene_file_writes_svg_and_png() {
        let dir = tempfile::tempdir().expect("tempdir");
        let scene = sample_scene(PlotTheme::Light);
        let svg_path = dir.path().join("plot.svg");
        let png_path = dir.path().join("plot.png");

        let out_svg = write_scene_file(&svg_path, &scene, ExportFormat::Svg, 1).expect("write svg");
        let out_png = write_scene_file(&png_path, &scene, ExportFormat::Png, 3).expect("write png");

        assert_eq!(out_svg.width_px, 480);
        assert_eq!(out_svg.height_px, 320);
        assert_eq!(out_png.width_px, 1440);
        assert_eq!(out_png.height_px, 960);
        assert!(std::fs::read(&png_path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn dense_scatter_over_threshold_embeds_compact_raster_in_svg_and_png() {
        let n = crate::lod::DENSE_SCATTER_THRESHOLD + 10_000;
        let pts: Vec<(f64, f64)> = (0..n)
            .map(|i| {
                let t = i as f64 / n as f64;
                let x = t * 100.0;
                let y = 50.0 + 30.0 * (t * 25.0).sin() + ((i % 97) as f64 - 48.0) * 0.25;
                (x, y)
            })
            .collect();

        let mut scene = PlotScene::new(640, 400, PlotTheme::Light);
        let pal = scene.palette;
        let frame = ChartFrame::begin(
            &mut scene,
            &FrameConfig {
                x: 0.0,
                y: 0.0,
                w: 640.0,
                h: 400.0,
                title: "Dense Scatter".to_string(),
                x_label: "X".to_string(),
                y_label: "Y".to_string(),
                x_range: (0.0, 100.0),
                y_range: (0.0, 100.0),
                x_categories: None,
                y_categories: None,
                compact: false,
            },
        );
        frame.push_clip(&mut scene);
        frame.draw_points(&mut scene, &pts, 3.0, pal.primary, None);
        frame.pop_clip(&mut scene);

        let svg1 = scene.to_svg();
        let svg2 = scene.to_svg();
        assert_eq!(svg1, svg2, "dense SVG export must be deterministic");
        assert!(svg1.contains("<image "), "expected embedded raster image in dense SVG");
        assert!(svg1.contains("preserveAspectRatio=\"none\""));
        assert!(svg1.contains("href=\"data:image/png;base64,"));
        assert!(
            !svg1.contains("<circle "),
            "dense scatter should not emit per-point vector circles"
        );
        assert!(
            svg1.len() < 300_000,
            "dense SVG should stay compact, got {} bytes",
            svg1.len()
        );

        let png_bytes = scene.to_png(2).expect("dense png export");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().expect("png header");
        assert_eq!(reader.info().width, 1280);
        assert_eq!(reader.info().height, 800);
        let mut decoded = vec![0u8; reader.output_buffer_size().expect("png output buffer size")];
        reader.next_frame(&mut decoded).expect("decode png");
        // Verify density pixels were actually composited (not just plain background).
        let bg = [pal.plot_bg.r, pal.plot_bg.g, pal.plot_bg.b];
        let painted_primary = decoded
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] != bg[0] || px[1] != bg[1] || px[2] != bg[2])
            .count();
        assert!(painted_primary > 500, "expected rasterized scatter pixels in PNG");
    }

    #[test]
    fn scatter_at_threshold_keeps_vector_circles() {
        let pts: Vec<(f64, f64)> = (0..100).map(|i| (i as f64, i as f64 * 0.5)).collect();
        let mut scene = PlotScene::new(320, 240, PlotTheme::Light);
        let pal = scene.palette;
        let frame = ChartFrame::begin(
            &mut scene,
            &FrameConfig {
                x: 0.0,
                y: 0.0,
                w: 320.0,
                h: 240.0,
                title: "Vector Scatter".to_string(),
                x_label: "X".to_string(),
                y_label: "Y".to_string(),
                x_range: (0.0, 100.0),
                y_range: (0.0, 50.0),
                x_categories: None,
                y_categories: None,
                compact: false,
            },
        );
        frame.draw_points(&mut scene, &pts, 3.0, pal.primary, None);
        let svg = scene.to_svg();
        assert!(svg.contains("<circle "));
        assert!(!svg.contains("<image "));
    }
}
