//! Stage 6 — fine rasterization (Doc 01 §4).
//!
//! Strips in, pixels out. This is the hot loop, and it is the one place where
//! a scalar reference and a SIMD implementation must agree *bit for bit*
//! (I-5) — not "within tolerance", which would make every later optimisation
//! unverifiable.
//!
//! # How bit-identity is guaranteed rather than argued
//!
//! The blend is entirely **integer**: fixed-point linear levels, multiplies,
//! adds and shifts, with every transfer function a table lookup. There is no
//! floating-point rounding to diverge, no reciprocal approximation, no fused
//! multiply-add for a compiler to contract differently on one path. The SIMD
//! kernel performs the same operations in the same order on eight pixels at
//! once, and reads the same tables. Bit-identity is structural.
//!
//! # Why the blend is in linear light
//!
//! Doc 01 §7 makes linear-light premultiplied `f32` the model and the `u8`
//! path an optimisation that "must produce results within tolerance of the f32
//! path". Compositing sRGB bytes directly is not within tolerance of that — it
//! differs by tens of codes on any antialiased edge — so the u8 path decodes,
//! blends in linear, and re-encodes (D-31). What the fast path saves is
//! storage, bandwidth and float arithmetic, not the transfer function.

mod dispatch;
mod effects;
mod float;
mod gradient;
mod group;
mod image;
mod pattern;
mod run;
mod tables;

#[cfg(target_arch = "x86_64")]
mod avx2;

use otf_2d_engine_color::Color;

pub use dispatch::Simd;
pub use effects::{
    EffectWork, MAX_LAYER_BYTES, MaskPixels, ShadowCast, cast_shadows, clip_layer, mask_layer,
};
pub use float::{
    FloatSolid, composite_layer_f32, decode_f32_in, encode_f32, encode_f32_in, encode_f32_onto,
    float_pixel_at, render_gradient_f32, render_image_f32, render_pattern_f32, render_shadow_f32,
    render_solid_f32,
};
pub use gradient::{GradientGeometry, GradientPaint, GradientStop};
pub use group::{GroupComposite, composite_group, decode_premul};
pub use image::{ImageEdge, ImagePaint};
pub use pattern::{MAX_PATTERN_CELL_BYTES, PatternCell, PatternPaint};
pub use tables::{FineTables, LINEAR_LEVELS, LINEAR_SCALE, LINEAR_SHIFT};

use crate::mask::CoverageMask;
use crate::pixels::{PixelFormat, TargetMut, quantize};
use crate::strips::{StripKind, Strips};
use crate::threads::{SerialPool, ThreadPool};
pub(crate) use run::RUN;
use run::{Levels, Painted, blend_run, layer_run, shadow_run};

/// Rounding constant for the fixed-point shift.
pub(crate) const LINEAR_HALF: u32 = LINEAR_SCALE / 2;

/// A solid paint, prepared for one target format.
///
/// Channels are stored in the target's byte order, as premultiplied linear
/// levels, so the inner loop never branches on format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolidPaint {
    /// Premultiplied linear levels, indexed by target byte position.
    pub(crate) levels: [u32; 4],
    /// The colour encoded for the target, for the full-coverage opaque case.
    pub(crate) bytes: [u8; 4],
    opaque: bool,
}

impl SolidPaint {
    /// Prepares a colour for a target.
    ///
    /// The colour is converted to sRGB first: the u8 pipeline is the sRGB fast
    /// path, and a wide-gamut colour has to be brought into it before it can
    /// be written as sRGB bytes.
    pub fn new(color: Color, format: PixelFormat, tables: &FineTables) -> SolidPaint {
        let premul = tables.space().premul(color);
        let mut levels = [0u32; 4];
        for (channel, &slot) in format.channel_order().iter().enumerate() {
            levels[slot] = quantize(premul[channel]);
        }
        levels[3] = quantize(premul[3]);
        let mut bytes = [0u8; 4];
        for slot in 0..3 {
            bytes[slot] = tables.encode(levels[slot]);
        }
        bytes[3] = tables.encode_alpha(levels[3]);
        SolidPaint {
            levels,
            bytes,
            opaque: levels[3] >= LINEAR_SCALE,
        }
    }

