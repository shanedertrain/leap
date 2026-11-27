// SPDX-License-Identifier: GPL-3.0-or-later
//
// Copyright (C) 2026 LEAP Contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

//! Persistent-VBO OpenGL GPU scatter plot renderer embedded natively inside `egui`.
//!
//! Renders up to millions of scatter points directly on the GPU via
//! [`egui::PaintCallback`] and [`eframe::egui_glow::CallbackFn`], keeping
//! vertex data resident in a persistent OpenGL VBO across pan, zoom, resize,
//! and repaint frames with zero per-frame CPU-to-GPU re-upload.
//!
//! Precision across large-magnitude coordinates is preserved by storing
//! vertices relative to an `f64` `(origin_x, origin_y)` offset and computing
//! `u_view_min = view_min - origin` in `f64` on the CPU before casting to `f32`.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui_glow;
use eframe::glow::{self, HasContext as _};
use egui::{
    Align2, Color32, ColorImage, CornerRadius, FontId, Id, PaintCallback, PaintCallbackInfo,
    PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    Vec2,
};
use leap_core::BrushRect;
use serde::{Deserialize, Serialize};

/// Packed vertex byte stride: `dx: f32` (0..4), `dy: f32` (4..8), `rgba: [u8; 4]` (8..12).
pub const VERTEX_STRIDE_BYTES: usize = 12;

/// Minimum allowed axis span to avoid division by zero or singular projections.
const MIN_VIEW_SPAN: f64 = 1e-12;
/// Maximum allowed axis span to prevent `f32` overflow in shader uniforms.
const MAX_VIEW_SPAN: f64 = 1e30;
/// Default padding fraction added around data bounds when resetting the view.
const DEFAULT_VIEW_PAD_FRAC: f64 = 0.04;

/// Plot frame margins in logical points.
const MARGIN_LEFT: f32 = 58.0;
const MARGIN_BOTTOM: f32 = 34.0;
const MARGIN_TOP: f32 = 10.0;
const MARGIN_RIGHT: f32 = 12.0;

/// Minimum pixel drag movement before a primary pointer gesture counts as a brush drag.
const BRUSH_DRAG_THRESHOLD_PX: f32 = 3.0;
/// Scroll wheel zoom sensitivity (exponential factor per logical scroll point).
const SCROLL_ZOOM_SENSITIVITY: f64 = 0.004;

/// Selected point sprite size in logical points and alpha multiplier.
const SELECTED_POINT_SIZE: f32 = 5.0;
const SELECTED_ALPHA_SCALE: f32 = 1.0;

/// Brush overlay stroke color and translucent fill alpha (consistent with `plots.rs`).
const BRUSH_STROKE_COLOR: Color32 = Color32::from_rgb(0xe3, 0x6b, 0x2c);
const BRUSH_FILL_ALPHA: u8 = 0x40;

const DESKTOP_VERTEX_SHADER: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec4 a_color;

uniform vec2 u_view_min;
uniform vec2 u_view_span;
uniform float u_point_size;
uniform float u_alpha_scale;

out vec4 v_color;

void main() {
    vec2 uv = (a_pos - u_view_min) / u_view_span;
    gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0);
    gl_PointSize = u_point_size;
    v_color = vec4(a_color.rgb, a_color.a * u_alpha_scale);
}
"#;

const DESKTOP_FRAGMENT_SHADER: &str = r#"#version 330 core
in vec4 v_color;
out vec4 frag_color;

void main() {
    vec2 d = gl_PointCoord - vec2(0.5);
    float r2 = dot(d, d);
    if (r2 > 0.25) discard;
    float edge = smoothstep(0.25, 0.16, r2);
    frag_color = vec4(v_color.rgb, v_color.a * edge);
}
"#;

const GLES_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec4 a_color;

uniform vec2 u_view_min;
uniform vec2 u_view_span;
uniform float u_point_size;
uniform float u_alpha_scale;

out vec4 v_color;

void main() {
    vec2 uv = (a_pos - u_view_min) / u_view_span;
    gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0);
    gl_PointSize = u_point_size;
    v_color = vec4(a_color.rgb, a_color.a * u_alpha_scale);
}
"#;

const GLES_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;
in vec4 v_color;
out vec4 frag_color;

void main() {
    vec2 d = gl_PointCoord - vec2(0.5);
    float r2 = dot(d, d);
    if (r2 > 0.25) discard;
    float edge = smoothstep(0.25, 0.16, r2);
    frag_color = vec4(v_color.rgb, v_color.a * edge);
}
"#;

// ---------------------------------------------------------------------------
// 1. Data Structures & Cache Key
// ---------------------------------------------------------------------------

/// Cache key identifying a specific GPU scatter vertex buffer upload.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GpuPlotKey {
    pub dataset_version: u64,
    pub x_col: String,
    pub y_col: String,
    pub color_col: Option<String>,
    pub wrap_level: Option<String>,
    pub state_gen: u64,
}

impl GpuPlotKey {
    /// Returns `true` when two keys refer to the same dataset, X/Y columns, and facet level.
    #[must_use]
    pub fn same_axes(&self, other: &Self) -> bool {
        self.dataset_version == other.dataset_version
            && self.x_col == other.x_col
            && self.y_col == other.y_col
            && self.wrap_level == other.wrap_level
    }
}

/// Double-precision 2D data-space viewport bounds with degenerate-span guards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuViewBounds {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

impl Default for GpuViewBounds {
    fn default() -> Self {
        Self {
            x_min: 0.0,
            x_max: 1.0,
            y_min: 0.0,
            y_max: 1.0,
        }
    }
}

impl GpuViewBounds {
    /// Construct normalized, non-degenerate bounds from raw `(x_min, x_max, y_min, y_max)`.
    #[must_use]
    pub fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        let (x_min, x_max) = sanitize_axis(x_min, x_max);
        let (y_min, y_max) = sanitize_axis(y_min, y_max);
        Self {
            x_min,
            x_max,
            y_min,
            y_max,
        }
    }

    /// Safe, strictly positive X span.
    #[must_use]
    pub fn span_x(&self) -> f64 {
        safe_span(self.x_min, self.x_max)
    }

    /// Safe, strictly positive Y span.
    #[must_use]
    pub fn span_y(&self) -> f64 {
        safe_span(self.y_min, self.y_max)
    }

    /// Zoom around anchor point `(cx, cy)` by `factor` (`< 1.0` zooms in, `> 1.0` zooms out).
    ///
    /// Anchors `(cx, cy)` at the same relative fractional position within the viewport and
    /// clamps spans to stay strictly positive and finite.
    #[must_use]
    pub fn zoom_about(self, cx: f64, cy: f64, factor: f64) -> Self {
        if !factor.is_finite() || factor <= 0.0 || !cx.is_finite() || !cy.is_finite() {
            return self;
        }
        let (x_min, x_max) = zoom_axis(self.x_min, self.x_max, cx, factor);
        let (y_min, y_max) = zoom_axis(self.y_min, self.y_max, cy, factor);
        Self {
            x_min,
            x_max,
            y_min,
            y_max,
        }
    }

    /// Translate bounds by `(dx, dy)` in data coordinates.
    #[must_use]
    pub fn pan(self, dx: f64, dy: f64) -> Self {
        let dx = if dx.is_finite() { dx } else { 0.0 };
        let dy = if dy.is_finite() { dy } else { 0.0 };
        let next = Self {
            x_min: self.x_min + dx,
            x_max: self.x_max + dx,
            y_min: self.y_min + dy,
            y_max: self.y_max + dy,
        };
        if next.x_min.is_finite()
            && next.x_max.is_finite()
            && next.y_min.is_finite()
            && next.y_max.is_finite()
        {
            next
        } else {
            self
        }
    }

    /// Expand both axes symmetrically by `frac * span` on each side.
    ///
    /// Degenerate axes are expanded to a unit interval before padding.
    #[must_use]
    pub fn pad(self, frac: f64) -> Self {
        let frac = if frac.is_finite() && frac >= 0.0 {
            frac
        } else {
            0.0
        };
        let (x0, x1) = sanitize_axis(self.x_min, self.x_max);
        let (y0, y1) = sanitize_axis(self.y_min, self.y_max);
        let px = (x1 - x0) * frac;
        let py = (y1 - y0) * frac;
        Self::new(x0 - px, x1 + px, y0 - py, y1 + py)
    }
}

