//! Level-of-detail (LOD) decimation, 2D pixel-grid density rasterization, and
//! relative-`f32` GPU vertex packing for high-volume plots (GPL-3.0-or-later).
//!
//! Clean-room implementation (ADR-0006): pure safe Rust, deterministic across
//! runs and platforms, zero `unsafe` blocks, and zero additional dependencies.

/// Point-count threshold above which scatter plots switch from vector markers
/// to a 2D pixel-grid density raster.
pub const DENSE_SCATTER_THRESHOLD: usize = 50_000;

/// Point-count threshold above which interactive scatter views prefer packed
/// GPU vertex buffers over CPU-tessellated markers.
pub const GPU_SCATTER_THRESHOLD: usize = 5_000;

/// Byte stride per packed vertex in [`RelativeVertexBuffer`] (`dx: f32`,
/// `dy: f32`, `color_rgba: u32`).
pub const GPU_VERTEX_STRIDE_BYTES: usize = 12;

/// Bucket state for M4 pixel-envelope line decimation.
#[derive(Clone, Copy)]
struct M4Bucket {
    first: (usize, [f64; 2]),
    min_y: (usize, [f64; 2]),
    max_y: (usize, [f64; 2]),
    last: (usize, [f64; 2]),
}

impl M4Bucket {
    #[inline]
    fn new(seq: usize, pt: [f64; 2]) -> Self {
        let entry = (seq, pt);
        Self {
            first: entry,
            min_y: entry,
            max_y: entry,
            last: entry,
        }
    }

    #[inline]
    fn update(&mut self, seq: usize, pt: [f64; 2]) {
        let [x, y] = pt;
        if x < self.first.1[0] {
            self.first = (seq, pt);
        }
        if x >= self.last.1[0] {
            self.last = (seq, pt);
        }
        if y < self.min_y.1[1] {
            self.min_y = (seq, pt);
        }
        if y > self.max_y.1[1] {
            self.max_y = (seq, pt);
        }
    }

    #[inline]
    fn emit_into(self, out: &mut Vec<[f64; 2]>) {
        let mut items = [self.first, self.min_y, self.max_y, self.last];
        items.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]).then_with(|| a.0.cmp(&b.0)));

        let mut prev_seq: Option<usize> = None;
        let mut prev_pt: Option<[f64; 2]> = None;
        for (seq, pt) in items {
            if prev_seq == Some(seq) {
                continue;
            }
            if let Some(last_pt) = prev_pt
                && last_pt[0].to_bits() == pt[0].to_bits()
                && last_pt[1].to_bits() == pt[1].to_bits()
            {
                prev_seq = Some(seq);
                continue;
            }
            out.push(pt);
            prev_seq = Some(seq);
            prev_pt = Some(pt);
        }
    }
}

#[inline]
fn normalized_frac(val: f64, lo: f64, hi: f64) -> f64 {
    let span = hi - lo;
    if span.is_finite() && span > 0.0 {
        (val - lo) / span
    } else {
        let half_lo = lo * 0.5;
        let half_hi = hi * 0.5;
        let half_span = half_hi - half_lo;
        if half_span > 0.0 {
            (val * 0.5 - half_lo) / half_span
        } else {
            0.0
        }
    }
}

#[inline]
fn bucket_index(x: f64, x_min: f64, x_max: f64, width: usize) -> usize {
    if width <= 1 || x <= x_min {
        return 0;
    }
    if x >= x_max {
        return width - 1;
    }
    let frac = normalized_frac(x, x_min, x_max);
    let raw = (frac * width as f64).floor();
    if !raw.is_finite() || raw <= 0.0 {
        0
    } else {
        (raw as usize).min(width - 1)
    }
}

#[inline]
fn midpoint(lo: f64, hi: f64) -> f64 {
    if !lo.is_finite() || !hi.is_finite() {
        return 0.0;
    }
    let diff = hi - lo;
    if diff.is_finite() {
        lo + 0.5 * diff
    } else {
        0.5 * lo + 0.5 * hi
    }
}

