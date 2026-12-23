//! What is done to a finished layer's own pixels before it is composited:
//! its soft mask (D-109) and its drop shadows (D-110).
//!
//! One scalar implementation for every kernel choice, so I-5 holds by
//! construction. A masked pixel is a function of the same pixel alone. A
//! shadow's is a function of the pixels within its blur's reach, in exact
//! integer arithmetic: the same whichever part of the layer is at hand, so
//! tiles equal the whole render (D-98).

use alloc::vec::Vec;

use otf_2d_engine_geom::Rect;
use otf_2d_engine_scene::{DeviceShadow, MaskKind};

use super::float::{load, store};
use super::{FineTables, LINEAR_HALF, LINEAR_SCALE, LINEAR_SHIFT, scale};
use crate::mask::{CoverageMask, mul_coverage};
use crate::pixels::PixelFormat;

/// The Rec. 709 luminance weights, as CSS masks and resvg use them.
const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The same in linear levels; they add up to one.
const LUMINANCE_LEVELS: [u32; 3] = [871, 2929, 296];

/// Some pixels of a surface, packed.
#[derive(Debug, Clone, Copy)]
pub struct MaskPixels<'a> {
    /// `width × height` pixels, in the format of the layer.
    pub pixels: &'a [u8],
    /// Where the top-left one is, by the layer's top-left pixel.
    pub x: i32,
    /// The same, down.
    pub y: i32,
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
}

/// Multiplies a layer's pixels by its mask's: by their alpha, or by their
/// luminance over black. Where the mask has no pixels, nothing is left.
///
/// `layer` is packed, `width` pixels to a row, in `format`; the arithmetic is
/// in the space of `tables`.
#[inline(never)]
pub fn mask_layer(
    layer: &mut [u8],
    width: u32,
    format: PixelFormat,
    kind: MaskKind,
    mask: &MaskPixels<'_>,
    tables: &FineTables,
) {
    let size = format.bytes_per_pixel();
    if width == 0 {
        return;
    }
    for (y, row) in layer.chunks_exact_mut(width as usize * size).enumerate() {
        let line = usize::try_from(y as i64 - i64::from(mask.y))
            .ok()
            .filter(|&line| line < mask.height as usize)
            .and_then(|line| {
                let len = mask.width as usize * size;
                mask.pixels.get(line * len..(line + 1) * len)
            });
        for (x, pixel) in row.chunks_exact_mut(size).enumerate() {
            let over = line.and_then(|line| {
                let x = usize::try_from(x as i64 - i64::from(mask.x)).ok()?;
                line.get(x * size..(x + 1) * size)
            });
            let Some(over) = over else {
                pixel.fill(0);
                continue;
            };
            if format.is_float() {
                mask_float(pixel, over, kind);
            } else {
                mask_bytes(pixel, over, kind, format, tables);
            }
        }
    }
}

fn mask_float(pixel: &mut [u8], over: &[u8], kind: MaskKind) {
    let (Some(pixel), Some(over)) = (pixel.first_chunk_mut::<16>(), over.first_chunk::<16>())
    else {
        return;
    };
    let [r, g, b, a] = load(over);
    let amount = match kind {
        MaskKind::Alpha => a,
        MaskKind::Luminosity => r * LUMINANCE[0] + g * LUMINANCE[1] + b * LUMINANCE[2],
    };
    // Written so NaN hides.
    let amount = if amount > 0.0 { amount.min(1.0) } else { 0.0 };
    if amount < 1.0 {
        store(pixel, load(pixel).map(|v| v * amount));
    }
}

fn mask_bytes(
    pixel: &mut [u8],
    over: &[u8],
    kind: MaskKind,
    format: PixelFormat,
    tables: &FineTables,
) {
    let (Some(pixel), Some(over)) = (pixel.first_chunk_mut::<4>(), over.first_chunk::<4>()) else {
        return;
    };
    if *pixel == [0; 4] {
        return;
    }
    let amount = match kind {
        MaskKind::Alpha => tables.decode_alpha(over[3]),
        MaskKind::Luminosity => {
            let sum: u32 = format
                .channel_order()
                .iter()
                .zip(LUMINANCE_LEVELS)
                .map(|(&slot, weight)| tables.decode(over[slot]) * weight)
                .sum();
            (sum + LINEAR_HALF) >> LINEAR_SHIFT
        }
    };
    if amount >= LINEAR_SCALE {
        return;
    }
    for channel in &mut pixel[..3] {
        *channel = tables.encode(scale(tables.decode(*channel), amount));
    }
    pixel[3] = tables.encode_alpha(scale(tables.decode_alpha(pixel[3]), amount));
}