fn sanitize_axis(a: f64, b: f64) -> (f64, f64) {
    if !a.is_finite() || !b.is_finite() {
        return (0.0, 1.0);
    }
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let span = hi - lo;
    if !span.is_finite() {
        return (0.0, 1.0);
    }
    if span < MIN_VIEW_SPAN {
        let mid = 0.5 * (lo + hi);
        let half = (mid.abs() * 1e-6).max(0.5);
        return (mid - half, mid + half);
    }
    (lo, hi)
}

fn safe_span(lo: f64, hi: f64) -> f64 {
    let d = hi - lo;
    if d.is_finite() && d >= MIN_VIEW_SPAN {
        d
    } else {
        MIN_VIEW_SPAN
    }
}

fn zoom_axis(lo: f64, hi: f64, center: f64, factor: f64) -> (f64, f64) {
    let (lo, hi) = if lo.is_finite() && hi.is_finite() && hi - lo >= MIN_VIEW_SPAN {
        (lo, hi)
    } else {
        sanitize_axis(lo, hi)
    };
    let old_span = hi - lo;
    let target_span = (old_span * factor).clamp(MIN_VIEW_SPAN, MAX_VIEW_SPAN);
    let eff_factor = target_span / old_span;
    let new_lo = center + (lo - center) * eff_factor;
    let new_hi = center + (hi - center) * eff_factor;
    if !new_lo.is_finite() || !new_hi.is_finite() || new_hi - new_lo < MIN_VIEW_SPAN {
        return (lo, hi);
    }
    (new_lo, new_hi)
}

/// CPU-staged vertex buffer payload awaiting one-time upload to GPU VRAM.
#[derive(Debug, Clone)]
pub struct GpuVertexPayload {
    pub origin_x: f64,
    pub origin_y: f64,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub count: usize,
    /// Tightly packed 12 bytes per vertex: `dx: f32` (offset 0), `dy: f32` (offset 4),
    /// `rgba: u32` packed 4×`u8` normalized color (offset 8).
    pub bytes: Vec<u8>,
    /// Tightly packed 12 bytes per selected overlay vertex (same layout as `bytes`).
    pub selected_bytes: Vec<u8>,
    pub selected_count: usize,
    /// Optional `(width, height, rgba_bytes)` density preview for headless / non-GL fallback.
    pub cpu_preview_rgba: Option<(usize, usize, Vec<u8>)>,
}

/// Append one 12-byte vertex (`dx: f32`, `dy: f32`, `rgba: [u8; 4]`) to a vertex buffer.
pub fn pack_vertex(buf: &mut Vec<u8>, dx: f32, dy: f32, rgba: [u8; 4]) {
    buf.extend_from_slice(&dx.to_ne_bytes());
    buf.extend_from_slice(&dy.to_ne_bytes());
    buf.extend_from_slice(&rgba);
}

/// Runtime telemetry reported by the GPU scatter renderer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GpuPlotTelemetry {
    pub gpu_active: bool,
    pub gl_renderer: String,
    pub vertex_count: usize,
    pub selected_vertex_count: usize,
    pub vram_bytes: usize,
    pub last_upload_ms: f64,
    pub last_draw_ms: f64,
    pub upload_count: u64,
    pub draw_count: u64,
}

/// Adaptive logical point size (in pt) and alpha scale for a given total point count.
///
/// Scales down size and opacity at high point counts so multi-million-point datasets
/// form legible density clouds instead of opaque blobs.
#[must_use]
pub fn adaptive_point_style(point_count: usize) -> (f32, f32) {
    if point_count <= 10_000 {
        (4.5, 0.85)
    } else if point_count <= 250_000 {
        (3.0, 0.55)
    } else if point_count <= 2_000_000 {
        (2.0, 0.25)
    } else {
        (1.5, 0.12)
    }
}

// ---------------------------------------------------------------------------
// 2. Persistent OpenGL Resource Manager
// ---------------------------------------------------------------------------

struct CompiledProgram {
    program: glow::Program,
    u_view_min: Option<glow::UniformLocation>,
    u_view_span: Option<glow::UniformLocation>,
    u_point_size: Option<glow::UniformLocation>,
    u_alpha_scale: Option<glow::UniformLocation>,
    is_embedded: bool,
}

/// Persistent OpenGL resources (shader program, VAOs, VBOs) for one GPU scatter plot.
///
/// Designed to live inside `Arc<Mutex<GpuScatterResources>>` so [`egui::PaintCallback`]
/// closures can borrow it cleanly with `'static + Send + Sync`.
#[derive(Default)]
pub struct GpuScatterResources {
    shader: Option<CompiledProgram>,
    vao: Option<glow::VertexArray>,
    vbo: Option<glow::Buffer>,
    sel_vao: Option<glow::VertexArray>,
    sel_vbo: Option<glow::Buffer>,
    origin_x: f64,
    origin_y: f64,
    uploaded_count: usize,
    uploaded_selected_count: usize,
    pending_upload: Option<GpuVertexPayload>,
    init_failed: bool,
    telemetry: GpuPlotTelemetry,
}

impl std::fmt::Debug for GpuScatterResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuScatterResources")
            .field("initialized", &self.shader.is_some())
            .field("init_failed", &self.init_failed)
            .field("uploaded_count", &self.uploaded_count)
            .field("uploaded_selected_count", &self.uploaded_selected_count)
            .field("has_pending_upload", &self.pending_upload.is_some())
            .field("telemetry", &self.telemetry)
            .finish()
    }
}

// Compile-time guarantee that `Arc<Mutex<GpuScatterResources>>` is `Send + Sync`.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Arc<Mutex<GpuScatterResources>>>();
};

impl GpuScatterResources {
    /// Create an uninitialized GPU resource container; OpenGL objects are created lazily
    /// on the first GL paint callback.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage a new vertex payload for one-time upload on the next GL paint callback.
    pub fn stage_upload(&mut self, mut payload: GpuVertexPayload) {
        // CPU preview bytes are consumed on the egui side and never uploaded to GL VBOs.
        payload.cpu_preview_rgba = None;
        self.origin_x = payload.origin_x;
        self.origin_y = payload.origin_y;
        self.telemetry.vertex_count = payload.count;
        self.telemetry.selected_vertex_count = payload.selected_count;
        self.pending_upload = Some(payload);
    }

    /// Return a snapshot of current GPU renderer telemetry.
    #[must_use]
    pub fn telemetry(&self) -> GpuPlotTelemetry {
        self.telemetry.clone()
    }

