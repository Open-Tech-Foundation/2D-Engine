//! What is done to a finished layer's own pixels before it is composited:
//! its soft mask (D-109).
//!
//! One scalar implementation for every kernel choice, so I-5 holds by
//! construction, and each pixel is a function of the same pixel alone, so
//! tiles equal the whole render (D-98).

use otf_2d_engine_scene::MaskKind;

use super::float::{load, store};
use super::{FineTables, scale};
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
            (sum + super::LINEAR_HALF) >> super::LINEAR_SHIFT
        }
    };
    if amount >= super::LINEAR_SCALE {
        return;
    }
    for channel in &mut pixel[..3] {
        *channel = tables.encode(scale(tables.decode(*channel), amount));
    }
    pixel[3] = tables.encode_alpha(scale(tables.decode_alpha(pixel[3]), amount));
}

#[cfg(test)]
mod tests {
    use super::*;
    use otf_2d_engine_color::BlendSpace;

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
        assert_eq!(
            LUMINANCE_LEVELS.iter().sum::<u32>(),
            super::super::LINEAR_SCALE
        );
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
}
