//! Paints and blends in runs of pixels (D-116).
//!
//! Every paint but a plain solid fill gives each pixel its own colour. Doing
//! that a pixel at a time costs more in what surrounds the arithmetic than in
//! the arithmetic: the same branches on the paint, the same table lookups, one
//! value at a time. So stage 6 works in runs of up to [`RUN`] pixels of one
//! row: a paint fills [`Levels`] for the whole run, and the run is blended at
//! once. Nothing is kept from one run to the next, and the buffers are on the
//! stack: this is the fine loop of Doc 01 §4 taken a few pixels at a time,
//! not a paint rendered into a temporary picture.
//!
//! # Bit-identical by construction (I-5)
//!
//! The loops are plain Rust, written so the compiler can vectorize them, and
//! compiled twice: for the target's baseline, and again with AVX2 enabled.
//! Both are the same operations in the same order on each pixel, and Rust
//! never contracts a multiply and an add into one, so they cannot differ.
//! Table lookups stay one at a time in both: AVX2's gathers are slower than
//! that on every Intel core up to Tiger Lake since the microcode that closes
//! CVE-2022-40982.
//!
//! # Overflow checks
//!
//! A program may build its dependencies with `overflow-checks = true`, and a
//! check that could panic on each pixel keeps a loop from vectorizing: these
//! ran up to four times slower in one. Levels are far below what overflows, so
//! the arithmetic here says it wraps, and debug assertions hold it to never
//! doing so.
#![allow(
    unsafe_code,
    reason = "calls the AVX2 build of a loop after runtime detection"
)]

use otf_2d_engine_color::BlendSpace;

use super::tables::byte_level;
use super::{FineTables, LINEAR_HALF, LINEAR_SCALE, LINEAR_SHIFT, Simd, scale};
use crate::shadow::{ShadowGrid, density_from};

/// The most pixels in a run.
pub(crate) const RUN: usize = 64;

/// The premultiplied levels of a run of pixels, in target byte order, one
/// array per channel. A pixel that is not painted has zeros, which blend to
/// exactly what was there.
#[derive(Debug, Clone)]
pub(crate) struct Levels(pub(crate) [[u32; RUN]; 4]);

impl Levels {
    pub(crate) const fn new() -> Levels {
        Levels([[0; RUN]; 4])
    }

    /// Sets pixel `at`; `None` is not painted.
    #[inline]
    pub(crate) fn set(&mut self, at: usize, levels: Option<[u32; 4]>) {
        for (channel, level) in self.0.iter_mut().zip(levels.unwrap_or([0; 4])) {
            channel[at] = level;
        }
    }

    /// Gives the first `len` pixels the same levels.
    #[inline]
    pub(crate) fn fill(&mut self, len: usize, levels: [u32; 4]) {
        for (channel, level) in self.0.iter_mut().zip(levels) {
            channel[..len].fill(level);
        }
    }
}

/// What a paint did with a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Painted {
    /// None of it is painted.
    Nothing,
    /// The pixels are finished: opaque colour was stored in them.
    Stored,
    /// The levels are filled in, to be blended.
    Levels,
}

/// Source-over of a run of stored pixels, each scaled by `alpha`: one row of a
/// finished layer on its way down. `levels` is room to work in.
#[inline]
pub(crate) fn layer_run(
    pixels: &mut [[u8; 4]],
    layer: &[[u8; 4]],
    alpha: u32,
    levels: &mut Levels,
    tables: &FineTables,
    simd: Simd,
) {
    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        unsafe { composite_avx2(pixels, layer, alpha, levels, tables) };
        return;
    }
    let _ = simd;
    composite(pixels, layer, alpha, levels, tables);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn composite_avx2(
    pixels: &mut [[u8; 4]],
    layer: &[[u8; 4]],
    alpha: u32,
    levels: &mut Levels,
    tables: &FineTables,
) {
    composite(pixels, layer, alpha, levels, tables);
}