    /// True when the paint covers what is beneath it completely.
    #[inline]
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }

    /// The colour as target bytes.
    #[inline]
    pub fn bytes(&self) -> [u8; 4] {
        self.bytes
    }
}

/// A box shadow's colour, scaled at each pixel by the shadow's density
/// there (D-99), for both pipelines.
#[derive(Debug, Clone)]
pub struct ShadowPaint<'a> {
    shape: crate::shadow::ShadowShape,
    /// From local space to the strips' pixels, and back.
    transform: otf_2d_engine_geom::Affine,
    inverse: otf_2d_engine_geom::Affine,
    /// The density's factors, tabulated, when the transform allows it.
    grid: Option<crate::shadow::ShadowGrid<'a>>,
    /// The colour as a solid paint's levels, for the `u8` pipeline.
    levels: [u32; 4],
    /// The colour premultiplied, extended sRGB, for the `f32` pipeline.
    color: [f32; 4],
}

impl ShadowPaint<'static> {
    /// `shadow` in `color`, drawn under `transform` (local space to the
    /// strips' pixels) into a `format` target, evaluated pixel by pixel.
    /// `None` when the transform has no inverse.
    pub fn new(
        shadow: &otf_2d_engine_scene::BoxShadow,
        transform: otf_2d_engine_geom::Affine,
        color: Color,
        format: PixelFormat,
        tables: &FineTables,
    ) -> Option<ShadowPaint<'static>> {
        let sigma = shadow.render_sigma(transform)?;
        let inverse = transform.inverse()?;
        Some(ShadowPaint {
            shape: crate::shadow::ShadowShape::new(shadow, sigma),
            transform,
            inverse,
            grid: None,
            levels: SolidPaint::new(color, format, tables).levels,
            color: tables.space().premul(color),
        })
    }

    /// The same paint with its density tabulated over pixels `x0..x1` ×
    /// `y0..y1` into `scratch`, when the transform is axis-aligned: a pixel
    /// then costs one multiply-add per slice of the shape. Every pixel the
    /// draw covers must be in the block; one outside is evaluated directly.
    pub fn tabulated<'a>(
        self,
        block: (u32, u32, u32, u32),
        scratch: &'a mut crate::shadow::ShadowTables,
    ) -> ShadowPaint<'a> {
        let grid = self.shape.grid(self.transform, block, scratch);
        ShadowPaint { grid, ..self }
    }
}

impl ShadowPaint<'_> {
    /// The shadow's density at pixel `(x, y)`'s centre.
    #[inline]
    fn density_at(&self, x: u32, y: u32) -> f64 {
        if let Some(inside) = self.grid.and_then(|grid| grid.inside_at(x, y)) {
            return self.shape.density_from(inside);
        }
        let p = otf_2d_engine_geom::Point::new(x as f64 + 0.5, y as f64 + 0.5);
        self.shape.density(self.inverse.transform_point(p))
    }

    /// The colour at pixel `(x, y)`, premultiplied, for the `f32` pipeline.
    #[inline]
    pub(crate) fn color_f32_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        let density = self.density_at(x, y) as f32;
        (density > 0.0 && self.color[3] > 0.0).then(|| self.color.map(|c| c * density))
    }
}