    /// Execute lazy GL initialization, one-time VBO upload (if staged), and draw call.
    pub fn paint(
        &mut self,
        gl: &glow::Context,
        info: &PaintCallbackInfo,
        view: GpuViewBounds,
    ) {
        if self.shader.is_none()
            && !self.init_failed
            && let Err(err) = self.init_gl(gl)
        {
            eprintln!("leap gpu_plot: OpenGL initialization failed: {err}");
            self.init_failed = true;
            self.telemetry.gpu_active = false;
            return;
        }
        if self.init_failed {
            return;
        }

        // One-time upload when a fresh staging payload is pending; drops staging RAM immediately.
        if let Some(payload) = self.pending_upload.take() {
            self.upload_payload(gl, payload);
        }

        let Some(shader) = self.shader.as_ref() else {
            return;
        };

        let viewport_px = info.viewport_in_pixels();
        let clip_px = info.clip_rect_in_pixels();
        let Some((sx, sy, sw, sh)) = intersect_pixel_rects(viewport_px, clip_px) else {
            return;
        };

        let rel_x_min = (view.x_min - self.origin_x) as f32;
        let rel_y_min = (view.y_min - self.origin_y) as f32;
        let span_x = (view.span_x() as f32).max(f32::MIN_POSITIVE);
        let span_y = (view.span_y() as f32).max(f32::MIN_POSITIVE);
        if !rel_x_min.is_finite()
            || !rel_y_min.is_finite()
            || !span_x.is_finite()
            || !span_y.is_finite()
        {
            return;
        }

        let draw_start = Instant::now();
        let dpi = info.pixels_per_point.max(0.5);

        // SAFETY: `gl` is the active OpenGL context supplied by `egui_glow::CallbackFn` on the
        // GL thread, and all shader/VAO/VBO handles were created on this context by `init_gl`.
        unsafe {
            gl.use_program(Some(shader.program));
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(
                glow::SRC_ALPHA,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            if !shader.is_embedded {
                gl.enable(glow::PROGRAM_POINT_SIZE);
            }
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(sx, sy, sw, sh);

            gl.uniform_2_f32(shader.u_view_min.as_ref(), rel_x_min, rel_y_min);
            gl.uniform_2_f32(shader.u_view_span.as_ref(), span_x, span_y);

            if self.uploaded_count > 0
                && let Some(vao) = self.vao
            {
                let (pt_size, alpha_scale) = adaptive_point_style(self.uploaded_count);
                gl.uniform_1_f32(shader.u_point_size.as_ref(), pt_size * dpi);
                gl.uniform_1_f32(shader.u_alpha_scale.as_ref(), alpha_scale);
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::POINTS, 0, self.uploaded_count as i32);
            }

            if self.uploaded_selected_count > 0
                && let Some(sel_vao) = self.sel_vao
            {
                gl.uniform_1_f32(shader.u_point_size.as_ref(), SELECTED_POINT_SIZE * dpi);
                gl.uniform_1_f32(shader.u_alpha_scale.as_ref(), SELECTED_ALPHA_SCALE);
                gl.bind_vertex_array(Some(sel_vao));
                gl.draw_arrays(glow::POINTS, 0, self.uploaded_selected_count as i32);
            }

            // Cleanly restore OpenGL state so subsequent `egui_glow` draws are unaffected.
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
            if !shader.is_embedded {
                gl.disable(glow::PROGRAM_POINT_SIZE);
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        }

        self.telemetry.last_draw_ms = draw_start.elapsed().as_secs_f64() * 1000.0;
        self.telemetry.draw_count += 1;
    }

    /// Delete all OpenGL objects cleanly. Safe to call multiple times.
    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: `gl` is the owning OpenGL context; each handle is taken once and deleted.
        unsafe {
            if let Some(vbo) = self.vbo.take() {
                gl.delete_buffer(vbo);
            }
            if let Some(vao) = self.vao.take() {
                gl.delete_vertex_array(vao);
            }
            if let Some(sel_vbo) = self.sel_vbo.take() {
                gl.delete_buffer(sel_vbo);
            }
            if let Some(sel_vao) = self.sel_vao.take() {
                gl.delete_vertex_array(sel_vao);
            }
            if let Some(shader) = self.shader.take() {
                gl.delete_program(shader.program);
            }
        }
        self.uploaded_count = 0;
        self.uploaded_selected_count = 0;
        self.pending_upload = None;
        self.telemetry.gpu_active = false;
        self.telemetry.vram_bytes = 0;
    }

    fn init_gl(&mut self, gl: &glow::Context) -> Result<(), String> {
        let is_embedded = gl.version().is_embedded;
        let program = if is_embedded {
            compile_program(gl, GLES_VERTEX_SHADER, GLES_FRAGMENT_SHADER)?
        } else {
            compile_program(gl, DESKTOP_VERTEX_SHADER, DESKTOP_FRAGMENT_SHADER)
                .or_else(|_| compile_program(gl, GLES_VERTEX_SHADER, GLES_FRAGMENT_SHADER))?
        };

        // SAFETY: `gl` is active and `program` was successfully linked above.
        unsafe {
            let u_view_min = gl.get_uniform_location(program, "u_view_min");
            let u_view_span = gl.get_uniform_location(program, "u_view_span");
            let u_point_size = gl.get_uniform_location(program, "u_point_size");
            let u_alpha_scale = gl.get_uniform_location(program, "u_alpha_scale");

            let vao = gl.create_vertex_array().inspect_err(|_| {
                gl.delete_program(program);
            })?;
            let vbo = gl.create_buffer().inspect_err(|_| {
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;
            let sel_vao = gl.create_vertex_array().inspect_err(|_| {
                gl.delete_buffer(vbo);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;
            let sel_vbo = gl.create_buffer().inspect_err(|_| {
                gl.delete_vertex_array(sel_vao);
                gl.delete_buffer(vbo);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;

            let renderer = gl.get_parameter_string(glow::RENDERER);

            self.shader = Some(CompiledProgram {
                program,
                u_view_min,
                u_view_span,
                u_point_size,
                u_alpha_scale,
                is_embedded,
            });
            self.vao = Some(vao);
            self.vbo = Some(vbo);
            self.sel_vao = Some(sel_vao);
            self.sel_vbo = Some(sel_vbo);
            self.telemetry.gl_renderer = renderer;
            self.telemetry.gpu_active = true;
        }
        Ok(())
    }

    fn upload_payload(&mut self, gl: &glow::Context, payload: GpuVertexPayload) {
        let Some(vao) = self.vao else { return };
        let Some(vbo) = self.vbo else { return };
        let Some(sel_vao) = self.sel_vao else { return };
        let Some(sel_vbo) = self.sel_vbo else { return };

        let t0 = Instant::now();

        let actual_count = payload
            .count
            .min(payload.bytes.len() / VERTEX_STRIDE_BYTES);
        let actual_sel_count = payload
            .selected_count
            .min(payload.selected_bytes.len() / VERTEX_STRIDE_BYTES);
        let main_bytes = &payload.bytes[..actual_count * VERTEX_STRIDE_BYTES];
        let sel_bytes = &payload.selected_bytes[..actual_sel_count * VERTEX_STRIDE_BYTES];

        // SAFETY: `vao`/`vbo`/`sel_vao`/`sel_vbo` belong to `gl`; slices are tightly packed
        // `VERTEX_STRIDE_BYTES`-byte records matching attrib 0 (2×f32 @ 0) and attrib 1 (4×u8 @ 8).
        unsafe {
            upload_vertex_buffer(gl, vao, vbo, main_bytes);
            upload_vertex_buffer(gl, sel_vao, sel_vbo, sel_bytes);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }

        self.origin_x = payload.origin_x;
        self.origin_y = payload.origin_y;
        self.uploaded_count = actual_count;
        self.uploaded_selected_count = actual_sel_count;

        let vram_bytes = main_bytes.len() + sel_bytes.len();
        self.telemetry.vertex_count = actual_count;
        self.telemetry.selected_vertex_count = actual_sel_count;
        self.telemetry.vram_bytes = vram_bytes;
        self.telemetry.last_upload_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.telemetry.upload_count += 1;

        // Explicitly drop CPU staging buffers immediately after GPU upload completes.
        drop(payload);
    }
}

/// Bind `vao` + `vbo`, upload `bytes` with `STATIC_DRAW`, and configure the 12-byte vertex layout.
///
/// # Safety
/// `gl` must be the current OpenGL context that owns `vao` and `vbo`, and `bytes.len()` must be
/// a multiple of [`VERTEX_STRIDE_BYTES`].
unsafe fn upload_vertex_buffer(
    gl: &glow::Context,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    bytes: &[u8],
) {
    // SAFETY: Caller guarantees `gl` owns `vao` and `vbo` and `bytes` follows the 12-byte layout.
    unsafe {
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);

        // location = 0: vec2 a_pos (2 × f32, stride 12, offset 0)
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, VERTEX_STRIDE_BYTES as i32, 0);

        // location = 1: vec4 a_color (4 × u8 normalized to [0, 1], stride 12, offset 8)
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(
            1,
            4,
            glow::UNSIGNED_BYTE,
            true,
            VERTEX_STRIDE_BYTES as i32,
            8,
        );
    }
}

fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
) -> Result<glow::Program, String> {
    // SAFETY: `gl` is a valid active OpenGL context; created shaders are always detached/deleted.
    unsafe {
        let program = gl.create_program()?;
        let vert = compile_shader(gl, glow::VERTEX_SHADER, vert_src).inspect_err(|_| {
            gl.delete_program(program);
        })?;
        let frag = compile_shader(gl, glow::FRAGMENT_SHADER, frag_src).inspect_err(|_| {
            gl.delete_shader(vert);
            gl.delete_program(program);
        })?;

        gl.attach_shader(program, vert);
        gl.attach_shader(program, frag);
        gl.link_program(program);

        gl.detach_shader(program, vert);
        gl.detach_shader(program, frag);
        gl.delete_shader(vert);
        gl.delete_shader(frag);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("program link failed: {log}"));
        }
        Ok(program)
    }
}

/// Compile a single GLSL shader stage on `gl`.
///
/// # Safety
/// `gl` must be a valid active OpenGL context.
unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    source: &str,
) -> Result<glow::Shader, String> {
    // SAFETY: Caller guarantees `gl` is active; failed shaders are deleted before returning `Err`.
    unsafe {
        let shader = gl.create_shader(shader_type)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(format!("shader compile failed: {log}"));
        }
        Ok(shader)
    }
}