// ------------------------------------------------------------ drop shadows

/// The most bytes the content of a layer that casts shadows may take, or nine
/// times the surface's own when that is more (D-110). Such a layer holds what
/// casts a shadow into the surface from outside it, so its size is the
/// shadows' to decide.
pub const MAX_LAYER_BYTES: u64 = 64 << 20;

/// A drop shadow ready to paint: its lengths in device pixels, and its
/// colour premultiplied in the space the layer blends in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowCast {
    /// Where it lies and how far it is blurred.
    pub shape: DeviceShadow,
    /// Premultiplied RGBA.
    pub color: [f32; 4],
}

/// The buffers [`cast_shadows`] works in, kept between frames (I-9).
#[derive(Debug, Default)]
pub struct EffectWork {
    /// The casting alpha blurred across, column by column.
    across: Vec<u16>,
    /// The same blurred down too, row by row.
    shadow: Vec<u16>,
    row: Vec<u16>,
    line: Vec<u64>,
    sums: Vec<u64>,
}

impl EffectWork {
    /// Bytes held.
    pub fn memory_usage(&self) -> usize {
        (self.across.capacity() + self.shadow.capacity() + self.row.capacity()) * 2
            + (self.line.capacity() + self.sums.capacity()) * 8
    }
}

/// Paints a layer's shadows and then its content into `out`, `width` pixels
/// to a row, which holds transparent pixels. `content` is placed by `out`'s
/// top-left. The first shadow is on top, right beneath the content (D-110).
///
/// `out` may be any part of what the layer shows, as long as `content` holds
/// every pixel within reach of it that the layer has.
#[inline(never)]
pub fn cast_shadows(
    out: &mut [u8],
    width: u32,
    content: &MaskPixels<'_>,
    format: PixelFormat,
    shadows: &[ShadowCast],
    tables: &FineTables,
    work: &mut EffectWork,
) {
    let size = format.bytes_per_pixel();
    if width == 0 || out.is_empty() {
        return;
    }
    let height = out.len() / (width as usize * size);
    for shadow in shadows.iter().rev() {
        if !blurred_alpha(width as usize, height, content, format, &shadow.shape, work) {
            continue;
        }
        let levels = shadow.color.map(|v| {
            // `as` saturates, and NaN becomes 0.
            ((v * LINEAR_SCALE as f32 + 0.5) as u32).min(LINEAR_SCALE)
        });
        for (pixel, &amount) in out.chunks_exact_mut(size).zip(&work.shadow) {
            if amount == 0 {
                continue;
            }
            if format.is_float() {
                if let Some(pixel) = pixel.first_chunk_mut::<16>() {
                    let amount = f32::from(amount) / f32::from(u16::MAX);
                    over_float(pixel, shadow.color.map(|v| v * amount));
                }
            } else if let Some(pixel) = pixel.first_chunk_mut::<4>() {
                let amount = (u32::from(amount) * LINEAR_SCALE + 0x7fff) / 0xffff;
                over_bytes(pixel, levels.map(|v| scale(v, amount)), format, tables);
            }
        }
    }
    for (y, row) in out.chunks_exact_mut(width as usize * size).enumerate() {
        let Some(line) = content.row(y as i64, size) else {
            continue;
        };
        let (from, skip) = overlap(content.x);
        for (pixel, over) in row
            .chunks_exact_mut(size)
            .skip(from)
            .zip(line.chunks_exact(size).skip(skip))
        {
            if format.is_float() {
                if let (Some(pixel), Some(over)) =
                    (pixel.first_chunk_mut::<16>(), over.first_chunk::<16>())
                {
                    over_float(pixel, load(over));
                }
            } else if over[3] == 255 || *pixel == [0; 4] {
                pixel.copy_from_slice(over);
            } else if let Some(pixel) = pixel.first_chunk_mut::<4>()
                && over != [0; 4]
            {
                let mut source = [0; 4];
                for (level, slot) in source.iter_mut().zip(format.channel_order()) {
                    *level = tables.decode(over[slot]);
                }
                source[3] = tables.decode_alpha(over[3]);
                over_bytes(pixel, source, format, tables);
            }
        }
    }
}