impl PixelSource for ShadowPaint<'_> {
    #[inline]
    fn levels_at(&self, x: u32, y: u32, _: &FineTables) -> Option<[u32; 4]> {
        let factor = quantize(self.density_at(x, y) as f32);
        if factor == 0 {
            return None;
        }
        let levels = self.levels.map(|level| scale(level, factor));
        (levels[3] != 0).then_some(levels)
    }

    #[inline]
    fn run(
        &self,
        (x, y): (u32, u32),
        pixels: &mut [[u8; 4]],
        _full: bool,
        levels: &mut Levels,
        tables: &FineTables,
        simd: Simd,
    ) -> Painted {
        let tabled = self.grid.and_then(|grid| {
            let inset = self.shape.is_inset();
            shadow_run(
                &grid,
                inset,
                self.levels,
                (x, y),
                pixels.len(),
                levels,
                simd,
            )
        });
        match tabled {
            Some(true) => Painted::Levels,
            Some(false) => Painted::Nothing,
            None => {
                for at in 0..pixels.len() {
                    levels.set(at, self.levels_at(x + at as u32, y, tables));
                }
                Painted::Levels
            }
        }
    }
}

/// Composites a box shadow through `strips` into `target`, under `mask`
/// when the draw has a non-rectangular clip (D-99). Evaluated pixel by
/// pixel, like a gradient.
pub fn render_shadow(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &ShadowPaint<'_>,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render_per_pixel(target, strips, paint, mask, tables, simd, pool)
}

/// What stage 6 did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FineStats {
    /// Pixels written by the full-coverage store path.
    pub pixels_stored: usize,
    /// Pixels written by the blend path.
    pub pixels_blended: usize,
    /// Which implementation ran.
    pub simd: Simd,
}

/// Composites a solid paint through `strips` into `target`.
///
/// `simd` selects the implementation; [`Simd::detect`] picks the best the CPU
/// supports, and any choice the CPU cannot run falls back to scalar rather
/// than faulting. `pool` is the caller's worker pool, or `None` for
/// single-threaded — the engine never spawns a thread (I-4).
pub fn render_solid(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    color: Color,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    let paint = SolidPaint::new(color, target.format(), tables);
    render_solid_paint(target, strips, &paint, tables, simd, pool)
}

/// The same, with the paint already prepared.
pub fn render_solid_paint(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &SolidPaint,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    let simd = simd.resolve();
    let window = Window::of(target);
    let stats = count(strips, window, paint.opaque, simd);
    dispatch_bands(target, strips, pool, &move |rows, stride, band, skip| {
        render_band(
            rows, stride, window, skip, strips, paint, tables, simd, band,
        );
    });
    stats
}

/// Composites a gradient through `strips` into `target`, under `mask` when
/// the draw has a non-rectangular clip.
///
/// Evaluated pixel by pixel inside the loop, never into a buffer first (Doc 01
/// §4). There is one implementation for every [`Simd`] choice — see the
/// `gradient` module — so the statistics report the choice made and the
/// pixels cannot depend on it.
#[allow(clippy::too_many_arguments)]
pub fn render_gradient(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &GradientPaint<'_>,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render_per_pixel(target, strips, paint, mask, tables, simd, pool)
}

/// Composites an image through `strips` into `target`, under `mask` when
/// the draw has a non-rectangular clip.
///
/// Sampled pixel by pixel inside the loop, never resampled into a buffer
/// first (Doc 01 §4). Like gradients, one implementation serves every
/// [`Simd`] choice.
#[allow(clippy::too_many_arguments)]
pub fn render_image(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &ImagePaint<'_>,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render_per_pixel(target, strips, paint, mask, tables, simd, pool)
}

/// Composites a tiling pattern through `strips` into `target` (D-105), under
/// `mask` when the draw has a non-rectangular clip. `paint` was made for
/// `target`'s format; for another, nothing is drawn.
#[allow(clippy::too_many_arguments)]
pub fn render_pattern(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &PatternPaint<'_>,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    if paint.format() != target.format() || target.format().is_float() {
        return FineStats::default();
    }
    render_per_pixel(target, strips, paint, mask, tables, simd, pool)
}