fn intersect_pixel_rects(
    a: egui::epaint::ViewportInPixels,
    b: egui::epaint::ViewportInPixels,
) -> Option<(i32, i32, i32, i32)> {
    let x0 = a.left_px.max(b.left_px);
    let y0 = a.from_bottom_px.max(b.from_bottom_px);
    let x1 = (a.left_px + a.width_px).min(b.left_px + b.width_px);
    let y1 = (a.from_bottom_px + a.height_px).min(b.from_bottom_px + b.height_px);
    let w = x1 - x0;
    let h = y1 - y0;
    if w > 0 && h > 0 {
        Some((x0, y0, w, h))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 3. Interactive `egui` Widget (`GpuScatterCanvas`)
// ---------------------------------------------------------------------------

/// Vector overlay polyline descriptor: `(data_points, stroke_color, stroke_width_pt)`.
pub type OverlayLine<'a> = (&'a [(f64, f64)], Color32, f32);

/// Result emitted by [`GpuScatterCanvas::show`] on each frame.
#[derive(Debug, Clone)]
pub struct GpuScatterResponse {
    pub plot_rect: Rect,
    pub brushed_rect: Option<BrushRect>,
    pub cleared_selection: bool,
    pub telemetry: GpuPlotTelemetry,
}

/// Interactive GPU-accelerated scatter plot canvas for `egui`.
///
/// Supports primary-drag brush selection, plain-click selection clear, right/middle/Shift+drag
/// panning, scroll-wheel zoom centered on the cursor, double-click view reset, crisp `egui`
/// overlays (regression/smoother lines and point labels), and an automatic CPU preview fallback
/// when running headless without an OpenGL context.
pub struct GpuScatterCanvas {
    key: Option<GpuPlotKey>,
    resources: Arc<Mutex<GpuScatterResources>>,
    data_bounds: GpuViewBounds,
    view_bounds: GpuViewBounds,
    brush_start: Option<(f64, f64)>,
    brush_end: Option<(f64, f64)>,
    brush_origin_px: Option<Pos2>,
    brush_dragged: bool,
    pending_fallback_rgba: Option<(usize, usize, Vec<u8>)>,
    fallback_texture: Option<TextureHandle>,
    pub pan_zoom_enabled: bool,
    total_point_count: usize,
}

impl std::fmt::Debug for GpuScatterCanvas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuScatterCanvas")
            .field("key", &self.key)
            .field("data_bounds", &self.data_bounds)
            .field("view_bounds", &self.view_bounds)
            .field("pan_zoom_enabled", &self.pan_zoom_enabled)
            .field("total_point_count", &self.total_point_count)
            .finish_non_exhaustive()
    }
}

impl Default for GpuScatterCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuScatterCanvas {
    /// Create an empty GPU scatter canvas ready to accept staged payloads.
    #[must_use]
    pub fn new() -> Self {
        Self {
            key: None,
            resources: Arc::new(Mutex::new(GpuScatterResources::new())),
            data_bounds: GpuViewBounds::default(),
            view_bounds: GpuViewBounds::default(),
            brush_start: None,
            brush_end: None,
            brush_origin_px: None,
            brush_dragged: false,
            pending_fallback_rgba: None,
            fallback_texture: None,
            pan_zoom_enabled: true,
            total_point_count: 0,
        }
    }

    /// Returns `true` when `key` differs from the currently staged/uploaded buffer key.
    #[must_use]
    pub fn needs_upload(&self, key: &GpuPlotKey) -> bool {
        self.key.as_ref() != Some(key)
    }

    /// Stage a new GPU vertex payload for `key`.
    ///
    /// Resets the pan/zoom viewport when X/Y columns, dataset version, or wrap facet level
    /// changed; preserves the current pan/zoom viewport when only `state_gen` (or color
    /// mapping) changed.
    pub fn stage_payload(&mut self, key: GpuPlotKey, mut payload: GpuVertexPayload) {
        let axes_changed = match &self.key {
            None => true,
            Some(prev) => !prev.same_axes(&key),
        };

        let next_data_bounds =
            GpuViewBounds::new(payload.x_min, payload.x_max, payload.y_min, payload.y_max);
        self.data_bounds = next_data_bounds;
        if axes_changed {
            self.view_bounds = next_data_bounds.pad(DEFAULT_VIEW_PAD_FRAC);
            self.brush_start = None;
            self.brush_end = None;
            self.brush_origin_px = None;
            self.brush_dragged = false;
        }

        self.pending_fallback_rgba = payload.cpu_preview_rgba.take();
        if self.pending_fallback_rgba.is_none() && axes_changed {
            self.fallback_texture = None;
        }
        self.total_point_count = payload.count;
        self.key = Some(key);

        self.resources
            .lock()
            .expect("gpu scatter resources mutex poisoned")
            .stage_upload(payload);
    }

    /// Override the active data-space viewport bounds.
    pub fn set_view_bounds(&mut self, bounds: GpuViewBounds) {
        self.view_bounds =
            GpuViewBounds::new(bounds.x_min, bounds.x_max, bounds.y_min, bounds.y_max);
    }

    /// Reset the viewport to padded data bounds.
    pub fn reset_view(&mut self) {
        self.view_bounds = self.data_bounds.pad(DEFAULT_VIEW_PAD_FRAC);
    }

    /// Current active data-space viewport bounds.
    #[must_use]
    pub fn view_bounds(&self) -> GpuViewBounds {
        self.view_bounds
    }

    /// Current sanitized data bounds from the latest staged payload.
    #[must_use]
    pub fn data_bounds(&self) -> GpuViewBounds {
        self.data_bounds
    }

