//! Stage 6 for the `f32` pipeline (T3.8, D-87).
//!
//! The same strips and clip masks as the `u8` pipeline, composited into
//! [`PixelFormat::Rgba32FPremul`] pixels: linear light, premultiplied,
//! extended sRGB, kept as `f32` from paint to pixel with no fixed-point
//! level and no byte in between. Accuracy is the point, not speed: wide
//! gamut survives (components outside `0..=1`), and many layers of
//! translucency do not lose a code per layer.
//!
//! # Bit-identical for every kernel choice (I-5)
//!
//! There is one scalar implementation, and every [`Simd`] choice runs it, as
//! gradients and images do in the `u8` pipeline. Each pixel is computed from
//! its own coordinates in a fixed order of operations, with no fused
//! multiply-add, so neither the kernel choice nor the thread schedule can
//! change a bit. A vectorised kernel is later work, measured against this one.

use otf_2d_engine_color::{
    BlendSpace, Color, alpha8_to_f32, f32_to_alpha8, linear_to_srgb8, srgb8_to_linear,
};

use super::{
    FineStats, GradientPaint, ImagePaint, PatternPaint, ShadowPaint, Simd, Window, count,
    dispatch_bands,
};
use crate::mask::{CoverageMask, mul_coverage};
use crate::pixels::{PixelFormat, TargetMut};
use crate::strips::{StripKind, Strips};
use crate::threads::ThreadPool;

/// Bytes in one float pixel.
const PIXEL: usize = 16;

/// A paint that supplies premultiplied linear RGBA at each pixel.
pub(crate) trait FloatSource: Sync {
    fn color_at(&self, x: u32, y: u32) -> Option<[f32; 4]>;
}

/// A solid colour for the `f32` pipeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloatSolid {
    /// Premultiplied linear RGBA, extended sRGB.
    color: [f32; 4],
}

impl FloatSolid {
    /// Converts `color` to sRGB primaries without clamping.
    pub fn new(color: Color) -> FloatSolid {
        FloatSolid::in_space(color, BlendSpace::LinearLight)
    }

    /// The same, for a pipeline blending in `space` (D-100).
    pub fn in_space(color: Color, space: BlendSpace) -> FloatSolid {
        FloatSolid {
            color: space.premul(color),
        }
    }
}

impl FloatSource for FloatSolid {
    #[inline]
    fn color_at(&self, _: u32, _: u32) -> Option<[f32; 4]> {
        (self.color[3] > 0.0).then_some(self.color)
    }
}

impl FloatSource for GradientPaint<'_> {
    #[inline]
    fn color_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        self.color_f32_at(x, y)
    }
}

impl FloatSource for ImagePaint<'_> {
    #[inline]
    fn color_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        self.color_f32_at(x, y)
    }
}

impl FloatSource for ShadowPaint<'_> {
    #[inline]
    fn color_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        self.color_f32_at(x, y)
    }
}

impl FloatSource for PatternPaint<'_> {
    #[inline]
    fn color_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        self.color_f32_at(x, y)
    }
}

/// Composites a tiling pattern into a float `target` (D-105).
pub fn render_pattern_f32(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &PatternPaint<'_>,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    if paint.format() != target.format() {
        return FineStats::default();
    }
    render(target, strips, paint, mask, simd, pool)
}

/// Composites a box shadow into a float `target` (D-99).
pub fn render_shadow_f32(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &ShadowPaint<'_>,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render(target, strips, paint, mask, simd, pool)
}

/// Composites a solid colour through `strips` into a float `target`, under
/// `mask` when the draw has a non-rectangular clip.
pub fn render_solid_f32(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &FloatSolid,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render(target, strips, paint, mask, simd, pool)
}

/// Composites a gradient into a float `target`.
pub fn render_gradient_f32(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &GradientPaint<'_>,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render(target, strips, paint, mask, simd, pool)
}

/// Composites an image into a float `target`.
pub fn render_image_f32(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &ImagePaint<'_>,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render(target, strips, paint, mask, simd, pool)
}

