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
#![allow(
    unsafe_code,
    reason = "calls the AVX2 build of a loop after runtime detection"
)]

use otf_2d_engine_color::BlendSpace;

use super::tables::byte_level;
use super::{FineTables, LINEAR_HALF, LINEAR_SCALE, LINEAR_SHIFT, Simd, scale};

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

/// `value`, from 0 up to 2²³, without its fraction: what `as u32` gives.
/// That cast also has an answer for everything out of range, which keeps a
/// loop from vectorizing.
#[inline(always)]
pub(crate) fn whole(value: f32) -> u32 {
    // Adding 2²³ leaves no bits for the fraction, so the sum is `value` to
    // the nearest whole number, in the low bits; one too many when it went up.
    const ONES: f32 = 8_388_608.0;
    let sum = value + ONES;
    (sum.to_bits() & 0x007f_ffff) - u32::from(sum - ONES > value)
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

/// In an sRGB scene a level is proportional to its byte, so both conversions
/// are arithmetic and no table is read.
#[inline(always)]
fn blend_srgb(pixels: &mut [[u8; 4]], levels: &Levels, coverage: &[u8]) {
    let len = pixels.len().min(RUN);
    let [l0, l1, l2, l3] = &levels.0;
    let (l0, l1, l2, l3) = (&l0[..len], &l1[..len], &l2[..len], &l3[..len]);
    let (pixels, coverage) = (&mut pixels[..len], &coverage[..len]);
    for i in 0..len {
        let coverage = byte_level(u32::from(coverage[i]));
        let under = u32::from_le_bytes(pixels[i]);
        let alpha = scale(l3[i], coverage);
        let rest = LINEAR_SCALE - alpha;
        let channel = |level: u32, shift: u32| {
            let beneath = scale(byte_level((under >> shift) & 0xff), rest);
            byte_of((level + beneath).min(LINEAR_SCALE)) << shift
        };
        let over = channel(scale(l0[i], coverage), 0)
            | channel(scale(l1[i], coverage), 8)
            | channel(scale(l2[i], coverage), 16)
            | channel(alpha, 24);
        pixels[i] = over.to_le_bytes();
    }
}

/// A level as an alpha byte: [`FineTables::encode_alpha`].
#[inline(always)]
fn byte_of(level: u32) -> u32 {
    (level * 255 + LINEAR_HALF) >> LINEAR_SHIFT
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
        rests[i] = LINEAR_SCALE - scale(opacity[i], covers[i]);
    }
    for (slot, source) in levels.0.iter().enumerate().take(3) {
        let source = &source[..len];
        for i in 0..len {
            blended[i] = tables.decode(pixels[i][slot]);
        }
        for i in 0..len {
            let level = scale(source[i], covers[i]) + scale(blended[i], rests[i]);
            blended[i] = level.min(LINEAR_SCALE);
        }
        for i in 0..len {
            pixels[i][slot] = tables.encode(blended[i]);
        }
    }
    for i in 0..len {
        let under = byte_level(u32::from(pixels[i][3]));
        let level = LINEAR_SCALE - rests[i] + scale(under, rests[i]);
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
}
