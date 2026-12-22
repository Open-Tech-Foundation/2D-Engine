//! Compositing a finished layer onto what is beneath it when source-over is
//! not enough: with a blend mode (D-103).
//!
//! One scalar `f32` implementation for both pipelines and every kernel
//! choice, so I-5 holds by construction. A pixel is a function of the
//! layer, the target and the backdrop at that pixel alone, so tiles equal
//! the whole render (D-98).

use otf_2d_engine_color::{BlendMode, src_over_premul};

use super::float::{load, store};
use super::{FineTables, LINEAR_SCALE, Window, quantize};
use crate::pixels::{PixelFormat, TargetMut};

/// How a layer composites, beyond plain source-over.
#[derive(Clone, Copy)]
pub struct GroupComposite<'a> {
    /// How its colour mixes with the backdrop's.
    pub blend: BlendMode,
    /// Its constant opacity.
    pub alpha: f32,
    /// What lies beneath the target itself, by pixel of the surface the
    /// target shows, premultiplied in the tables' blend space: the pixels
    /// under a layer whose buffer the target is, when the layer is not
    /// isolated from them. `None` when the target holds all there is.
    pub beneath: Option<&'a dyn Fn(u32, u32) -> [f32; 4]>,
}

impl core::fmt::Debug for GroupComposite<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("GroupComposite")
            .field("blend", &self.blend)
            .field("alpha", &self.alpha)
            .field("beneath", &self.beneath.is_some())
            .finish()
    }
}

/// Composites a layer's pixels down onto `target` as `how` says.
///
/// `layer` holds `width × height` pixels, packed, in `target`'s format, and
/// lands with its top-left corner at pixel `(x, y)` of the surface `target`
/// shows, as [`super::composite_layer`] places it. The colours mix in the
/// space of `tables`. Returns the pixels composited.
#[allow(clippy::too_many_arguments)]
pub fn composite_group(
    target: &mut TargetMut<'_>,
    x: u32,
    y: u32,
    layer: &[u8],
    width: u32,
    height: u32,
    how: &GroupComposite<'_>,
    tables: &FineTables,
) -> usize {
    if how.alpha.is_nan() || how.alpha <= 0.0 {
        return 0;
    }
    let alpha = how.alpha.min(1.0);
    let format = target.format();
    let size = format.bytes_per_pixel();
    let window = Window::of(target);
    let Some((first, column, columns)) = window.columns(x, width) else {
        return 0;
    };
    let skipped = (first - x) as usize;
    let mut composited = 0;
    for row in 0..height {
        let surface_y = y + row;
        let Some(at) = window.row(surface_y as i64) else {
            continue;
        };
        let Some(destination) = target.row_mut(at) else {
            break;
        };
        let start = (row as usize * width as usize + skipped) * size;
        let (Some(source), Some(destination)) = (
            layer.get(start..start + columns * size),
            destination.get_mut(column * size..(column + columns) * size),
        ) else {
            continue;
        };
        let pairs = source
            .chunks_exact(size)
            .zip(destination.chunks_exact_mut(size));
        for (index, (source, pixel)) in pairs.enumerate() {
            if source.iter().all(|&byte| byte == 0) {
                continue;
            }
            let source = decode_premul(source, format, tables).map(|v| v * alpha);
            let under = decode_premul(pixel, format, tables);
            let backdrop = match how.beneath {
                Some(beneath) => src_over_premul(under, beneath(first + index as u32, surface_y)),
                None => under,
            };
            let source = how.blend.over_backdrop(source, backdrop);
            encode_premul(pixel, src_over_premul(source, under), format, tables);
            composited += 1;
        }
    }
    composited
}

/// A pixel's bytes as premultiplied RGBA in the tables' blend space. Zero
/// for a slice shorter than a pixel.
pub fn decode_premul(pixel: &[u8], format: PixelFormat, tables: &FineTables) -> [f32; 4] {
    if format.is_float() {
        return pixel.first_chunk::<16>().map_or([0.0; 4], load);
    }
    let Some(pixel) = pixel.first_chunk::<4>() else {
        return [0.0; 4];
    };
    let level = |level: u32| level as f32 / LINEAR_SCALE as f32;
    let mut out = [0.0; 4];
    for (channel, &slot) in format.channel_order().iter().enumerate() {
        out[channel] = level(tables.decode(pixel[slot]));
    }
    out[3] = level(tables.decode_alpha(pixel[3]));
    out
}

/// Writes premultiplied RGBA in the tables' blend space as a pixel's bytes.
fn encode_premul(pixel: &mut [u8], color: [f32; 4], format: PixelFormat, tables: &FineTables) {
    if format.is_float() {
        if let Some(pixel) = pixel.first_chunk_mut::<16>() {
            store(pixel, color);
        }
        return;
    }
    let Some(pixel) = pixel.first_chunk_mut::<4>() else {
        return;
    };
    for (channel, &slot) in format.channel_order().iter().enumerate() {
        pixel[slot] = tables.encode(quantize(color[channel]));
    }
    pixel[3] = tables.encode_alpha(quantize(color[3]));
}