fn render<P: FloatSource>(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &P,
    mask: Option<&CoverageMask>,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    if !target.format().is_float() {
        return FineStats::default();
    }
    let simd = simd.resolve();
    let window = Window::of(target);
    let stats = count(strips, window, false, simd);
    let band_height = strips.geometry().height as u32;
    dispatch_bands(target, strips, pool, &move |rows, stride, band, skip| {
        render_band(
            rows,
            stride,
            window,
            skip,
            band_height,
            strips,
            paint,
            mask,
            band,
        );
    });
    stats
}

#[allow(clippy::too_many_arguments)]
fn render_band<P: FloatSource>(
    rows: &mut [u8],
    stride: usize,
    window: Window,
    skip: u32,
    band_height: u32,
    strips: &Strips<'_>,
    paint: &P,
    mask: Option<&CoverageMask>,
    band: u32,
) {
    let available = rows.len() / stride.max(1);
    for strip in strips.band_strips(band) {
        let alphas = strips.strip_alphas(strip);
        let Some((first, column, span_width)) = window.columns(strip.x, strip.width) else {
            continue;
        };
        let skipped = (first - strip.x) as usize;
        let rows_here = (strip.rows as usize).min(available + skip as usize);
        for row in skip as usize..rows_here {
            let start = (row - skip as usize) * stride + column * PIXEL;
            let end = start + span_width * PIXEL;
            let Some(span) = rows.get_mut(start..end) else {
                continue;
            };
            let y = band * band_height + row as u32;
            let row_alphas = match strip.kind {
                StripKind::Uniform { .. } => match alphas.get(row) {
                    Some(&0) | None => continue,
                    Some(alpha) => core::slice::from_ref(alpha),
                },
                StripKind::Alpha { .. } => {
                    let row_start = row * strip.width as usize + skipped;
                    match alphas.get(row_start..row_start + span_width) {
                        Some(coverage) => coverage,
                        None => continue,
                    }
                }
            };
            for (column, pixel) in span.as_chunks_mut::<PIXEL>().0.iter_mut().enumerate() {
                let alpha = if row_alphas.len() == 1 {
                    row_alphas[0]
                } else {
                    row_alphas[column]
                };
                let x = first + column as u32;
                let alpha = match mask {
                    Some(mask) => mul_coverage(alpha, mask.at(x, y)),
                    None => alpha,
                };
                if alpha == 0 {
                    continue;
                }
                if let Some(color) = paint.color_at(x, y) {
                    blend(pixel, color, alpha as f32 / 255.0);
                }
            }
        }
    }
}

#[inline]
pub(super) fn load(pixel: &[u8; PIXEL]) -> [f32; 4] {
    let channel = |i: usize| {
        f32::from_ne_bytes([
            pixel[i * 4],
            pixel[i * 4 + 1],
            pixel[i * 4 + 2],
            pixel[i * 4 + 3],
        ])
    };
    [channel(0), channel(1), channel(2), channel(3)]
}

#[inline]
pub(super) fn store(pixel: &mut [u8; PIXEL], color: [f32; 4]) {
    for (channel, value) in color.iter().enumerate() {
        pixel[channel * 4..channel * 4 + 4].copy_from_slice(&value.to_ne_bytes());
    }
}

/// Source-over of premultiplied `color` at coverage `coverage`.
#[inline]
fn blend(pixel: &mut [u8; PIXEL], color: [f32; 4], coverage: f32) {
    let under = load(pixel);
    let alpha = color[3] * coverage;
    let keep = 1.0 - alpha;
    let mut out = [0.0f32; 4];
    for channel in 0..3 {
        out[channel] = color[channel] * coverage + under[channel] * keep;
    }
    out[3] = alpha + under[3] * keep;
    store(pixel, out);
}