    /// Snapshot of the latest GPU renderer telemetry.
    #[must_use]
    pub fn telemetry(&self) -> GpuPlotTelemetry {
        self.resources
            .lock()
            .expect("gpu scatter resources mutex poisoned")
            .telemetry()
    }

    /// Release OpenGL buffers, VAOs, and shader program cleanly (e.g., on app exit).
    pub fn destroy(&mut self, gl: &glow::Context) {
        self.resources
            .lock()
            .expect("gpu scatter resources mutex poisoned")
            .destroy(gl);
    }

    /// Render the interactive GPU scatter canvas and return interaction and telemetry results.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        size: Vec2,
        x_label: &str,
        y_label: &str,
        overlay_lines: &[OverlayLine<'_>],
        overlay_labels: &[((f64, f64), String)],
    ) -> GpuScatterResponse {
        let alloc_size = Vec2::new(
            size.x.max(MARGIN_LEFT + MARGIN_RIGHT + 24.0),
            size.y.max(MARGIN_TOP + MARGIN_BOTTOM + 24.0),
        );
        let (outer_rect, _) = ui.allocate_exact_size(alloc_size, Sense::empty());

        let plot_rect = Rect::from_min_max(
            Pos2::new(outer_rect.left() + MARGIN_LEFT, outer_rect.top() + MARGIN_TOP),
            Pos2::new(
                (outer_rect.right() - MARGIN_RIGHT).max(outer_rect.left() + MARGIN_LEFT + 1.0),
                (outer_rect.bottom() - MARGIN_BOTTOM).max(outer_rect.top() + MARGIN_TOP + 1.0),
            ),
        );

        // Upload pending CPU fallback preview texture (dropped immediately after texture upload).
        if let Some((w, h, rgba)) = self.pending_fallback_rgba.take()
            && w > 0
            && h > 0
            && rgba.len() == w * h * 4
        {
            let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let tex_name = format!("leap_gpu_plot_fallback_{id:?}");
            self.fallback_texture =
                Some(ui.ctx().load_texture(tex_name, image, TextureOptions::LINEAR));
        }

        // Handle interactive pan, zoom, reset, brush drag, and click-to-clear.
        let response = ui.interact(plot_rect, id, Sense::click_and_drag());
        let mut brushed_rect = None;
        let mut cleared_selection = false;

        let double_clicked = self.pan_zoom_enabled && response.double_clicked();
        if double_clicked {
            self.reset_view();
            self.brush_start = None;
            self.brush_end = None;
            self.brush_origin_px = None;
            self.brush_dragged = false;
        }

        if self.pan_zoom_enabled && response.hovered() {
            let (scroll_y, hover_pos) = ui.input(|i| {
                let sy = if i.smooth_scroll_delta.y.abs() > 0.0 {
                    i.smooth_scroll_delta.y
                } else {
                    i.raw_scroll_delta.y
                };
                (sy, i.pointer.hover_pos())
            });
            if scroll_y.abs() > f32::EPSILON {
                let anchor_px = hover_pos.unwrap_or_else(|| plot_rect.center());
                let (cx, cy) = screen_to_data(anchor_px, plot_rect, self.view_bounds);
                let factor = (-(scroll_y as f64) * SCROLL_ZOOM_SENSITIVITY)
                    .exp()
                    .clamp(0.1, 10.0);
                self.view_bounds = self.view_bounds.zoom_about(cx, cy, factor);
            }
        }

        let shift_held = ui.input(|i| i.modifiers.shift);
        let is_panning = self.pan_zoom_enabled
            && (response.dragged_by(PointerButton::Secondary)
                || response.dragged_by(PointerButton::Middle)
                || (shift_held && response.dragged_by(PointerButton::Primary)));

        if is_panning {
            let delta = response.drag_delta();
            if delta != Vec2::ZERO {
                let dx =
                    -(delta.x as f64 / (plot_rect.width() as f64).max(1.0)) * self.view_bounds.span_x();
                let dy = (delta.y as f64 / (plot_rect.height() as f64).max(1.0))
                    * self.view_bounds.span_y();
                self.view_bounds = self.view_bounds.pan(dx, dy);
            }
            // Cancel any in-flight brush if user switched into pan.
            self.brush_start = None;
            self.brush_end = None;
            self.brush_origin_px = None;
            self.brush_dragged = false;
        } else if !double_clicked {
            let (pointer_pos, press_origin, primary_down) = ui.input(|i| {
                (
                    i.pointer.interact_pos(),
                    i.pointer.press_origin(),
                    i.pointer.primary_down(),
                )
            });
            let pointer_pos = pointer_pos.or_else(|| response.interact_pointer_pos());

            // Capture press anchor immediately on mouse-down (`Sense::click_and_drag` delays
            // `drag_started_by` until movement crosses egui's drag threshold).
            if !shift_held
                && (response.is_pointer_button_down_on()
                    || response.drag_started_by(PointerButton::Primary)
                    || response.dragged_by(PointerButton::Primary))
                && primary_down
            {
                if self.brush_start.is_none()
                    && let Some(origin) = press_origin.or(pointer_pos)
                {
                    let clamped_origin = clamp_to_rect(origin, plot_rect);
                    let pt = screen_to_data(clamped_origin, plot_rect, self.view_bounds);
                    self.brush_start = Some(pt);
                    self.brush_end = Some(pt);
                    self.brush_origin_px = Some(clamped_origin);
                    self.brush_dragged = false;
                }
                if let Some(pos) = pointer_pos {
                    let clamped = clamp_to_rect(pos, plot_rect);
                    self.brush_end = Some(screen_to_data(clamped, plot_rect, self.view_bounds));
                    if let Some(origin_px) = self.brush_origin_px
                        && origin_px.distance(clamped) >= BRUSH_DRAG_THRESHOLD_PX
                    {
                        self.brush_dragged = true;
                    }
                }
            }

            if response.drag_stopped_by(PointerButton::Primary) {
                if let Some(pos) = pointer_pos {
                    let clamped = clamp_to_rect(pos, plot_rect);
                    if self.brush_start.is_none()
                        && let Some(origin) = press_origin
                    {
                        let clamped_origin = clamp_to_rect(origin, plot_rect);
                        self.brush_start =
                            Some(screen_to_data(clamped_origin, plot_rect, self.view_bounds));
                        self.brush_origin_px = Some(clamped_origin);
                    }
                    if self.brush_start.is_some() {
                        self.brush_end = Some(screen_to_data(clamped, plot_rect, self.view_bounds));
                        if let Some(origin_px) = self.brush_origin_px
                            && origin_px.distance(clamped) >= BRUSH_DRAG_THRESHOLD_PX
                        {
                            self.brush_dragged = true;
                        }
                    }
                }
                if let (Some((x0, y0)), Some((x1, y1))) =
                    (self.brush_start.take(), self.brush_end.take())
                {
                    if self.brush_dragged {
                        brushed_rect = Some(BrushRect::new(x0, x1, y0, y1));
                    } else {
                        cleared_selection = true;
                    }
                }
                self.brush_origin_px = None;
                self.brush_dragged = false;
            } else if response.clicked_by(PointerButton::Primary) && brushed_rect.is_none() {
                cleared_selection = true;
                self.brush_start = None;
                self.brush_end = None;
                self.brush_origin_px = None;
                self.brush_dragged = false;
            }
        }

        // Paint outer chrome, gridlines, ticks, and axis labels.
        let visuals = ui.visuals().clone();
        let outer_painter = ui.painter();
        let plot_bg = visuals.extreme_bg_color;
        let frame_stroke = visuals.widgets.noninteractive.bg_stroke;
        let text_color = visuals.text_color();
        let weak_text = visuals.weak_text_color();
        let grid_alpha = if visuals.dark_mode { 28 } else { 36 };
        let grid_color = Color32::from_rgba_unmultiplied(
            weak_text.r(),
            weak_text.g(),
            weak_text.b(),
            grid_alpha,
        );

        outer_painter.rect_filled(outer_rect, CornerRadius::same(4), visuals.panel_fill);
        outer_painter.rect_filled(plot_rect, CornerRadius::ZERO, plot_bg);

        let x_ticks = nice_ticks(self.view_bounds.x_min, self.view_bounds.x_max, 6);
        let y_ticks = nice_ticks(self.view_bounds.y_min, self.view_bounds.y_max, 5);
        let tick_font = FontId::proportional(10.5);
        let label_font = FontId::proportional(11.5);

        for &tx in &x_ticks.values {
            let sx = data_to_screen(tx, self.view_bounds.y_min, plot_rect, self.view_bounds).x;
            if sx >= plot_rect.left() - 0.5 && sx <= plot_rect.right() + 0.5 {
                outer_painter.line_segment(
                    [Pos2::new(sx, plot_rect.top()), Pos2::new(sx, plot_rect.bottom())],
                    Stroke::new(1.0_f32, grid_color),
                );
                outer_painter.line_segment(
                    [
                        Pos2::new(sx, plot_rect.bottom()),
                        Pos2::new(sx, plot_rect.bottom() + 4.0),
                    ],
                    frame_stroke,
                );
                outer_painter.text(
                    Pos2::new(sx, plot_rect.bottom() + 5.0),
                    Align2::CENTER_TOP,
                    format_tick(tx, x_ticks.step),
                    tick_font.clone(),
                    weak_text,
                );
            }
        }

        for &ty in &y_ticks.values {
            let sy = data_to_screen(self.view_bounds.x_min, ty, plot_rect, self.view_bounds).y;
            if sy >= plot_rect.top() - 0.5 && sy <= plot_rect.bottom() + 0.5 {
                outer_painter.line_segment(
                    [Pos2::new(plot_rect.left(), sy), Pos2::new(plot_rect.right(), sy)],
                    Stroke::new(1.0_f32, grid_color),
                );
                outer_painter.line_segment(
                    [
                        Pos2::new(plot_rect.left() - 4.0, sy),
                        Pos2::new(plot_rect.left(), sy),
                    ],
                    frame_stroke,
                );
                outer_painter.text(
                    Pos2::new(plot_rect.left() - 6.0, sy),
                    Align2::RIGHT_CENTER,
                    format_tick(ty, y_ticks.step),
                    tick_font.clone(),
                    weak_text,
                );
            }
        }

        // Axis titles.
        if !x_label.is_empty() {
            outer_painter.text(
                Pos2::new(plot_rect.center().x, outer_rect.bottom() - 2.0),
                Align2::CENTER_BOTTOM,
                x_label,
                label_font.clone(),
                text_color,
            );
        }
        if !y_label.is_empty() {
            // Concise left-aligned header label inside top of Y gutter (avoids rotated glyph artifacts).
            let mut y_galley_text = y_label.to_string();
            if y_galley_text.chars().count() > 9 {
                y_galley_text = y_galley_text.chars().take(8).collect::<String>() + "…";
            }
            outer_painter.text(
                Pos2::new(outer_rect.left() + 4.0, outer_rect.top() + 2.0),
                Align2::LEFT_TOP,
                y_galley_text,
                label_font,
                text_color,
            );
        }

        let telemetry = self.telemetry();
        let clipped_painter = ui.painter().with_clip_rect(plot_rect);

        // Headless / non-GL fallback texture (painted only when GPU callback has not activated).
        if !telemetry.gpu_active
            && let Some(tex) = &self.fallback_texture
        {
            let top_left = data_to_screen(
                self.data_bounds.x_min,
                self.data_bounds.y_max,
                plot_rect,
                self.view_bounds,
            );
            let bottom_right = data_to_screen(
                self.data_bounds.x_max,
                self.data_bounds.y_min,
                plot_rect,
                self.view_bounds,
            );
            let img_rect = Rect::from_min_max(top_left, bottom_right);
            clipped_painter.image(
                tex.id(),
                img_rect,
                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Schedule native OpenGL scatter paint callback over `plot_rect`.
        let resources = Arc::clone(&self.resources);
        let view_for_gl = self.view_bounds;
        let callback = PaintCallback {
            rect: plot_rect,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let mut res = resources
                    .lock()
                    .expect("gpu scatter resources mutex poisoned");
                res.paint(painter.gl(), &info, view_for_gl);
            })),
        };
        clipped_painter.add(callback);