/// Composites a layer's pixels down onto `target` with group opacity (Doc 01
/// stage 7, T3.7, D-86).
///
/// `layer` holds `width × height` pixels, packed, in `target`'s format, and
/// lands with its top-left corner at pixel `(x, y)` of the surface `target`
/// shows (its own pixels, unless it has an origin); whatever falls outside
/// `target` is dropped. Each pixel is decoded to premultiplied linear
/// levels, scaled by `alpha` and blended source-over — the same blend every
/// draw ends in, in the same runs (D-116). Returns the pixels blended.
#[allow(clippy::too_many_arguments)]
pub fn composite_layer(
    target: &mut TargetMut<'_>,
    x: u32,
    y: u32,
    layer: &[u8],
    width: u32,
    height: u32,
    alpha: f32,
    tables: &FineTables,
    simd: Simd,
) -> usize {
    let simd = simd.resolve();
    let mut levels = Levels::new();
    let alpha = quantize(alpha);
    if alpha == 0 {
        return 0;
    }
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
        let start = (row as usize * width as usize + skipped) * 4;
        let (Some(source), Some(destination)) = (
            layer.get(start..start + columns * 4),
            destination.get_mut(column * 4..(column + columns) * 4),
        ) else {
            continue;
        };
        let runs = source.as_chunks::<4>().0.chunks(RUN);
        for (source, pixels) in runs.zip(destination.as_chunks_mut::<4>().0.chunks_mut(RUN)) {
            let count = |of: fn([u8; 4]) -> bool| {
                source
                    .iter()
                    .fold(0, |sum, &pixel| sum + usize::from(of(pixel)))
            };
            // Transparent pixels are left as they are, which is what
            // blending them would do.
            let shown = count(|pixel| pixel != [0; 4]);
            if shown == 0 {
                continue;
            }
            blended += shown;
            if alpha == LINEAR_SCALE && count(|pixel| pixel[3] == 255) == source.len() {
                pixels.copy_from_slice(source);
                continue;
            }
            layer_run(pixels, source, alpha, &mut levels, tables, simd);
        }
    }
    blended
}

/// Composites a solid paint through `strips` under a clip `mask`.
///
/// The mask makes coverage vary pixel by pixel even inside a shape, so the
/// span kernels do not apply; this runs the per-pixel loop gradients use, one
/// implementation for every [`Simd`] choice. Rectangular clips never come
/// here — they are folded into the geometry — so the fast path stays the
/// common one.
pub fn render_solid_masked(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &SolidPaint,
    mask: &CoverageMask,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    render_per_pixel(target, strips, paint, Some(mask), tables, simd, pool)
}

/// A paint that supplies its own levels at each pixel.
pub(crate) trait PixelSource: Sync {
    /// Premultiplied linear levels in target byte order at `(x, y)`, or
    /// `None` where nothing is painted.
    fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]>;

    /// The same for the pixels of a run, from `(x, y)` rightwards, at most
    /// [`RUN`] of them. Where `full`, all of them are fully covered, and a
    /// paint that is opaque over them may store its colour itself.
    #[inline]
    fn run(
        &self,
        (x, y): (u32, u32),
        pixels: &mut [[u8; 4]],
        _full: bool,
        levels: &mut Levels,
        tables: &FineTables,
        _simd: Simd,
    ) -> Painted {
        for at in 0..pixels.len() {
            levels.set(at, self.levels_at(x + at as u32, y, tables));
        }
        Painted::Levels
    }
}

impl PixelSource for SolidPaint {
    #[inline]
    fn levels_at(&self, _: u32, _: u32, _: &FineTables) -> Option<[u32; 4]> {
        (self.levels[3] != 0).then_some(self.levels)
    }

    #[inline]
    fn run(
        &self,
        _: (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        _: &FineTables,
        _: Simd,
    ) -> Painted {
        if self.levels[3] == 0 {
            return Painted::Nothing;
        }
        if full && self.opaque {
            pixels.fill(self.bytes);
            return Painted::Stored;
        }
        levels.fill(pixels.len(), self.levels);
        Painted::Levels
    }
}

impl PixelSource for GradientPaint<'_> {
    #[inline]
    fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        GradientPaint::levels_at(self, x, y, tables)
    }

    #[inline]
    fn run(
        &self,
        at: (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        tables: &FineTables,
        simd: Simd,
    ) -> Painted {
        GradientPaint::run(self, at, pixels, full, levels, tables, simd)
    }
}