/// For something `at` pixels right of a row's start: how much of the row to
/// skip, and how much of the thing.
fn overlap(at: i32) -> (usize, usize) {
    (at.max(0) as usize, at.min(0).unsigned_abs() as usize)
}

impl MaskPixels<'_> {
    /// Row `y` as the layer counts them.
    fn row(&self, y: i64, size: usize) -> Option<&[u8]> {
        let row = usize::try_from(y - i64::from(self.y)).ok()?;
        let len = self.width as usize * size;
        if row >= self.height as usize {
            return None;
        }
        self.pixels.get(row * len..(row + 1) * len)
    }
}

/// Source-over of premultiplied `color`.
fn over_float(pixel: &mut [u8; 16], color: [f32; 4]) {
    let under = load(pixel);
    let rest = 1.0 - color[3];
    store(pixel, core::array::from_fn(|i| color[i] + under[i] * rest));
}

/// Source-over of premultiplied levels.
fn over_bytes(pixel: &mut [u8; 4], source: [u32; 4], format: PixelFormat, tables: &FineTables) {
    let rest = LINEAR_SCALE - source[3].min(LINEAR_SCALE);
    for (level, slot) in source.into_iter().zip(format.channel_order()) {
        let sum = level + scale(tables.decode(pixel[slot]), rest);
        pixel[slot] = tables.encode(sum.min(LINEAR_SCALE));
    }
    let sum = source[3] + scale(tables.decode_alpha(pixel[3]), rest);
    pixel[3] = tables.encode_alpha(sum.min(LINEAR_SCALE));
}

/// Fills `work.shadow` with `content`'s alpha moved and blurred by `shape`,
/// over `width × height` pixels. False when none of it is there.
fn blurred_alpha(
    width: usize,
    height: usize,
    content: &MaskPixels<'_>,
    format: PixelFormat,
    shape: &DeviceShadow,
    work: &mut EffectWork,
) -> bool {
    let (Some(x), Some(y)) = (
        Blur::new(shape.offset.x, shape.sigma.x),
        Blur::new(shape.offset.y, shape.sigma.y),
    ) else {
        return false;
    };
    let size = format.bytes_per_pixel();
    // The rows of the content that reach the output.
    let (above, below) = y.casting(height);
    let first = above.max(i64::from(content.y));
    let last = below.min(i64::from(content.y) + i64::from(content.height));
    let Some(rows) = usize::try_from(last - first).ok().filter(|&rows| rows > 0) else {
        return false;
    };

    work.across.clear();
    work.across.resize(width * rows, 0);
    let mut any = false;
    for i in 0..rows {
        let Some(line) = content.row(first + i as i64, size) else {
            continue;
        };
        work.row.clear();
        work.row
            .extend(line.chunks_exact(size).map(|pixel| alpha(pixel, format)));
        if work.row.iter().all(|&alpha| alpha == 0) {
            continue;
        }
        any = true;
        let across = &mut work.across;
        x.line(
            &work.row,
            i64::from(content.x),
            width,
            &mut work.line,
            &mut work.sums,
            |at, value| across[at * rows + i] = value,
        );
    }
    if !any {
        return false;
    }
    work.shadow.clear();
    work.shadow.resize(width * height, 0);
    for (column, casting) in work.across.chunks_exact(rows).enumerate() {
        if casting.iter().all(|&alpha| alpha == 0) {
            continue;
        }
        let shadow = &mut work.shadow;
        y.line(
            casting,
            first,
            height,
            &mut work.line,
            &mut work.sums,
            |at, value| shadow[at * width + column] = value,
        );
    }
    true
}

/// A pixel's alpha, of `u16::MAX`.
fn alpha(pixel: &[u8], format: PixelFormat) -> u16 {
    if format.is_float() {
        let alpha = pixel.first_chunk().map_or(0.0, |pixel| load(pixel)[3]);
        // `as` saturates, and NaN becomes 0.
        (alpha * f32::from(u16::MAX) + 0.5) as u16
    } else {
        u16::from(pixel[3]) * 257
    }
}

/// A move and a blur along one axis.
struct Blur {
    /// Whole pixels moved, and 256ths of one more.
    shift: i64,
    fraction: u64,
    kernel: Kernel,
}