        // Crisp vector overlays (smoothers, regression fits, reference curves).
        for &(pts, color, width) in overlay_lines {
            let mut segment: Vec<Pos2> = Vec::with_capacity(pts.len());
            for &(x, y) in pts {
                if x.is_finite() && y.is_finite() {
                    segment.push(data_to_screen(x, y, plot_rect, self.view_bounds));
                } else if segment.len() >= 2 {
                    clipped_painter.add(Shape::line(
                        std::mem::take(&mut segment),
                        Stroke::new(width, color),
                    ));
                } else {
                    segment.clear();
                }
            }
            if segment.len() >= 2 {
                clipped_painter.add(Shape::line(segment, Stroke::new(width, color)));
            }
        }

        // Crisp vector point labels.
        let pt_label_font = FontId::proportional(10.5);
        let label_bg = Color32::from_rgba_unmultiplied(
            plot_bg.r(),
            plot_bg.g(),
            plot_bg.b(),
            210,
        );
        let visible_label_zone = plot_rect.expand(24.0);
        for ((x, y), label) in overlay_labels {
            if !x.is_finite() || !y.is_finite() || label.is_empty() {
                continue;
            }
            let pos = data_to_screen(*x, *y, plot_rect, self.view_bounds);
            if !visible_label_zone.contains(pos) {
                continue;
            }
            clipped_painter.circle_stroke(pos, 4.0, Stroke::new(1.5_f32, BRUSH_STROKE_COLOR));
            let text_pos = Pos2::new(pos.x + 6.0, pos.y - 6.0);
            let galley = clipped_painter.layout_no_wrap(
                label.clone(),
                pt_label_font.clone(),
                text_color,
            );
            let pill = Rect::from_min_size(
                Pos2::new(text_pos.x - 2.0, text_pos.y - galley.size().y - 1.0),
                galley.size() + Vec2::new(4.0, 2.0),
            );
            clipped_painter.rect_filled(pill, CornerRadius::same(2), label_bg);
            clipped_painter.galley(
                Pos2::new(text_pos.x, text_pos.y - galley.size().y),
                galley,
                text_color,
            );
        }

        // Translucent orange brush selection rectangle during active drag.
        if self.brush_dragged
            && let (Some((x0, y0)), Some((x1, y1))) = (self.brush_start, self.brush_end)
        {
            let p0 = data_to_screen(x0, y0, plot_rect, self.view_bounds);
            let p1 = data_to_screen(x1, y1, plot_rect, self.view_bounds);
            let rect = Rect::from_two_pos(p0, p1);
            let fill = Color32::from_rgba_unmultiplied(
                BRUSH_STROKE_COLOR.r(),
                BRUSH_STROKE_COLOR.g(),
                BRUSH_STROKE_COLOR.b(),
                BRUSH_FILL_ALPHA,
            );
            clipped_painter.rect(
                rect,
                CornerRadius::ZERO,
                fill,
                Stroke::new(1.5_f32, BRUSH_STROKE_COLOR),
                StrokeKind::Inside,
            );
        }

        // Plot frame border on top.
        outer_painter.rect_stroke(plot_rect, CornerRadius::ZERO, frame_stroke, StrokeKind::Outside);