impl PixelSource for ImagePaint<'_> {
    #[inline]
    fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        ImagePaint::levels_at(self, x, y, tables)
    }
}

impl PixelSource for PatternPaint<'_> {
    #[inline]
    fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        PatternPaint::levels_at(self, x, y, tables)
    }
}

/// The per-pixel stage 6: paint evaluated, and the clip mask applied, at
/// every pixel the strips reach.
fn render_per_pixel<P: PixelSource>(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: &P,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    pool: Option<&dyn ThreadPool>,
) -> FineStats {
    let simd = simd.resolve();
    let window = Window::of(target);
    // Paint and mask both vary pixel to pixel, so nothing is stored straight:
    // every pixel the strips reach goes through the blend.
    let stats = count(strips, window, false, simd);
    let band_height = strips.geometry().height as u32;
    dispatch_bands(target, strips, pool, &move |rows, stride, band, skip| {
        render_pixel_band(
            rows,
            stride,
            window,
            skip,
            band_height,
            strips,
            paint,
            mask,
            tables,
            simd,
            band,
        );
    });
    stats
}

/// Where a target sits in the pixel space its strips are in: the surface's,
/// or a layer's (D-98).
///
/// Stages 3 to 5 never hear of a window, so the coverage of every pixel is
/// the same arithmetic whatever window shows it; stage 6 only chooses which
/// pixels to write and where they are in memory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    /// The strips' pixel at the target's top-left.
    x: i64,
    y: i64,
    width: u32,
    height: u32,
}

impl Window {
    pub(crate) fn of(target: &TargetMut<'_>) -> Window {
        let (x, y) = target.origin().unwrap_or((0, 0));
        Window {
            x: x as i64,
            y: y as i64,
            width: target.width(),
            height: target.height(),
        }
    }

    /// The part of the `width` pixels from column `x` the window shows: the
    /// first one's column in strip space, its column in the target, and how
    /// many. `None` when it shows none of them.
    #[inline]
    pub(crate) fn columns(&self, x: u32, width: u32) -> Option<(u32, usize, usize)> {
        let lo = (x as i64).max(self.x);
        let hi = (x as i64 + width as i64).min(self.x + self.width as i64);
        (lo < hi).then(|| (lo as u32, (lo - self.x) as usize, (hi - lo) as usize))
    }

    /// The target row showing strip-space row `y`, if one does.
    #[inline]
    pub(crate) fn row(&self, y: i64) -> Option<u32> {
        let row = y - self.y;
        (0..self.height as i64).contains(&row).then_some(row as u32)
    }

    /// Which of the `rows` rows from strip-space row `top` the window
    /// shows, as a range of those rows; empty when none.
    #[inline]
    fn row_range(&self, top: i64, rows: u32) -> (usize, usize) {
        let lo = top.max(self.y);
        let hi = (top + rows as i64).min(self.y + self.height as i64);
        if lo >= hi {
            return (0, 0);
        }
        ((lo - top) as usize, (hi - top) as usize)
    }
}

/// What [`dispatch_bands`] runs for each band.
pub(crate) type BandTask<'a> = dyn Fn(&mut [u8], usize, u32, u32) + Sync + 'a;