/// Internal M4 decimation over a cloneable finite-point iterator factory so
/// callers with slices or tuple arrays avoid intermediate allocations.
pub(crate) fn decimate_line_m4_iter<I>(iter: I, pixel_width: usize) -> Vec<[f64; 2]>
where
    I: Iterator<Item = [f64; 2]> + Clone,
{
    let w = pixel_width.max(1);
    let max_out = w.saturating_mul(4);

    let mut finite_count = 0usize;
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for [x, y] in iter.clone() {
        if x.is_finite() && y.is_finite() {
            finite_count += 1;
            if x < x_min {
                x_min = x;
            }
            if x > x_max {
                x_max = x;
            }
        }
    }

    if finite_count == 0 {
        return Vec::new();
    }
    if finite_count <= max_out {
        let mut out = Vec::with_capacity(finite_count);
        for [x, y] in iter {
            if x.is_finite() && y.is_finite() {
                out.push([x, y]);
            }
        }
        return out;
    }

    let mut buckets: Vec<Option<M4Bucket>> = vec![None; w];
    for (seq, [x, y]) in iter.enumerate() {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        let b = bucket_index(x, x_min, x_max, w);
        match &mut buckets[b] {
            Some(bucket) => bucket.update(seq, [x, y]),
            slot @ None => *slot = Some(M4Bucket::new(seq, [x, y])),
        }
    }

    let mut out = Vec::with_capacity(max_out.min(finite_count));
    for bucket in buckets.into_iter().flatten() {
        bucket.emit_into(&mut out);
    }
    out
}

/// Decimate a 2D line series with the M4 pixel-envelope algorithm.
///
/// Filters non-finite points; if the finite count is at most
/// `4 * pixel_width.max(1)`, all finite points are returned unchanged.
/// Otherwise `[x_min, x_max]` is partitioned into `pixel_width.max(1)` column
/// buckets and each non-empty bucket emits up to four deduplicated extrema
/// `(first, min_y, max_y, last)` in `x`-order (`<= 4 * pixel_width.max(1)`
/// points total), preserving the exact vertical pixel envelope in `O(N)` time
/// and `O(pixel_width)` memory.
#[must_use]
pub fn decimate_line_m4(points: &[[f64; 2]], pixel_width: usize) -> Vec<[f64; 2]> {
    decimate_line_m4_iter(points.iter().copied(), pixel_width)
}

/// Decimate parallel `xs` and `ys` line slices with the M4 pixel-envelope
/// algorithm.
///
/// Processes `xs.len().min(ys.len())` pairs with the same exact vertical
/// pixel-envelope guarantees as [`decimate_line_m4`].
#[must_use]
pub fn decimate_line_m4_slices(xs: &[f64], ys: &[f64], pixel_width: usize) -> Vec<[f64; 2]> {
    decimate_line_m4_iter(
        xs.iter().copied().zip(ys.iter().copied()).map(|(x, y)| [x, y]),
        pixel_width,
    )
}

/// 2D pixel-grid density aggregation over a scatter viewport.
///
/// Cell `(row, col)` is stored at index `row * width + col` where row `0` is
/// the top of the viewport (`y_max`) and row `height - 1` is the bottom
/// (`y_min`).
#[derive(Debug, Clone, PartialEq)]
pub struct DensityGrid2D {
    pub width: usize,
    pub height: usize,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub counts: Vec<u32>,
    pub selected_counts: Vec<u32>,
    pub max_count: u32,
    pub total_points: u64,
    pub selected_points: u64,
}