#[inline(always)]
fn composite(
    pixels: &mut [[u8; 4]],
    layer: &[[u8; 4]],
    alpha: u32,
    levels: &mut Levels,
    tables: &FineTables,
) {
    let len = pixels.len().min(RUN);
    let layer = &layer[..len];
    if tables.space() == BlendSpace::Srgb {
        over_srgb(&mut pixels[..len], |i| {
            let over = u32::from_le_bytes(layer[i]);
            let level = |byte: u32| scale(byte_level(byte & 0xff), alpha);
            [
                level(over),
                level(over >> 8),
                level(over >> 16),
                level(over >> 24),
            ]
        });
        return;
    }
    for (slot, out) in levels.0.iter_mut().enumerate() {
        for (level, pixel) in out[..len].iter_mut().zip(layer) {
            *level = if slot < 3 {
                tables.decode(pixel[slot])
            } else {
                tables.decode_alpha(pixel[3])
            };
        }
        for level in &mut out[..len] {
            *level = scale(*level, alpha);
        }
    }
    blend_linear(pixels, levels, &[255; RUN][..len], tables);
}

/// Fills `levels` with a shadow's `color` (D-99) over the `len` pixels from
/// `(x, y)`: false when there is no shadow in the run, `None` when the run is
/// not all inside `grid`.
#[inline]
pub(crate) fn shadow_run(
    grid: &ShadowGrid<'_>,
    inset: bool,
    color: [u32; 4],
    (x, y): (u32, u32),
    len: usize,
    levels: &mut Levels,
    simd: Simd,
) -> Option<bool> {
    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        return unsafe { shadow_avx2(grid, inset, color, (x, y), len, levels) };
    }
    let _ = simd;
    shadow(grid, inset, color, (x, y), len, levels)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn shadow_avx2(
    grid: &ShadowGrid<'_>,
    inset: bool,
    color: [u32; 4],
    at: (u32, u32),
    len: usize,
    levels: &mut Levels,
) -> Option<bool> {
    shadow(grid, inset, color, at, len, levels)
}

#[inline(always)]
fn shadow(
    grid: &ShadowGrid<'_>,
    inset: bool,
    color: [u32; 4],
    (x, y): (u32, u32),
    len: usize,
    levels: &mut Levels,
) -> Option<bool> {
    let mut sums = [0.0f32; RUN];
    let sums = &mut sums[..len];
    if !grid.inside(x, y, sums) {
        return None;
    }
    let mut factors = [0u32; RUN];
    let factors = &mut factors[..len];
    for (factor, &sum) in factors.iter_mut().zip(&*sums) {
        let density = density_from(f64::from(sum), inset) as f32;
        *factor = whole(density * LINEAR_SCALE as f32 + 0.5);
    }
    if factors.iter().fold(0, |any, &factor| any | factor) == 0 {
        return Some(false);
    }
    let [colors @ .., alphas] = &mut levels.0;
    let alphas = &mut alphas[..len];
    for (alpha, &factor) in alphas.iter_mut().zip(&*factors) {
        *alpha = scale(color[3], factor);
    }
    for (out, color) in colors.iter_mut().zip(color) {
        for i in 0..len {
            // Nothing is painted where the alpha rounds to nothing, even in a
            // colour beyond sRGB, whose levels may be above its alpha.
            out[i] = scale(color, factors[i]) & 0u32.wrapping_sub(u32::from(alphas[i] != 0));
        }
    }
    Some(true)
}

/// `value`, from 0 up to 2²³, without its fraction: what `as u32` gives.
/// That cast also has an answer for everything out of range, which keeps a
/// loop from vectorizing.
#[inline(always)]
pub(crate) fn whole(value: f32) -> u32 {
    // Adding 2²³ leaves no bits for the fraction, so the sum is `value` to
    // the nearest whole number, in the low bits; one too many when it went up.
    const ONES: f32 = 8_388_608.0;
    let sum = value + ONES;
    (sum.to_bits() & 0x007f_ffff).wrapping_sub(u32::from(sum - ONES > value))
}