/// Hands every band the strips reach to `task`, through the caller's pool,
/// as `task(rows, stride, band, skip)`: `rows` holds the target rows that
/// show the band, starting from the band's row `skip`. Only the first band
/// of a window whose top is not on a band boundary starts part-way.
pub(crate) fn dispatch_bands(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    pool: Option<&dyn ThreadPool>,
    task: &BandTask<'_>,
) {
    let stride = target.stride();
    let band_height = strips.geometry().height as u32;
    let chunk = stride * band_height as usize;
    if chunk == 0 {
        return;
    }
    // Only the bands the strips actually reach are dispatched. Walking every
    // band of the surface for every draw would make a frame cost
    // `draws × surface height` rather than `draws × their own height` — the
    // difference between a UI of small shapes being cheap and being quadratic
    // in the window size.
    let (Some(first), Some(last)) = (strips.strips().first(), strips.strips().last()) else {
        return;
    };
    let window = Window::of(target);
    let band_height = band_height as i64;
    // The strip-space rows both the strips and the window reach.
    let top = (first.band as i64 * band_height).max(window.y);
    let bottom = ((last.band as i64 + 1) * band_height).min(window.y + window.height as i64);
    if top >= bottom {
        return;
    }
    let data = target.rows_mut();
    let start = (top - window.y) as usize * stride;
    let end = ((bottom - window.y) as usize * stride).min(data.len());
    if start >= end {
        return;
    }
    let mut data = &mut data[start..end];
    let mut band = (top / band_height) as u32;

    // A window whose top falls inside a band: that band's lower rows alone,
    // here, so every chunk the pool sees starts on a band boundary.
    let skip = (top % band_height) as u32;
    if skip != 0 {
        let head = ((band_height as usize - skip as usize) * stride).min(data.len());
        let (rows, rest) = data.split_at_mut(head);
        task(rows, stride, band, skip);
        data = rest;
        band += 1;
        if data.is_empty() {
            return;
        }
    }

    // Each band is a whole run of scanlines written by exactly one worker, so
    // no two workers ever touch the same byte and the result cannot depend on
    // the schedule.
    let per_band = move |index: usize, rows: &mut [u8]| {
        task(rows, stride, band + index as u32, 0);
    };
    match pool {
        Some(pool) => pool.dispatch_chunks(data, chunk, &per_band),
        None => SerialPool.dispatch_chunks(data, chunk, &per_band),
    }
}

/// Renders one band of a per-pixel paint into its own rows.
#[allow(clippy::too_many_arguments)]
fn render_pixel_band<P: PixelSource>(
    rows: &mut [u8],
    stride: usize,
    window: Window,
    skip: u32,
    band_height: u32,
    strips: &Strips<'_>,
    paint: &P,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    simd: Simd,
    band: u32,
) {
    let mut levels = Levels::new();
    let mut coverage = [0u8; RUN];
    let available = rows.len() / stride.max(1);
    for strip in strips.band_strips(band) {
        let alphas = strips.strip_alphas(strip);
        let Some((first, column, span_width)) = window.columns(strip.x, strip.width) else {
            continue;
        };
        let skipped = (first - strip.x) as usize;
        let rows_here = (strip.rows as usize).min(available + skip as usize);
        for row in skip as usize..rows_here {
            let start = (row - skip as usize) * stride + column * 4;
            let end = start + span_width * 4;
            let Some(span) = rows.get_mut(start..end) else {
                continue;
            };
            let y = band * band_height + row as u32;
            let pixels = span.as_chunks_mut::<4>().0;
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
            for (index, pixels) in pixels.chunks_mut(RUN).enumerate() {
                let start = index * RUN;
                let x = first + start as u32;
                let coverage = &mut coverage[..pixels.len()];
                // A uniform strip has one alpha for the whole row.
                match row_alphas {
                    [alpha] => coverage.fill(*alpha),
                    alphas => coverage.copy_from_slice(&alphas[start..start + pixels.len()]),
                }
                if let Some(mask) = mask {
                    mask.apply(x, y, coverage);
                }
                // Folded, not short-circuited: these vectorize.
                if coverage.iter().fold(0, |any, &alpha| any | alpha) == 0 {
                    continue;
                }
                let full = coverage.iter().fold(255, |all, &alpha| all & alpha) == 255;
                match paint.run((x, y), pixels, full, &mut levels, tables, simd) {
                    Painted::Nothing | Painted::Stored => {}
                    Painted::Levels => blend_run(pixels, &levels, coverage, tables, simd),
                }
            }
        }
    }
}