/// Bin an iterator of `(x, y, is_selected)` points onto a `width x height`
/// 2D pixel grid over `x_range` and `y_range`.
///
/// Non-finite points and points outside `[x_min, x_max] x [y_min, y_max]` are
/// skipped. Row `0` corresponds to `y_max` and row `height - 1` to `y_min`.
#[must_use]
pub fn bin_scatter_2d_iter<I>(
    iter: I,
    x_range: (f64, f64),
    y_range: (f64, f64),
    width: usize,
    height: usize,
) -> DensityGrid2D
where
    I: Iterator<Item = (f64, f64, bool)>,
{
    let width = width.max(1);
    let height = height.max(1);
    let (x_min, x_max) = if x_range.0 <= x_range.1 {
        x_range
    } else {
        (x_range.1, x_range.0)
    };
    let (y_min, y_max) = if y_range.0 <= y_range.1 {
        y_range
    } else {
        (y_range.1, y_range.0)
    };

    let cell_count = width.saturating_mul(height);
    let mut counts = vec![0u32; cell_count];
    let mut selected_counts = vec![0u32; cell_count];
    let mut max_count = 0u32;
    let mut total_points = 0u64;
    let mut selected_points = 0u64;

    if !x_min.is_finite() || !x_max.is_finite() || !y_min.is_finite() || !y_max.is_finite() {
        return DensityGrid2D {
            width,
            height,
            x_min,
            x_max,
            y_min,
            y_max,
            counts,
            selected_counts,
            max_count,
            total_points,
            selected_points,
        };
    }

    let x_span = x_max - x_min;
    let y_span = y_max - y_min;
    let x_fast = x_span.is_finite() && x_span > 0.0;
    let y_fast = y_span.is_finite() && y_span > 0.0;
    let x_scale = if x_fast { width as f64 / x_span } else { 0.0 };
    let y_scale = if y_fast { height as f64 / y_span } else { 0.0 };

    for (x, y, is_selected) in iter {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        if x < x_min || x > x_max || y < y_min || y > y_max {
            continue;
        }

        let col = if width == 1 {
            0
        } else if x_max == x_min {
            width / 2
        } else if x_fast {
            let raw = ((x - x_min) * x_scale).floor();
            if raw <= 0.0 {
                0
            } else {
                (raw as usize).min(width - 1)
            }
        } else {
            let raw = (normalized_frac(x, x_min, x_max) * width as f64).floor();
            if !raw.is_finite() || raw <= 0.0 {
                0
            } else {
                (raw as usize).min(width - 1)
            }
        };

        let row = if height == 1 {
            0
        } else if y_max == y_min {
            height / 2
        } else if y_fast {
            let raw = ((y_max - y) * y_scale).floor();
            if raw <= 0.0 {
                0
            } else {
                (raw as usize).min(height - 1)
            }
        } else {
            let frac = 1.0 - normalized_frac(y, y_min, y_max);
            let raw = (frac * height as f64).floor();
            if !raw.is_finite() || raw <= 0.0 {
                0
            } else {
                (raw as usize).min(height - 1)
            }
        };

        let idx = row * width + col;
        let next = counts[idx].saturating_add(1);
        counts[idx] = next;
        if next > max_count {
            max_count = next;
        }
        total_points += 1;

        if is_selected {
            selected_counts[idx] = selected_counts[idx].saturating_add(1);
            selected_points += 1;
        }
    }

    DensityGrid2D {
        width,
        height,
        x_min,
        x_max,
        y_min,
        y_max,
        counts,
        selected_counts,
        max_count,
        total_points,
        selected_points,
    }
}

/// Bin parallel `xs` and `ys` scatter slices (with an optional selection mask)
/// onto a `width x height` 2D pixel grid.
#[must_use]
pub fn bin_scatter_2d_slices(
    xs: &[f64],
    ys: &[f64],
    selected: Option<&[bool]>,
    x_range: (f64, f64),
    y_range: (f64, f64),
    width: usize,
    height: usize,
) -> DensityGrid2D {
    let n = xs.len().min(ys.len());
    let iter = (0..n).map(|i| {
        let is_sel = selected.and_then(|s| s.get(i).copied()).unwrap_or(false);
        (xs[i], ys[i], is_sel)
    });
    bin_scatter_2d_iter(iter, x_range, y_range, width, height)
}

#[inline]
fn lerp_channel(a: f64, b: f64, t: f64) -> u8 {
    (a + (b - a) * t).round().clamp(0.0, 255.0) as u8
}