/// Source-over of a run of `levels` at `coverage`: what
/// [`super::blend_levels`] does, for every pixel.
#[inline]
pub(crate) fn blend_run(
    pixels: &mut [[u8; 4]],
    levels: &Levels,
    coverage: &[u8],
    tables: &FineTables,
    simd: Simd,
) {
    #[cfg(target_arch = "x86_64")]
    if simd == Simd::Avx2 {
        // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
        unsafe { blend_avx2(pixels, levels, coverage, tables) };
        return;
    }
    let _ = simd;
    blend(pixels, levels, coverage, tables);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn blend_avx2(pixels: &mut [[u8; 4]], levels: &Levels, coverage: &[u8], tables: &FineTables) {
    blend(pixels, levels, coverage, tables);
}

#[inline(always)]
fn blend(pixels: &mut [[u8; 4]], levels: &Levels, coverage: &[u8], tables: &FineTables) {
    match tables.space() {
        BlendSpace::Srgb => blend_srgb(pixels, levels, coverage),
        BlendSpace::LinearLight => blend_linear(pixels, levels, coverage, tables),
    }
}

#[inline(always)]
fn blend_srgb(pixels: &mut [[u8; 4]], levels: &Levels, coverage: &[u8]) {
    let len = pixels.len().min(RUN);
    let [l0, l1, l2, l3] = &levels.0;
    let (l0, l1, l2, l3) = (&l0[..len], &l1[..len], &l2[..len], &l3[..len]);
    let coverage = &coverage[..len];
    over_srgb(&mut pixels[..len], |i| {
        let coverage = byte_level(u32::from(coverage[i]));
        [l0[i], l1[i], l2[i], l3[i]].map(|level| scale(level, coverage))
    });
}

/// Source-over of the levels `source` gives each pixel. In an sRGB scene a
/// level is proportional to its byte, so both conversions are arithmetic and
/// no table is read.
#[inline(always)]
fn over_srgb(pixels: &mut [[u8; 4]], source: impl Fn(usize) -> [u32; 4]) {
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let under = u32::from_le_bytes(*pixel);
        let [c0, c1, c2, alpha] = source(i);
        debug_assert!(alpha <= LINEAR_SCALE);
        let rest = LINEAR_SCALE.wrapping_sub(alpha);
        let channel = |level: u32, shift: u32| {
            let beneath = scale(byte_level((under >> shift) & 0xff), rest);
            byte_of(level.wrapping_add(beneath).min(LINEAR_SCALE)) << shift
        };
        let over = channel(c0, 0) | channel(c1, 8) | channel(c2, 16) | channel(alpha, 24);
        *pixel = over.to_le_bytes();
    }
}

/// A level as an alpha byte: [`FineTables::encode_alpha`].
#[inline(always)]
fn byte_of(level: u32) -> u32 {
    debug_assert!(level <= LINEAR_SCALE);
    level.wrapping_mul(255).wrapping_add(LINEAR_HALF) >> LINEAR_SHIFT
}