enum Kernel {
    /// Weights from the centre out, which add up to 65,536 with both sides.
    Weights([u64; Kernel::SMALL + 1]),
    /// Three box filters in a row, this wide.
    Boxes([usize; 3]),
}

impl Kernel {
    /// The reach of the widest weighted kernel.
    const SMALL: usize = 6;

    /// Below a deviation of two pixels the Gaussian itself; from there three
    /// box filters, as the SVG specification gives them for
    /// `feGaussianBlur` and browsers draw it.
    fn new(sigma: f64) -> Kernel {
        if sigma >= 2.0 {
            let width = (sigma * 3.0 * core::f64::consts::TAU.sqrt() / 4.0 + 0.5).floor() as usize;
            // Two even boxes half a pixel to either side and an odd one
            // between keep the result centred.
            return Kernel::Boxes([width, width, width | 1]);
        }
        let mut weights = [0; Kernel::SMALL + 1];
        weights[0] = 1 << 16;
        if sigma > 0.0 {
            let at = |i: usize| (-((i * i) as f64) / (2.0 * sigma * sigma)).exp();
            // Out to three deviations, which is all a shadow is promised to
            // reach (`DeviceShadow::reach`).
            let reach = (sigma * 3.0).ceil() as usize;
            let total = 1.0 + 2.0 * (1..=reach).map(at).sum::<f64>();
            for (i, weight) in weights.iter_mut().enumerate().take(reach + 1).skip(1) {
                *weight = (at(i) / total * 65536.0 + 0.5) as u64;
            }
            weights[0] -= 2 * weights[1..].iter().sum::<u64>();
        }
        Kernel::Weights(weights)
    }

    /// How many pixels to either side a result depends on.
    fn reach(&self) -> usize {
        match self {
            Kernel::Weights(weights) => weights.iter().rposition(|&w| w > 0).unwrap_or(0),
            Kernel::Boxes(widths) => (widths.iter().sum::<usize>() - 3) / 2,
        }
    }
}

impl Blur {
    /// `None` when it moves everything out of any surface.
    fn new(offset: f64, sigma: f64) -> Option<Blur> {
        if offset.is_nan() || offset.abs() > f64::from(i32::MAX) {
            return None;
        }
        let steps = (offset * 256.0).round() as i64;
        Some(Blur {
            shift: steps.div_euclid(256),
            fraction: steps.rem_euclid(256) as u64,
            kernel: Kernel::new(sigma),
        })
    }

    /// The positions, from and up to, that reach the output `0..len`.
    fn casting(&self, len: usize) -> (i64, i64) {
        let reach = self.kernel.reach() as i64;
        (-self.shift - 1 - reach, len as i64 - self.shift + reach)
    }

    /// Blurs `input`, whose first value is at `start`, and gives `out` each
    /// of `len` results. Past the input all is zero.
    fn line(
        &self,
        input: &[u16],
        start: i64,
        len: usize,
        line: &mut Vec<u64>,
        sums: &mut Vec<u64>,
        mut out: impl FnMut(usize, u16),
    ) {
        let (from, to) = self.casting(len);
        let reach = self.kernel.reach();
        line.clear();
        line.resize((to - from) as usize, 0);
        let (skip, before) = if start >= from {
            ((start - from) as usize, 0)
        } else {
            (0, (from - start) as usize)
        };
        for (to, &from) in line.iter_mut().skip(skip).zip(input.iter().skip(before)) {
            *to = u64::from(from);
        }
        // `sums[i]`: the blurred value at `from + reach + i`.
        match &self.kernel {
            Kernel::Weights(weights) => {
                sums.clear();
                sums.extend(line.windows(2 * reach + 1).map(|window| {
                    let sides: u64 = (1..=reach)
                        .map(|i| weights[i] * (window[reach - i] + window[reach + i]))
                        .sum();
                    (weights[0] * window[reach] + sides + 0x8000) >> 16
                }));
            }
            Kernel::Boxes(widths) => {
                let mut total = 1u64;
                for &width in widths {
                    total *= width as u64;
                    box_sums(line, width, sums);
                    core::mem::swap(line, sums);
                }
                sums.clear();
                sums.extend(
                    line[2 * reach..]
                        .iter()
                        .map(|sum| (sum + total / 2) / total),
                );
            }
        }
        for (at, pair) in sums.windows(2).take(len).enumerate() {
            let value = (pair[1] * (256 - self.fraction) + pair[0] * self.fraction + 128) >> 8;
            out(at, value as u16);
        }
    }
}