        // Subtle corner status badge (point count + GPU indicator when active).
        let badge_count = if telemetry.vertex_count > 0 {
            telemetry.vertex_count
        } else {
            self.total_point_count
        };
        if badge_count > 0 || telemetry.gpu_active {
            let count_str = format_point_count(badge_count);
            let badge_text = if telemetry.gpu_active {
                format!("{count_str} · GPU")
            } else {
                count_str
            };
            let badge_font = FontId::proportional(10.0);
            let galley = clipped_painter.layout_no_wrap(badge_text, badge_font, weak_text);
            let pad = Vec2::new(6.0, 2.5);
            let badge_size = galley.size() + pad * 2.0;
            let badge_rect = Rect::from_min_size(
                Pos2::new(plot_rect.right() - badge_size.x - 6.0, plot_rect.top() + 6.0),
                badge_size,
            );
            let pill_bg = Color32::from_rgba_unmultiplied(
                visuals.panel_fill.r(),
                visuals.panel_fill.g(),
                visuals.panel_fill.b(),
                205,
            );
            clipped_painter.rect_filled(badge_rect, CornerRadius::same(4), pill_bg);
            clipped_painter.rect_stroke(
                badge_rect,
                CornerRadius::same(4),
                Stroke::new(0.75_f32, grid_color),
                StrokeKind::Inside,
            );
            clipped_painter.galley(badge_rect.min + pad, galley, weak_text);
        }

        GpuScatterResponse {
            plot_rect,
            brushed_rect,
            cleared_selection,
            telemetry,
        }
    }
}

// ---------------------------------------------------------------------------
// Coordinate Transforms, Ticks & Formatting Helpers
// ---------------------------------------------------------------------------

fn clamp_to_rect(pos: Pos2, rect: Rect) -> Pos2 {
    Pos2::new(
        pos.x.clamp(rect.left(), rect.right()),
        pos.y.clamp(rect.top(), rect.bottom()),
    )
}

fn screen_to_data(pos: Pos2, plot_rect: Rect, view: GpuViewBounds) -> (f64, f64) {
    let w = (plot_rect.width() as f64).max(1.0);
    let h = (plot_rect.height() as f64).max(1.0);
    let u = ((pos.x - plot_rect.left()) as f64) / w;
    let v = ((plot_rect.bottom() - pos.y) as f64) / h;
    (view.x_min + u * view.span_x(), view.y_min + v * view.span_y())
}

fn data_to_screen(x: f64, y: f64, plot_rect: Rect, view: GpuViewBounds) -> Pos2 {
    let u = (x - view.x_min) / view.span_x();
    let v = (y - view.y_min) / view.span_y();
    Pos2::new(
        plot_rect.left() + (u as f32) * plot_rect.width(),
        plot_rect.bottom() - (v as f32) * plot_rect.height(),
    )
}

struct NiceTicks {
    values: Vec<f64>,
    step: f64,
}

fn nice_ticks(min: f64, max: f64, target_count: usize) -> NiceTicks {
    let span = safe_span(min, max);
    let rough_step = span / (target_count.max(2) as f64);
    let step = nice_step(rough_step);
    if !step.is_finite() || step <= 0.0 {
        return NiceTicks {
            values: vec![min, max],
            step: span,
        };
    }

    let first = (min / step).ceil() * step;
    let mut values = Vec::with_capacity(target_count + 4);
    let mut cur = first;
    let eps = step * 1e-6;
    for _ in 0..32 {
        if cur > max + eps {
            break;
        }
        // Snap near-zero values so labels never print "-0".
        let v = if cur.abs() < eps { 0.0 } else { cur };
        values.push(v);
        cur += step;
    }
    NiceTicks { values, step }
}

fn nice_step(rough: f64) -> f64 {
    if !rough.is_finite() || rough <= 0.0 {
        return 1.0;
    }
    let exp = rough.log10().floor();
    let pow10 = 10.0_f64.powf(exp);
    let frac = rough / pow10;
    let nice = if frac <= 1.5 {
        1.0
    } else if frac <= 3.0 {
        2.0
    } else if frac <= 7.0 {
        5.0
    } else {
        10.0
    };
    nice * pow10
}

fn format_tick(val: f64, step: f64) -> String {
    if val == 0.0 {
        return "0".to_string();
    }
    let abs = val.abs();
    if !(1e-3..1e6).contains(&abs) {
        return format!("{val:.2e}");
    }
    let decimals = if step >= 1.0 {
        0
    } else {
        ((-step.log10()).ceil().clamp(0.0, 6.0)) as usize
    };
    format!("{val:.decimals$}")
}