/// In linear light a colour goes through the tables on the way in and out,
/// with the arithmetic between.
#[inline(always)]
fn blend_linear(pixels: &mut [[u8; 4]], levels: &Levels, coverage: &[u8], tables: &FineTables) {
    let len = pixels.len().min(RUN);
    let (pixels, coverage) = (&mut pixels[..len], &coverage[..len]);
    let mut covers = [0u32; RUN];
    let mut rests = [0u32; RUN];
    let mut blended = [0u32; RUN];
    let (covers, rests, blended) = (&mut covers[..len], &mut rests[..len], &mut blended[..len]);
    let opacity = &levels.0[3][..len];
    for i in 0..len {
        covers[i] = byte_level(u32::from(coverage[i]));
        let alpha = scale(opacity[i], covers[i]);
        debug_assert!(alpha <= LINEAR_SCALE);
        rests[i] = LINEAR_SCALE.wrapping_sub(alpha);
    }
    for (slot, source) in levels.0.iter().enumerate().take(3) {
        let source = &source[..len];
        for i in 0..len {
            blended[i] = tables.decode(pixels[i][slot]);
        }
        for i in 0..len {
            let level = scale(source[i], covers[i]).wrapping_add(scale(blended[i], rests[i]));
            blended[i] = level.min(LINEAR_SCALE);
        }
        for i in 0..len {
            pixels[i][slot] = tables.encode(blended[i]);
        }
    }
    for i in 0..len {
        let under = byte_level(u32::from(pixels[i][3]));
        let alpha = LINEAR_SCALE.wrapping_sub(rests[i]);
        let level = alpha.wrapping_add(scale(under, rests[i]));
        pixels[i][3] = byte_of(level.min(LINEAR_SCALE)) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fine::blend_levels;

    /// Every kernel choice this CPU has.
    fn kernels() -> impl Iterator<Item = Simd> {
        [Simd::Scalar, Simd::Avx2]
            .into_iter()
            .filter(|simd| simd.is_available())
    }

    #[test]
    fn whole_numbers_are_what_the_cast_gives() {
        // Every multiple of 1/4096 a byte is made from, and the values either
        // side of each: where rounding instead of cutting would show.
        for i in 0..=256 * 4096u32 {
            let value = i as f32 / 4096.0;
            for value in [value.next_down().max(0.0), value, value.next_up()] {
                assert_eq!(whole(value), value as u32, "{value}");
            }
        }
        for value in [4095.5f32, 4096.0, 4096.5, 8_388_607.0] {
            assert_eq!(whole(value), value as u32, "{value}");
        }
    }

    #[test]
    fn a_pixel_that_is_not_painted_keeps_its_bytes() {
        // Zero levels must blend to exactly what was there, for every byte.
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            let tables = FineTables::for_space(space);
            for simd in kernels() {
                let bytes: [u8; 256] = core::array::from_fn(|i| i as u8);
                for start in 0..4 {
                    let before: [[u8; 4]; RUN] =
                        core::array::from_fn(|i| [bytes[i * 4 + start % 4]; 4]);
                    let mut pixels = before;
                    blend_run(&mut pixels, &Levels::new(), &[255; RUN], &tables, simd);
                    assert_eq!(pixels, before, "{space:?} {simd:?}");
                }
            }
        }
    }

    #[test]
    fn a_run_blends_as_its_pixels_do_one_by_one() {
        // Every destination byte, coverages and levels across their range,
        // and every run length: the tails are where vector code goes wrong.
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            let tables = FineTables::for_space(space);
            for simd in kernels() {
                for round in 0..2048u32 {
                    let len = round as usize % RUN + 1;
                    let mix = |i: usize, salt: u32| {
                        (i as u32 + round * 64 + salt).wrapping_mul(2_654_435_761) >> 7
                    };
                    let mut levels = Levels::new();
                    let mut coverage = [0u8; RUN];
                    let mut pixels = [[0u8; 4]; RUN];
                    for i in 0..RUN {
                        let alpha = mix(i, 1) % (LINEAR_SCALE + 1);
                        let of = |salt| scale(mix(i, salt) % (LINEAR_SCALE + 1), alpha);
                        levels.set(i, Some([of(2), of(3), of(4), alpha]));
                        coverage[i] = match mix(i, 5) % 4 {
                            0 => 0,
                            1 => 255,
                            _ => mix(i, 6) as u8,
                        };
                        pixels[i] = mix(i, 7).to_le_bytes();
                    }
                    let mut expected = pixels;
                    for i in 0..len {
                        let levels = levels.0.each_ref().map(|channel| channel[i]);
                        let coverage = tables.coverage(coverage[i]);
                        blend_levels(&mut expected[i], &levels, &tables, coverage);
                    }
                    blend_run(&mut pixels[..len], &levels, &coverage, &tables, simd);
                    assert_eq!(pixels, expected, "{space:?} {simd:?}, {len} pixels");
                }
            }
        }
    }

    #[test]
    fn a_layers_run_composites_as_its_pixels_do_one_by_one() {
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            let tables = FineTables::for_space(space);
            for simd in kernels() {
                for round in 0..2048u32 {
                    let len = round as usize % RUN + 1;
                    let mix = |i: usize, salt: u32| {
                        (i as u32 + round * 64 + salt).wrapping_mul(2_654_435_761) >> 7
                    };
                    let alpha = mix(0, 1) % (LINEAR_SCALE + 1);
                    // Any bytes at all: a layer's colour may be above its
                    // alpha where a blend mode left it.
                    let layer: [[u8; 4]; RUN] =
                        core::array::from_fn(|i| (mix(i, 2) << 7 ^ mix(i, 3)).to_le_bytes());
                    let mut pixels: [[u8; 4]; RUN] =
                        core::array::from_fn(|i| (mix(i, 4) << 7 ^ mix(i, 5)).to_le_bytes());
                    let mut expected = pixels;
                    for i in 0..len {
                        let [r, g, b, a] = layer[i];
                        let levels = [
                            tables.decode(r),
                            tables.decode(g),
                            tables.decode(b),
                            tables.decode_alpha(a),
                        ]
                        .map(|level| scale(level, alpha));
                        blend_levels(&mut expected[i], &levels, &tables, LINEAR_SCALE);
                    }
                    let mut levels = Levels::new();
                    let run = &mut pixels[..len];
                    layer_run(run, &layer[..len], alpha, &mut levels, &tables, simd);
                    assert_eq!(pixels, expected, "{space:?} {simd:?}, {len} pixels");
                }
            }
        }
    }
}