/// Composites a float layer's pixels down onto a float `target` with group
/// opacity (T3.7's composite for the `f32` pipeline). `layer` holds
/// `width × height` packed [`PixelFormat::Rgba32FPremul`] pixels landing at
/// `(x, y)`, placed as [`super::composite_layer`] places them. Returns the
/// pixels blended.
#[allow(clippy::too_many_arguments)]
pub fn composite_layer_f32(
    target: &mut TargetMut<'_>,
    x: u32,
    y: u32,
    layer: &[u8],
    width: u32,
    height: u32,
    alpha: f32,
) -> usize {
    if !target.format().is_float() || alpha.is_nan() || alpha <= 0.0 {
        return 0;
    }
    let alpha = alpha.min(1.0);
    let window = Window::of(target);
    let Some((first, column, columns)) = window.columns(x, width) else {
        return 0;
    };
    let skipped = (first - x) as usize;
    let mut blended = 0;
    for row in 0..height {
        let Some(at) = window.row(y as i64 + row as i64) else {
            continue;
        };
        let Some(destination) = target.row_mut(at) else {
            break;
        };
        let start = (row as usize * width as usize + skipped) * PIXEL;
        let (Some(source), Some(destination)) = (
            layer.get(start..start + columns * PIXEL),
            destination.get_mut(column * PIXEL..(column + columns) * PIXEL),
        ) else {
            continue;
        };
        let pairs = source
            .as_chunks::<PIXEL>()
            .0
            .iter()
            .zip(destination.as_chunks_mut::<PIXEL>().0);
        for (source, pixel) in pairs {
            if source.iter().all(|&byte| byte == 0) {
                continue;
            }
            let color = load(source);
            blend(pixel, color, alpha);
            blended += 1;
        }
    }
    blended
}

/// Encodes a float picture into an 8-bit `target` of the same size: each
/// pixel clamped into sRGB and premultiplied range, then written as the
/// target's bytes (D-32) — the one rounding the `f32` pipeline makes on the
/// way to an 8-bit target. `source` holds packed
/// [`PixelFormat::Rgba32FPremul`] rows in linear light.
pub fn encode_f32(source: &[u8], target: &mut TargetMut<'_>) {
    encode_f32_in(source, target, BlendSpace::LinearLight);
}

/// [`encode_f32`] for a picture blended in `space` (D-100). Into an 8-bit
/// target an sRGB picture's values are the bytes, scaled; into a float
/// target, whose pixels are linear light whatever the scene's space, they
/// are decoded, extended values kept.
pub fn encode_f32_in(source: &[u8], target: &mut TargetMut<'_>, space: BlendSpace) {
    encode(source, target, space, false);
}

/// [`encode_f32_in`] for a picture drawn onto what [`decode_f32_in`] read
/// from the same `target` (D-107): a pixel still as it was read is not
/// written, so it keeps its exact bytes whatever the conversions round.
pub fn encode_f32_onto(source: &[u8], target: &mut TargetMut<'_>, space: BlendSpace) {
    encode(source, target, space, true);
}

/// Reads `target`'s pixels into `out`, packed [`PixelFormat::Rgba32FPremul`]
/// rows holding the values a scene blending in `space` draws onto (D-107):
/// the inverse of [`encode_f32_in`]. `out` must hold every row.
pub fn decode_f32_in(target: &TargetMut<'_>, out: &mut [u8], space: BlendSpace) {
    let format = target.format();
    let width = target.width() as usize;
    for y in 0..target.height() {
        let start = y as usize * width * PIXEL;
        let (Some(row), Some(out)) = (target.row(y), out.get_mut(start..start + width * PIXEL))
        else {
            continue;
        };
        let pixels = row.chunks_exact(format.bytes_per_pixel());
        for (pixel, out) in pixels.zip(out.as_chunks_mut::<PIXEL>().0) {
            store(out, decode(pixel, format, space));
        }
    }
}

/// One pixel of a target as the `f32` pipeline blends it in `space`.
#[inline]
fn decode(pixel: &[u8], format: PixelFormat, space: BlendSpace) -> [f32; 4] {
    if format.is_float() {
        let linear = pixel.first_chunk::<PIXEL>().map_or([0.0; 4], load);
        return space.from_linear_premul(linear);
    }
    let Some(pixel) = pixel.first_chunk::<4>() else {
        return [0.0; 4];
    };
    let decode: fn(u8) -> f32 = match space {
        BlendSpace::LinearLight => srgb8_to_linear,
        BlendSpace::Srgb => alpha8_to_f32,
    };
    let [r, g, b] = format.channel_order();
    [
        decode(pixel[r]),
        decode(pixel[g]),
        decode(pixel[b]),
        alpha8_to_f32(pixel[3]),
    ]
}