/// Renders one band into its own rows.
#[allow(clippy::too_many_arguments)]
fn render_band(
    rows: &mut [u8],
    stride: usize,
    window: Window,
    skip: u32,
    strips: &Strips<'_>,
    paint: &SolidPaint,
    tables: &FineTables,
    simd: Simd,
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
            let start = (row - skip as usize) * stride + column * 4;
            let end = start + span_width * 4;
            let Some(span) = rows.get_mut(start..end) else {
                continue;
            };
            match strip.kind {
                StripKind::Uniform { .. } => {
                    let coverage = alphas.get(row).copied().unwrap_or(0);
                    if coverage == 0 {
                        continue;
                    }
                    if coverage == 255 && paint.opaque {
                        fill(span, paint.bytes, simd);
                    } else {
                        blend_uniform(span, paint, tables, coverage, simd);
                    }
                }
                StripKind::Alpha { .. } => {
                    let row_start = row * strip.width as usize + skipped;
                    let row_end = row_start + span_width;
                    let Some(coverage) = alphas.get(row_start..row_end) else {
                        continue;
                    };
                    blend_coverage(span, paint, tables, coverage, simd);
                }
            }
        }
    }
}

/// Counts what the render will do, from the strips alone.
///
/// Serial and exact, so workers need no shared counters: the statistics are a
/// property of the strip list, not of who rendered it.
pub(crate) fn count(strips: &Strips<'_>, window: Window, opaque: bool, simd: Simd) -> FineStats {
    let mut stats = FineStats {
        simd,
        ..FineStats::default()
    };
    let band_height = strips.geometry().height as i64;
    for strip in strips.strips() {
        let Some((_, _, span)) = window.columns(strip.x, strip.width) else {
            continue;
        };
        // The strip's rows the window shows, worked out once.
        let top = strip.band as i64 * band_height;
        let (first, last) = window.row_range(top, u32::from(strip.rows));
        if first >= last {
            continue;
        }
        match strip.kind {
            StripKind::Uniform { .. } => {
                let alphas = strips.strip_alphas(strip);
                for row in first..last {
                    match alphas.get(row).copied().unwrap_or(0) {
                        0 => {}
                        255 if opaque => stats.pixels_stored += span,
                        _ => stats.pixels_blended += span,
                    }
                }
            }
            StripKind::Alpha { .. } => stats.pixels_blended += span * (last - first),
        }
    }
    stats
}

// ------------------------------------------------------------ kernels

#[allow(
    unsafe_code,
    reason = "dispatches to the AVX2 kernel after runtime detection"
)]
fn fill(span: &mut [u8], bytes: [u8; 4], simd: Simd) {
    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        unsafe { avx2::fill(span, bytes) };
        return;
    }
    let _ = simd;
    for pixel in span.as_chunks_mut::<4>().0 {
        *pixel = bytes;
    }
}

#[allow(
    unsafe_code,
    reason = "dispatches to the AVX2 kernel after runtime detection"
)]
fn blend_uniform(
    span: &mut [u8],
    paint: &SolidPaint,
    tables: &FineTables,
    coverage: u8,
    simd: Simd,
) {
    let cov = tables.coverage(coverage);
    if span.len() / 4 >= UNIFORM_MAP_WIDTH {
        // Coverage is constant across the span, so the output byte is a pure
        // function of the input byte: the whole blend collapses into a
        // byte-to-byte map built once and applied with no arithmetic at all.
        // Both kernels take this branch and build the same map, so the result
        // is identical either way — this is a change of work, not of answer.
        UniformMap::build(paint, tables, cov).apply(span);
        return;
    }

    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        unsafe { avx2::blend_uniform(span, paint, tables, coverage) };
        return;
    }
    let _ = simd;
    for pixel in span.as_chunks_mut::<4>().0 {
        blend_pixel(pixel, paint, tables, cov);
    }
}

/// Span width past which collapsing the blend into a byte-to-byte map beats
/// blending pixel by pixel.
///
/// The map costs 1024 table lookups to build and then costs four byte loads
/// per pixel. Below this width the build dominates; above it, the interiors
/// this catches are hundreds of pixels wide and it is most of the saving.
const UNIFORM_MAP_WIDTH: usize = 96;