/// Render a [`DensityGrid2D`] to a straight-alpha RGBA8 buffer (`width * height * 4`).
///
/// Row `0` is the top of the image (`y_max`). Empty cells are transparent
/// `[0, 0, 0, 0]`; non-empty cells use a log-perceptual ramp
/// `t = ln(1 + count) / ln(1 + max_count)` so both sparse outliers and dense
/// clusters stay legible. Cells containing selected points highlight in
/// `selected_rgb`.
#[must_use]
pub fn render_density_rgba(
    grid: &DensityGrid2D,
    dark_mode: bool,
    base_rgb: [u8; 3],
    selected_rgb: [u8; 3],
) -> Vec<u8> {
    let total_cells = grid.width.saturating_mul(grid.height);
    let mut rgba = vec![0u8; total_cells.saturating_mul(4)];
    if grid.max_count == 0 || total_cells == 0 {
        return rgba;
    }

    let denom = (1.0 + f64::from(grid.max_count)).ln().max(1e-12);
    let br = f64::from(base_rgb[0]);
    let bg = f64::from(base_rgb[1]);
    let bb = f64::from(base_rgb[2]);
    let sr = f64::from(selected_rgb[0]);
    let sg = f64::from(selected_rgb[1]);
    let sb = f64::from(selected_rgb[2]);

    // Precompute ramp endpoints for base color.
    // Light mode: translucent soft tint -> deep saturated core.
    // Dark mode: translucent base tint -> luminous core highlight.
    let (low_r, low_g, low_b, high_r, high_g, high_b) = if dark_mode {
        (
            br * 0.85,
            bg * 0.85,
            bb * 0.85,
            br + (255.0 - br) * 0.35,
            bg + (255.0 - bg) * 0.35,
            bb + (255.0 - bb) * 0.35,
        )
    } else {
        (
            br + (255.0 - br) * 0.28,
            bg + (255.0 - bg) * 0.28,
            bb + (255.0 - bb) * 0.28,
            br * 0.58,
            bg * 0.58,
            bb * 0.58,
        )
    };

    for idx in 0..total_cells {
        let count = grid.counts.get(idx).copied().unwrap_or(0);
        if count == 0 {
            continue;
        }
        let t = ((1.0 + f64::from(count)).ln() / denom).clamp(0.0, 1.0);
        let mut r = low_r + (high_r - low_r) * t;
        let mut g = low_g + (high_g - low_g) * t;
        let mut b = low_b + (high_b - low_b) * t;
        let mut a = 96.0 + 154.0 * t;

        let sel_count = grid.selected_counts.get(idx).copied().unwrap_or(0);
        if sel_count > 0 {
            let sel_frac = (f64::from(sel_count) / f64::from(count)).clamp(0.0, 1.0);
            let blend = 0.65 + 0.35 * sel_frac;
            r += (sr - r) * blend;
            g += (sg - g) * blend;
            b += (sb - b) * blend;
            a = a.max(215.0 + 40.0 * sel_frac);
        }

        let px = idx * 4;
        rgba[px] = lerp_channel(r, r, 0.0);
        rgba[px + 1] = lerp_channel(g, g, 0.0);
        rgba[px + 2] = lerp_channel(b, b, 0.0);
        rgba[px + 3] = lerp_channel(a, a, 0.0);
    }

    rgba
}

/// Encode a straight-alpha RGBA8 pixel buffer as deterministic PNG bytes.
///
/// # Errors
/// Returns an error string if dimensions are zero, overflow, do not match
/// `rgba.len()`, or if the PNG encoder fails.
pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("PNG dimensions must be non-zero".to_string());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "PNG byte length overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer length mismatch: got {}, expected {} ({width}x{height}x4)",
            rgba.len(),
            expected
        ));
    }

    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