/// The sum of the last `width` values, at each of `values`.
fn box_sums(values: &[u64], width: usize, sums: &mut Vec<u64>) {
    sums.clear();
    let mut sum = 0;
    let leaving = core::iter::repeat_n(0, width).chain(values.iter().copied());
    sums.extend(values.iter().zip(leaving).map(|(entering, leaving)| {
        sum = sum + entering - leaving;
        sum
    }));
}

/// Scales a layer's pixels by how much of each `clip` covers, and by `mask`.
/// The layer is packed, `width` pixels to a row, its top-left pixel at
/// `(x, y)` where the rectangle and the mask are.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn clip_layer(
    layer: &mut [u8],
    width: u32,
    (x, y): (u32, u32),
    format: PixelFormat,
    clip: Rect,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
) {
    let size = format.bytes_per_pixel();
    if width == 0 {
        return;
    }
    // How much of the pixel at `at` lies between two edges.
    let within = |at: u32, from: f64, to: f64| {
        let at = f64::from(at);
        (to.min(at + 1.0) - from.max(at)).clamp(0.0, 1.0)
    };
    for (y, row) in (y..).zip(layer.chunks_exact_mut(width as usize * size)) {
        let down = within(y, clip.y0, clip.y1);
        for (x, pixel) in (x..).zip(row.chunks_exact_mut(size)) {
            let covered = (down * within(x, clip.x0, clip.x1) * 255.0 + 0.5) as u8;
            let covered = mask.map_or(covered, |mask| mul_coverage(covered, mask.at(x, y)));
            match (covered, format.is_float()) {
                (255, _) => {}
                (0, _) => pixel.fill(0),
                (_, true) => {
                    if let Some(pixel) = pixel.first_chunk_mut::<16>() {
                        let amount = f32::from(covered) / 255.0;
                        store(pixel, load(pixel).map(|v| v * amount));
                    }
                }
                (_, false) => {
                    let amount = tables.coverage(covered);
                    for channel in &mut pixel[..3] {
                        *channel = tables.encode(scale(tables.decode(*channel), amount));
                    }
                    pixel[3] = tables.encode_alpha(scale(tables.decode_alpha(pixel[3]), amount));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use otf_2d_engine_color::BlendSpace;
    use otf_2d_engine_geom::Vec2;

    const WHITE: [u8; 4] = [255; 4];

    fn masked(pixel: [u8; 4], over: [u8; 4], kind: MaskKind, space: BlendSpace) -> [u8; 4] {
        let mut layer = pixel;
        let mask = MaskPixels {
            pixels: &over,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let tables = FineTables::for_space(space);
        mask_layer(
            &mut layer,
            1,
            PixelFormat::Rgba8Premul,
            kind,
            &mask,
            &tables,
        );
        layer
    }

    #[test]
    fn an_opaque_or_white_mask_changes_no_byte_and_an_empty_one_hides_all() {
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            for kind in [MaskKind::Alpha, MaskKind::Luminosity] {
                for v in 0..=255u8 {
                    let pixel = [v, v / 2, v / 3, v];
                    assert_eq!(masked(pixel, WHITE, kind, space), pixel);
                    assert_eq!(masked(pixel, [0; 4], kind, space), [0; 4]);
                }
            }
            assert_eq!(
                masked(WHITE, [0, 0, 0, 255], MaskKind::Luminosity, space),
                [0; 4],
                "opaque black is dark"
            );
        }
    }

    #[test]
    fn luminosity_weighs_the_channels() {
        let of = |over| masked(WHITE, over, MaskKind::Luminosity, BlendSpace::Srgb)[3];
        assert_eq!(of([255, 0, 0, 255]), 54);
        assert_eq!(of([0, 255, 0, 255]), 182);
        assert_eq!(of([0, 0, 255, 255]), 18);
        assert_eq!(LUMINANCE_LEVELS.iter().sum::<u32>(), LINEAR_SCALE);
    }

    #[test]
    fn past_the_masks_pixels_nothing_is_left() {
        let mut layer = [255u8; 4 * 9];
        let mask = MaskPixels {
            pixels: &[255; 4],
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        mask_layer(
            &mut layer,
            3,
            PixelFormat::Rgba8Premul,
            MaskKind::Alpha,
            &mask,
            &FineTables::new(),
        );
        for (i, pixel) in layer.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(pixel[0] == 255, i == 4, "pixel {i}");
        }
        // A mask that begins before the layer.
        let mut layer = [255u8; 4];
        let pixels = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255];
        let mask = MaskPixels {
            pixels: &pixels,
            x: -1,
            y: -1,
            width: 2,
            height: 2,
        };
        mask_layer(
            &mut layer,
            1,
            PixelFormat::Bgra8Premul,
            MaskKind::Alpha,
            &mask,
            &FineTables::new(),
        );
        assert_eq!(layer, [255; 4]);
    }

    #[test]
    fn a_float_mask_is_clamped_and_nan_hides() {
        let of = |over: [f32; 4], kind| {
            let bytes =
                |c: [f32; 4]| -> Vec<u8> { c.iter().flat_map(|v| v.to_ne_bytes()).collect() };
            let mut layer = bytes([0.5, 0.25, 1.5, 1.0]);
            let over = bytes(over);
            let mask = MaskPixels {
                pixels: &over,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            mask_layer(
                &mut layer,
                1,
                PixelFormat::Rgba32FPremul,
                kind,
                &mask,
                &FineTables::new(),
            );
            load(layer.first_chunk().expect("a pixel"))
        };
        let whole = [0.5, 0.25, 1.5, 1.0];
        assert_eq!(of([0.0, 0.0, 0.0, 2.0], MaskKind::Alpha), whole);
        assert_eq!(of([3.0, 3.0, 3.0, 1.0], MaskKind::Luminosity), whole);
        assert_eq!(
            of([0.0, 0.0, 0.0, 0.5], MaskKind::Alpha),
            whole.map(|v| v * 0.5)
        );
        assert_eq!(of([f32::NAN; 4], MaskKind::Alpha), [0.0; 4]);
        assert_eq!(of([f32::NAN; 4], MaskKind::Luminosity), [0.0; 4]);
    }

    /// What one opaque pixel at (`cx`, `cy`) of a 41-pixel square casts.
    fn spot(shape: DeviceShadow, (cx, cy): (usize, usize)) -> Vec<u16> {
        let mut pixels = vec![0u8; 41 * 41 * 4];
        pixels[(cy * 41 + cx) * 4 + 3] = 255;
        let content = MaskPixels {
            pixels: &pixels,
            x: 0,
            y: 0,
            width: 41,
            height: 41,
        };
        let mut work = EffectWork::default();
        let format = PixelFormat::Rgba8Premul;
        if !blurred_alpha(41, 41, &content, format, &shape, &mut work) {
            return vec![0; 41 * 41];
        }
        work.shadow
    }

    fn shape(dx: f64, dy: f64, sx: f64, sy: f64) -> DeviceShadow {
        DeviceShadow {
            offset: Vec2::new(dx, dy),
            sigma: Vec2::new(sx, sy),
        }
    }

    /// The blur's mass, centre and spread are the Gaussian's: exactly one,
    /// where it was moved to, and σ, bar a box filter's rounding of it.
    #[test]
    fn a_blur_keeps_the_gaussians_mass_centre_and_deviation() {
        for sigma in [0.0, 0.3, 0.8, 1.4, 1.99, 2.0, 2.6, 3.0, 3.7, 5.0] {
            for (dx, dy) in [(0.0, 0.0), (3.0, -2.0), (0.5, 0.25), (-1.75, 2.5)] {
                let image = spot(shape(dx, dy, sigma, sigma), (20, 20));
                let (mut mass, mut mean, mut second) = (0.0, 0.0, 0.0);
                for (i, &value) in image.iter().enumerate() {
                    let (x, v) = ((i % 41) as f64 - 20.0 - dx, f64::from(value) / 65535.0);
                    mass += v;
                    mean += v * x;
                    second += v * x * x;
                }
                let fraction = dx.rem_euclid(1.0);
                let deviation = (second - fraction * (1.0 - fraction)).max(0.0).sqrt();
                assert!((mass - 1.0).abs() < 0.02, "σ {sigma}: mass {mass}");
                assert!(mean.abs() < 0.03, "σ {sigma} by {dx}: off by {mean}");
                // Sampled once a pixel, a Gaussian much narrower than one is
                // narrower still, in every renderer.
                assert!(
                    sigma < 0.5 || (deviation - sigma).abs() < 0.1 + sigma * 0.1,
                    "σ {sigma}: {deviation}"
                );
            }
        }
    }

    #[test]
    fn a_shadow_neither_moved_nor_blurred_is_the_alpha_itself() {
        let image = spot(shape(0.0, 0.0, 0.0, 0.0), (7, 9));
        for (i, &value) in image.iter().enumerate() {
            assert_eq!(value, if i == 9 * 41 + 7 { 65535 } else { 0 });
        }
        let moved = spot(shape(100.0, 0.0, 1.0, 1.0), (7, 9));
        assert!(moved.iter().all(|&v| v == 0), "moved out");
        for bad in [f64::NAN, f64::INFINITY, 1e300] {
            assert!(
                spot(shape(bad, 0.0, 1.0, 1.0), (7, 9))
                    .iter()
                    .all(|&v| v == 0)
            );
        }
    }

    /// The scene's promise of a shadow's reach covers every kernel's.
    #[test]
    fn no_blur_reaches_past_what_the_scene_says() {
        for i in 0..53_200 {
            let sigma = f64::from(i) / 100.0;
            let reach = shape(0.0, 0.0, sigma, sigma).reach().x;
            assert!(
                Kernel::new(sigma).reach() as f64 + 1.0 <= reach,
                "σ {sigma}"
            );
        }
    }

    /// Any part of the output, from any part of the content that reaches
    /// it, is the same bytes as the whole.
    #[test]
    fn a_part_of_a_shadow_is_the_whole_ones() {
        let (w, h) = (37usize, 29usize);
        for format in [PixelFormat::Rgba8Premul, PixelFormat::Rgba32FPremul] {
            let size = format.bytes_per_pixel();
            let pixels: Vec<u8> = (0..w * h)
                .flat_map(|i| {
                    let a = [0u8, 255, 90, 0, 200][(i * 7 + i / w) % 5];
                    if format.is_float() {
                        let v = f32::from(a) / 255.0;
                        [v * 0.5, v * 0.25, v, v]
                            .iter()
                            .flat_map(|v| v.to_ne_bytes())
                            .collect()
                    } else {
                        vec![a / 2, a / 4, a, a]
                    }
                })
                .collect();
            for (dx, sigma) in [(3.3, 0.0), (-4.0, 1.2), (2.6, 3.4)] {
                let shadows = [
                    ShadowCast {
                        shape: shape(dx, 1.7, sigma, sigma * 0.5),
                        color: [0.1, 0.2, 0.0, 0.7],
                    },
                    ShadowCast {
                        shape: shape(-dx, 0.0, 0.7, sigma),
                        color: [0.0, 0.0, 0.0, 1.0],
                    },
                ];
                let tables = FineTables::new();
                let mut work = EffectWork::default();
                let mut cast = |x0: i32, y0: i32, cw: usize, ch: usize| {
                    let content = MaskPixels {
                        pixels: &pixels,
                        x: -x0,
                        y: -y0,
                        width: w as u32,
                        height: h as u32,
                    };
                    let mut out = vec![0; cw * ch * size];
                    cast_shadows(
                        &mut out, cw as u32, &content, format, &shadows, &tables, &mut work,
                    );
                    out
                };
                let whole = cast(-20, -20, 80, 70);
                for (x, y, cw, ch) in [(0, 0, 1, 70), (13, 11, 30, 1), (25, 30, 9, 13)] {
                    let part = cast(x as i32 - 20, y as i32 - 20, cw, ch);
                    for row in 0..ch {
                        let at = ((y + row) * 80 + x) * size;
                        assert!(
                            part[row * cw * size..][..cw * size] == whole[at..][..cw * size],
                            "{format:?} σ {sigma}, part at ({x}, {y}), row {row}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_clip_scales_by_the_covered_area() {
        let mut layer = [255u8; 4 * 9];
        clip_layer(
            &mut layer,
            3,
            (5, 7),
            PixelFormat::Rgba8Premul,
            Rect::new(5.5, 0.0, 7.0, 9.0),
            None,
            &FineTables::for_space(BlendSpace::Srgb),
        );
        let alphas: Vec<u8> = layer.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        assert_eq!(alphas, [128, 255, 0, 128, 255, 0, 0, 0, 0]);
    }
}