/// The byte-to-byte map a constant-coverage span collapses to.
struct UniformMap {
    channels: [[u8; 256]; 4],
}

impl UniformMap {
    fn build(paint: &SolidPaint, tables: &FineTables, cov: u32) -> UniformMap {
        let alpha = scale(paint.levels[3], cov);
        let inverse = LINEAR_SCALE - alpha;
        let mut channels = [[0u8; 256]; 4];
        for (slot, map) in channels.iter_mut().enumerate().take(3) {
            let source = scale(paint.levels[slot], cov);
            for (byte, out) in map.iter_mut().enumerate() {
                let destination = tables.decode(byte as u8);
                *out = tables.encode((source + scale(destination, inverse)).min(LINEAR_SCALE));
            }
        }
        for (byte, out) in channels[3].iter_mut().enumerate() {
            let destination = tables.decode_alpha(byte as u8);
            *out = tables.encode_alpha((alpha + scale(destination, inverse)).min(LINEAR_SCALE));
        }
        UniformMap { channels }
    }

    fn apply(&self, span: &mut [u8]) {
        for pixel in span.as_chunks_mut::<4>().0 {
            pixel[0] = self.channels[0][pixel[0] as usize];
            pixel[1] = self.channels[1][pixel[1] as usize];
            pixel[2] = self.channels[2][pixel[2] as usize];
            pixel[3] = self.channels[3][pixel[3] as usize];
        }
    }
}

#[allow(
    unsafe_code,
    reason = "dispatches to the AVX2 kernel after runtime detection"
)]
fn blend_coverage(
    span: &mut [u8],
    paint: &SolidPaint,
    tables: &FineTables,
    coverage: &[u8],
    simd: Simd,
) {
    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        unsafe { avx2::blend_coverage(span, paint, tables, coverage) };
        return;
    }
    let _ = simd;
    for (pixel, &alpha) in span.as_chunks_mut::<4>().0.iter_mut().zip(coverage) {
        if alpha == 0 {
            continue;
        }
        blend_pixel(pixel, paint, tables, tables.coverage(alpha));
    }
}

/// One pixel of source-over, in fixed-point linear light.
///
/// This is the reference the SIMD kernel must reproduce exactly. Every
/// operation is integer, so there is nothing for the two paths to round
/// differently.
#[inline]
pub(crate) fn blend_pixel(pixel: &mut [u8], paint: &SolidPaint, tables: &FineTables, cov: u32) {
    blend_levels(pixel, &paint.levels, tables, cov);
}

/// Source-over of premultiplied linear `levels`, in target byte order. The
/// operation every paint ends in: a solid supplies the same levels to every
/// pixel, a gradient its own to each.
#[inline]
pub(crate) fn blend_levels(pixel: &mut [u8], levels: &[u32; 4], tables: &FineTables, cov: u32) {
    let alpha = scale(levels[3], cov);
    let inverse = LINEAR_SCALE - alpha;

    for (slot, byte) in pixel.iter_mut().enumerate().take(3) {
        let source = scale(levels[slot], cov);
        let destination = tables.decode(*byte);
        let blended = source + scale(destination, inverse);
        *byte = tables.encode(blended.min(LINEAR_SCALE));
    }
    let destination = tables.decode_alpha(pixel[3]);
    let blended = alpha + scale(destination, inverse);
    pixel[3] = tables.encode_alpha(blended.min(LINEAR_SCALE));
}

/// `value * factor` in fixed point, rounded to nearest. Wrapping, as in every
/// loop over pixels, so it stays vector code in a program built with overflow
/// checks (D-116); a debug build still checks.
#[inline]
pub(crate) fn scale(value: u32, factor: u32) -> u32 {
    debug_assert!(
        value
            .checked_mul(factor)
            .is_some_and(|v| v <= u32::MAX - LINEAR_HALF)
    );
    value.wrapping_mul(factor).wrapping_add(LINEAR_HALF) >> LINEAR_SHIFT
}