fn format_point_count(count: usize) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M pts", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}k pts", count as f64 / 1_000.0)
    } else {
        format!("{count} pts")
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, MouseWheelUnit, RawInput};

    fn sample_key(x_col: &str, y_col: &str, dataset_version: u64, state_gen: u64) -> GpuPlotKey {
        GpuPlotKey {
            dataset_version,
            x_col: x_col.to_string(),
            y_col: y_col.to_string(),
            color_col: None,
            wrap_level: None,
            state_gen,
        }
    }

    fn sample_payload(
        x_min: f64,
        x_max: f64,
        y_min: f64,
        y_max: f64,
        with_preview: bool,
    ) -> GpuVertexPayload {
        let mut bytes = Vec::with_capacity(4 * VERTEX_STRIDE_BYTES);
        pack_vertex(&mut bytes, 0.0, 0.0, [0x5b, 0x7d, 0x9e, 0xff]);
        pack_vertex(
            &mut bytes,
            (x_max - x_min) as f32,
            (y_max - y_min) as f32,
            [0x5b, 0x7d, 0x9e, 0xff],
        );
        let preview = if with_preview {
            Some((16, 12, vec![180u8; 16 * 12 * 4]))
        } else {
            None
        };
        GpuVertexPayload {
            origin_x: x_min,
            origin_y: y_min,
            x_min,
            x_max,
            y_min,
            y_max,
            count: 2,
            bytes,
            selected_bytes: Vec::new(),
            selected_count: 0,
            cpu_preview_rgba: preview,
        }
    }

    #[test]
    fn view_bounds_pan_zoom_and_degenerate_guards() {
        let b = GpuViewBounds::new(0.0, 100.0, -50.0, 50.0);
        assert!((b.span_x() - 100.0).abs() < 1e-12);
        assert!((b.span_y() - 100.0).abs() < 1e-12);

        // Pan shifts both ends equally without changing span.
        let panned = b.pan(25.0, -10.0);
        assert!((panned.x_min - 25.0).abs() < 1e-12);
        assert!((panned.x_max - 125.0).abs() < 1e-12);
        assert!((panned.y_min - -60.0).abs() < 1e-12);
        assert!((panned.y_max - 40.0).abs() < 1e-12);

        // Zoom about cursor keeps cursor at identical fractional position.
        let cx = 20.0;
        let cy = 0.0;
        let zoomed = b.zoom_about(cx, cy, 0.5);
        assert!((zoomed.span_x() - 50.0).abs() < 1e-12);
        assert!((zoomed.span_y() - 50.0).abs() < 1e-12);
        let frac_before = (cx - b.x_min) / b.span_x();
        let frac_after = (cx - zoomed.x_min) / zoomed.span_x();
        assert!(
            (frac_before - frac_after).abs() < 1e-12,
            "anchor fraction drifted: {frac_before} vs {frac_after}"
        );

        // Degenerate zero-span bounds remain strictly positive and finite.
        let raw_degen = GpuViewBounds {
            x_min: 42.0,
            x_max: 42.0,
            y_min: f64::NAN,
            y_max: f64::INFINITY,
        };
        assert!(raw_degen.span_x() >= MIN_VIEW_SPAN);
        assert!(raw_degen.span_y() >= MIN_VIEW_SPAN);

        let sanitized = GpuViewBounds::new(42.0, 42.0, 7.0, 7.0);
        assert!(sanitized.span_x() >= 1.0 - 1e-9);
        assert!(sanitized.span_y() >= 1.0 - 1e-9);

        // Extreme zoom-in clamps at MIN_VIEW_SPAN instead of collapsing to zero.
        let deep = b.zoom_about(50.0, 0.0, 1e-30);
        assert!(deep.span_x() >= MIN_VIEW_SPAN);
        assert!(deep.span_y() >= MIN_VIEW_SPAN);

        // Pad expands symmetrically.
        let padded = GpuViewBounds::new(0.0, 10.0, 0.0, 20.0).pad(0.1);
        assert!((padded.x_min - -1.0).abs() < 1e-12);
        assert!((padded.x_max - 11.0).abs() < 1e-12);
        assert!((padded.y_min - -2.0).abs() < 1e-12);
        assert!((padded.y_max - 22.0).abs() < 1e-12);
    }

    #[test]
    fn canvas_cache_key_and_view_preservation() {
        let mut canvas = GpuScatterCanvas::new();
        let k1 = sample_key("x", "y", 1, 0);
        assert!(canvas.needs_upload(&k1));

        canvas.stage_payload(k1.clone(), sample_payload(0.0, 100.0, 0.0, 50.0, false));
        assert!(!canvas.needs_upload(&k1), "unchanged key must reuse cached buffer");

        // User zooms/pans the viewport.
        let custom_view = GpuViewBounds::new(20.0, 40.0, 10.0, 20.0);
        canvas.set_view_bounds(custom_view);
        assert_eq!(canvas.view_bounds(), custom_view);

        // Updating only `state_gen` triggers re-upload (selection colors changed) while preserving pan/zoom!
        let k1_sel = sample_key("x", "y", 1, 1);
        assert!(canvas.needs_upload(&k1_sel));
        canvas.stage_payload(k1_sel.clone(), sample_payload(0.0, 100.0, 0.0, 50.0, false));
        assert!(!canvas.needs_upload(&k1_sel));
        assert_eq!(
            canvas.view_bounds(),
            custom_view,
            "state_gen-only update must preserve current pan/zoom view"
        );

        // Changing columns resets the viewport to the new padded data bounds.
        let k2 = sample_key("x", "z", 1, 1);
        assert!(canvas.needs_upload(&k2));
        canvas.stage_payload(k2, sample_payload(0.0, 100.0, 1000.0, 2000.0, false));
        assert!(
            canvas.view_bounds().y_min > 900.0 && canvas.view_bounds().y_max > 2000.0,
            "column change must reset view to new data bounds, got {:?}",
            canvas.view_bounds()
        );

        // Explicit reset_view returns to padded data bounds after panning.
        canvas.set_view_bounds(GpuViewBounds::new(1.0, 2.0, 1.0, 2.0));
        canvas.reset_view();
        assert!(canvas.view_bounds().y_max > 2000.0);
    }

    #[test]
    fn adaptive_point_style_tiers() {
        assert_eq!(adaptive_point_style(5_000), (4.5, 0.85));
        assert_eq!(adaptive_point_style(10_000), (4.5, 0.85));
        assert_eq!(adaptive_point_style(50_000), (3.0, 0.55));
        assert_eq!(adaptive_point_style(1_000_000), (2.0, 0.25));
        assert_eq!(adaptive_point_style(10_000_000), (1.5, 0.12));
    }

    #[test]
    fn headless_show_fallback_brush_and_scroll_zoom() {
        let ctx = egui::Context::default();
        let mut canvas = GpuScatterCanvas::new();
        let key = sample_key("temp", "yield", 1, 0);
        canvas.stage_payload(key, sample_payload(0.0, 100.0, 0.0, 100.0, true));
        canvas.set_view_bounds(GpuViewBounds::new(0.0, 100.0, 0.0, 100.0));

        let size = Vec2::new(400.0, 300.0);
        let id = Id::new("test_gpu_scatter");
        let overlay_pts = [(10.0, 10.0), (90.0, 90.0)];
        let overlays: &[OverlayLine<'_>] = &[(&overlay_pts, Color32::RED, 1.5)];
        let labels = vec![((50.0, 50.0), "mid".to_string())];

        // Frame 1: initial headless render with fallback preview texture and overlays.
        let mut resp1 = None;
        let out1 = ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                resp1 = Some(canvas.show(ui, id, size, "Temp", "Yield", overlays, &labels));
            });
        });
        let resp1 = resp1.expect("frame 1 produced response");
        assert!(
            !out1.shapes.is_empty(),
            "headless show must emit non-empty paint shapes"
        );
        assert!(
            !resp1.telemetry.gpu_active,
            "headless Context::run has no GL callback execution"
        );
        assert!(resp1.brushed_rect.is_none());
        let plot_rect = resp1.plot_rect;
        assert!(plot_rect.width() > 100.0 && plot_rect.height() > 100.0);

        // Frame 2-4: primary mouse drag across the middle 50% of the plot emits BrushRect.
        let p_start = Pos2::new(
            plot_rect.left() + plot_rect.width() * 0.25,
            plot_rect.bottom() - plot_rect.height() * 0.25,
        );
        let p_end = Pos2::new(
            plot_rect.left() + plot_rect.width() * 0.75,
            plot_rect.bottom() - plot_rect.height() * 0.75,
        );

        let run_frame = |events: Vec<Event>, canvas: &mut GpuScatterCanvas| -> GpuScatterResponse {
            let mut r = None;
            let input = RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    r = Some(canvas.show(ui, id, size, "Temp", "Yield", &[], &[]));
                });
            });
            r.expect("frame produced response")
        };

        // Press at p_start.
        let _ = run_frame(
            vec![
                Event::PointerMoved(p_start),
                Event::PointerButton {
                    pos: p_start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut canvas,
        );
        // Drag to p_end.
        let _ = run_frame(vec![Event::PointerMoved(p_end)], &mut canvas);
        // Release at p_end.
        let release_resp = run_frame(
            vec![
                Event::PointerMoved(p_end),
                Event::PointerButton {
                    pos: p_end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut canvas,
        );
        let brush = release_resp
            .brushed_rect
            .expect("primary drag release must emit BrushRect");
        assert!(
            (brush.x_min - 25.0).abs() < 1.5 && (brush.x_max - 75.0).abs() < 1.5,
            "unexpected brushed X range: {brush:?}"
        );
        assert!(
            (brush.y_min - 25.0).abs() < 1.5 && (brush.y_max - 75.0).abs() < 1.5,
            "unexpected brushed Y range: {brush:?}"
        );

        // Frame 5: scroll wheel up while hovering plot center zooms in.
        let span_before = canvas.view_bounds().span_x();
        let center = plot_rect.center();
        let _ = run_frame(
            vec![
                Event::PointerMoved(center),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, 60.0),
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut canvas,
        );
        let span_after = canvas.view_bounds().span_x();
        assert!(
            span_after < span_before,
            "positive scroll wheel must zoom in: before={span_before}, after={span_after}"
        );

        // Frame 6-7: plain primary click clears selection.
        let _ = run_frame(
            vec![
                Event::PointerMoved(center),
                Event::PointerButton {
                    pos: center,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut canvas,
        );
        let click_resp = run_frame(
            vec![
                Event::PointerMoved(center),
                Event::PointerButton {
                    pos: center,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut canvas,
        );
        assert!(
            click_resp.cleared_selection,
            "plain primary click must emit cleared_selection"
        );
        assert!(click_resp.brushed_rect.is_none());
    }
}