/// [`encode_f32_in`], leaving pixels alone that hold what `target` does
/// when `keep` says so.
fn encode(source: &[u8], target: &mut TargetMut<'_>, space: BlendSpace, keep: bool) {
    let format = target.format();
    // By bits, so a NaN that was there stays there.
    let kept = |source: &[u8; PIXEL], out: &[u8]| {
        keep && load(source).map(f32::to_bits) == decode(out, format, space).map(f32::to_bits)
    };
    if format.is_float() {
        if space == BlendSpace::LinearLight {
            return;
        }
        let width = target.width() as usize;
        for y in 0..target.height() {
            let start = y as usize * width * PIXEL;
            let (Some(source), Some(row)) =
                (source.get(start..start + width * PIXEL), target.row_mut(y))
            else {
                continue;
            };
            let pairs = source
                .as_chunks::<PIXEL>()
                .0
                .iter()
                .zip(row.as_chunks_mut::<PIXEL>().0);
            for (source, out) in pairs {
                if kept(source, out) {
                    continue;
                }
                let linear = space.to_linear_premul(load(source));
                for (channel, value) in linear.iter().enumerate() {
                    out[channel * 4..channel * 4 + 4].copy_from_slice(&value.to_ne_bytes());
                }
            }
        }
        return;
    }
    let to_byte: fn(f32) -> u8 = match space {
        BlendSpace::LinearLight => linear_to_srgb8,
        BlendSpace::Srgb => f32_to_alpha8,
    };
    let order = format.channel_order();
    let width = target.width() as usize;
    for y in 0..target.height() {
        let start = y as usize * width * PIXEL;
        let (Some(source), Some(row)) =
            (source.get(start..start + width * PIXEL), target.row_mut(y))
        else {
            continue;
        };
        let pairs = source
            .as_chunks::<PIXEL>()
            .0
            .iter()
            .zip(row.as_chunks_mut::<4>().0);
        for (source, out) in pairs {
            if kept(source, out) {
                continue;
            }
            let [r, g, b, a] = load(source);
            let a = if a.is_nan() { 0.0 } else { a.clamp(0.0, 1.0) };
            let channel = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, a) };
            let rgb = [channel(r), channel(g), channel(b)];
            for (channel, &slot) in order.iter().enumerate() {
                out[slot] = to_byte(rgb[channel]);
            }
            out[3] = f32_to_alpha8(a);
        }
    }
}

/// One float pixel, for tests and inspection: premultiplied linear RGBA.
pub fn float_pixel_at(data: &[u8], width: u32, x: u32, y: u32) -> Option<[f32; 4]> {
    if x >= width {
        return None;
    }
    let start = (y as usize * width as usize + x as usize) * PIXEL;
    let bytes: &[u8; PIXEL] = data.get(start..start + PIXEL)?.try_into().ok()?;
    Some(load(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pixel_round_trips_through_its_bytes() {
        let mut pixel = [0u8; PIXEL];
        let color = [0.25, -0.5, 1.75, 0.5];
        store(&mut pixel, color);
        assert_eq!(load(&pixel), color);
    }

    #[test]
    fn source_over_at_partial_coverage() {
        let mut pixel = [0u8; PIXEL];
        store(&mut pixel, [1.0, 1.0, 1.0, 1.0]);
        blend(&mut pixel, [0.0, 0.0, 0.5, 0.5], 0.5);
        // Alpha 0.25 lands: 0.75 of white stays, plus a quarter-strength blue.
        assert_eq!(load(&pixel), [0.75, 0.75, 1.0, 1.0]);
    }

    #[test]
    fn encoding_clamps_into_premultiplied_srgb() {
        let mut source = [0u8; PIXEL];
        store(&mut source, [1.5, -0.25, 0.5, 0.5]);
        let mut bytes = [0u8; 4];
        let mut target = TargetMut::new(&mut bytes, 1, 1, PixelFormat::Rgba8Premul).unwrap();
        encode_f32(&source, &mut target);
        // Red clamps to alpha (0.5), green to zero; blue is in range.
        assert_eq!(
            bytes,
            [
                linear_to_srgb8(0.5),
                0,
                linear_to_srgb8(0.5),
                f32_to_alpha8(0.5)
            ]
        );
    }
}