const BASE64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode arbitrary bytes as standard RFC 4648 base64 with `=` padding.
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(BASE64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(BASE64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(BASE64_TABLE[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(BASE64_TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(BASE64_TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(BASE64_TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(BASE64_TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(BASE64_TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// GPU vertex buffer storing coordinates as `f32` offsets relative to an `f64`
/// origin so large coordinate magnitudes (such as Unix timestamps near `1.7e9`)
/// retain full sub-millisecond precision on GPU upload.
///
/// Each packed vertex occupies [`GPU_VERTEX_STRIDE_BYTES`] (12 bytes):
/// `dx: f32`, `dy: f32`, `color_rgba: u32` in native byte order.
#[derive(Debug, Clone, PartialEq)]
pub struct RelativeVertexBuffer {
    pub origin_x: f64,
    pub origin_y: f64,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub count: usize,
    pub bytes: Vec<u8>,
}

/// Pack 8-bit `(r, g, b, a)` channels into a little-endian `u32` color word.
#[must_use]
pub const fn pack_rgba_u32(r: u8, g: u8, b: u8, a: u8) -> u32 {
    u32::from_le_bytes([r, g, b, a])
}

/// Pack an iterator of `(x, y, rgba)` points into a [`RelativeVertexBuffer`]
/// centered at the midpoint of `bounds = (x_min, x_max, y_min, y_max)`.
///
/// Non-finite points are skipped.
#[must_use]
pub fn pack_relative_vertices_iter<I>(
    bounds: (f64, f64, f64, f64),
    estimated_len: usize,
    iter: I,
) -> RelativeVertexBuffer
where
    I: Iterator<Item = (f64, f64, u32)>,
{
    let (x_min, x_max) = if bounds.0 <= bounds.1 {
        (bounds.0, bounds.1)
    } else {
        (bounds.1, bounds.0)
    };
    let (y_min, y_max) = if bounds.2 <= bounds.3 {
        (bounds.2, bounds.3)
    } else {
        (bounds.3, bounds.2)
    };

    let origin_x = midpoint(x_min, x_max);
    let origin_y = midpoint(y_min, y_max);

    let mut bytes = Vec::with_capacity(estimated_len.saturating_mul(GPU_VERTEX_STRIDE_BYTES));
    let mut count = 0usize;

    for (x, y, rgba) in iter {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        let dx = (x - origin_x) as f32;
        let dy = (y - origin_y) as f32;
        bytes.extend_from_slice(&dx.to_ne_bytes());
        bytes.extend_from_slice(&dy.to_ne_bytes());
        bytes.extend_from_slice(&rgba.to_ne_bytes());
        count += 1;
    }

    RelativeVertexBuffer {
        origin_x,
        origin_y,
        x_min: if x_min.is_finite() { x_min } else { 0.0 },
        x_max: if x_max.is_finite() { x_max } else { 0.0 },
        y_min: if y_min.is_finite() { y_min } else { 0.0 },
        y_max: if y_max.is_finite() { y_max } else { 0.0 },
        count,
        bytes,
    }
}

/// Pack parallel `xs` and `ys` slices into a [`RelativeVertexBuffer`] using a
/// single `default_rgba` color for all finite points.
#[must_use]
pub fn pack_relative_vertices_slices(
    xs: &[f64],
    ys: &[f64],
    default_rgba: u32,
) -> RelativeVertexBuffer {
    let n = xs.len().min(ys.len());
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut finite_count = 0usize;

    for i in 0..n {
        let x = xs[i];
        let y = ys[i];
        if x.is_finite() && y.is_finite() {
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
        }
    }

    if finite_count == 0 {
        return RelativeVertexBuffer {
            origin_x: 0.0,
            origin_y: 0.0,
            x_min: 0.0,
            x_max: 0.0,
            y_min: 0.0,
            y_max: 0.0,
            count: 0,
            bytes: Vec::new(),
        };
    }

    pack_relative_vertices_iter(
        (x_min, x_max, y_min, y_max),
        finite_count,
        (0..n).map(|i| (xs[i], ys[i], default_rgba)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m4_passes_through_small_series_and_filters_non_finite() {
        let pts = vec![[0.0, 1.0], [f64::NAN, 2.0], [1.0, 3.0], [2.0, f64::INFINITY], [3.0, 4.0]];
        let out = decimate_line_m4(&pts, 10);
        assert_eq!(out, vec![[0.0, 1.0], [1.0, 3.0], [3.0, 4.0]]);
    }

    #[test]
    fn m4_preserves_exact_vertical_envelope_and_caps_vertex_count() {
        let n = 100_000usize;
        let pixel_width = 400usize;
        let mut xs = Vec::with_capacity(n);
        let mut ys = Vec::with_capacity(n);
        for i in 0..n {
            let x = i as f64 / n as f64;
            let mut y = (x * 40.0).sin();
            if i == 12_345 {
                y = 42.5; // sharp positive spike
            } else if i == 67_890 {
                y = -37.25; // sharp negative spike
            }
            xs.push(x);
            ys.push(y);
        }

        let decimated = decimate_line_m4_slices(&xs, &ys, pixel_width);
        assert!(
            decimated.len() <= pixel_width * 4,
            "expected <= {} vertices, got {}",
            pixel_width * 4,
            decimated.len()
        );
        assert!(!decimated.is_empty());

        // Exact global extrema and endpoints must survive M4 decimation.
        let y_max = decimated.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        let y_min = decimated.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        assert_eq!(y_max, 42.5, "positive spike lost");
        assert_eq!(y_min, -37.25, "negative spike lost");
        assert_eq!(decimated.first().copied(), Some([xs[0], ys[0]]));
        assert_eq!(decimated.last().copied(), Some([xs[n - 1], ys[n - 1]]));

        // Output must be monotonically non-decreasing in x.
        for win in decimated.windows(2) {
            assert!(win[0][0] <= win[1][0], "non-monotonic x: {:?} > {:?}", win[0], win[1]);
        }

        // Verify per-bucket min/max y envelope matches the raw signal exactly.
        let x_min = xs[0];
        let x_max = xs[n - 1];
        let mut raw_min = vec![f64::INFINITY; pixel_width];
        let mut raw_max = vec![f64::NEG_INFINITY; pixel_width];
        for i in 0..n {
            let b = bucket_index(xs[i], x_min, x_max, pixel_width);
            raw_min[b] = raw_min[b].min(ys[i]);
            raw_max[b] = raw_max[b].max(ys[i]);
        }
        let mut dec_min = vec![f64::INFINITY; pixel_width];
        let mut dec_max = vec![f64::NEG_INFINITY; pixel_width];
        for [x, y] in &decimated {
            let b = bucket_index(*x, x_min, x_max, pixel_width);
            dec_min[b] = dec_min[b].min(*y);
            dec_max[b] = dec_max[b].max(*y);
        }
        assert_eq!(dec_min, raw_min);
        assert_eq!(dec_max, raw_max);
    }

    #[test]
    fn density_grid_conserves_counts_and_renders_log_ramp_and_selection() {
        // Put 1 point in bottom-left, 50 points in center, 10 selected points in top-right.
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut sel = Vec::new();

        xs.push(0.0);
        ys.push(0.0);
        sel.push(false);

        for _ in 0..50 {
            xs.push(5.0);
            ys.push(5.0);
            sel.push(false);
        }
        for _ in 0..10 {
            xs.push(10.0);
            ys.push(10.0);
            sel.push(true);
        }
        // Out-of-range and NaN points must be excluded cleanly.
        xs.push(f64::NAN);
        ys.push(5.0);
        sel.push(true);
        xs.push(15.0);
        ys.push(5.0);
        sel.push(false);

        let grid = bin_scatter_2d_slices(&xs, &ys, Some(&sel), (0.0, 10.0), (0.0, 10.0), 11, 11);
        assert_eq!(grid.total_points, 61);
        assert_eq!(grid.selected_points, 10);
        assert_eq!(grid.max_count, 50);
        assert_eq!(
            grid.counts.iter().map(|&c| u64::from(c)).sum::<u64>(),
            grid.total_points
        );
        assert_eq!(
            grid.selected_counts.iter().map(|&c| u64::from(c)).sum::<u64>(),
            grid.selected_points
        );

        // Verify coordinate orientation: row 0 = y_max (top), row height-1 = y_min (bottom).
        let top_right_idx = grid.width - 1;
        let bottom_left_idx = (grid.height - 1) * grid.width;
        let center_idx = 5 * grid.width + 5;
        assert_eq!(grid.counts[top_right_idx], 10);
        assert_eq!(grid.selected_counts[top_right_idx], 10);
        assert_eq!(grid.counts[bottom_left_idx], 1);
        assert_eq!(grid.counts[center_idx], 50);

        let base = [0x4a, 0x7b, 0xbb];
        let accent = [0xe3, 0x6b, 0x2c];
        let rgba_light = render_density_rgba(&grid, false, base, accent);
        assert_eq!(rgba_light.len(), 11 * 11 * 4);

        // Empty cell (top-left) must be transparent.
        assert_eq!(&rgba_light[0..4], &[0, 0, 0, 0]);
        // Sparse outlier must be visible with lower alpha than dense core.
        let alpha_sparse = rgba_light[bottom_left_idx * 4 + 3];
        let alpha_dense = rgba_light[center_idx * 4 + 3];
        assert!(alpha_sparse > 80, "sparse outlier should be visible: {alpha_sparse}");
        assert!(
            alpha_dense > alpha_sparse,
            "dense core ({alpha_dense}) should exceed sparse ({alpha_sparse})"
        );
        // Fully selected top-right cell must match selected_rgb with opaque alpha.
        assert_eq!(
            &rgba_light[top_right_idx * 4..top_right_idx * 4 + 4],
            &[accent[0], accent[1], accent[2], 255]
        );

        // Dark mode renders validly and differs on the dense core.
        let rgba_dark = render_density_rgba(&grid, true, base, accent);
        assert_ne!(
            &rgba_light[center_idx * 4..center_idx * 4 + 3],
            &rgba_dark[center_idx * 4..center_idx * 4 + 3]
        );

        // PNG round-trip and Base64 check.
        let png_bytes = encode_rgba_png(&rgba_light, 11, 11).expect("encode png");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let b64 = encode_base64(&png_bytes);
        assert!(!b64.is_empty());
        assert_eq!(b64.len() % 4, 0);
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn relative_vertex_packing_preserves_precision_at_1e9_origin() {
        let base_ts = 1_700_000_000.0_f64;
        let xs = [base_ts + 0.001, base_ts + 0.002, base_ts + 0.003, f64::NAN];
        let ys = [100.0, 100.5, 101.0, 102.0];
        let rgba = pack_rgba_u32(0x12, 0x34, 0x56, 0xff);
        assert_eq!(rgba.to_le_bytes(), [0x12, 0x34, 0x56, 0xff]);

        let buf = pack_relative_vertices_slices(&xs, &ys, rgba);
        assert_eq!(buf.count, 3);
        assert_eq!(buf.bytes.len(), 3 * GPU_VERTEX_STRIDE_BYTES);
        // Raw f32 collapses 1ms differences at 1.7e9, while f64 origin + relative f32 preserves them.
        assert_eq!(xs[0] as f32, xs[2] as f32);
        assert!((buf.origin_x - (base_ts + 0.002)).abs() < 1e-6);
        assert!((buf.origin_y - 100.5).abs() < 1e-12);

        // Unpack vertices and check millisecond precision is preserved.
        let mut unpacked_dx = Vec::new();
        for chunk in buf.bytes.as_chunks::<GPU_VERTEX_STRIDE_BYTES>().0 {
            let dx = f32::from_ne_bytes(chunk[0..4].try_into().expect("4 bytes"));
            let dy = f32::from_ne_bytes(chunk[4..8].try_into().expect("4 bytes"));
            let col = u32::from_ne_bytes(chunk[8..12].try_into().expect("4 bytes"));
            assert_eq!(col, rgba);
            unpacked_dx.push((dx, dy));
        }
        assert!((unpacked_dx[0].0 - (-0.001_f32)).abs() < 1e-6);
        assert!(unpacked_dx[1].0.abs() < 1e-6);
        assert!((unpacked_dx[2].0 - 0.001_f32).abs() < 1e-6);
        assert!((unpacked_dx[0].1 - (-0.5_f32)).abs() < 1e-6);
        assert!((unpacked_dx[2].1 - 0.5_f32).abs() < 1e-6);
    }
}
