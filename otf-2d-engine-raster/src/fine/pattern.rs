//! Tiling pattern paints for stage 6 (TD.4, D-105).
//!
//! One step of the pattern, its *cell*, is drawn once at the size it has on
//! the target, then read at each pixel through the inverse of the pattern's
//! transform, wrapping at the cell's edges. A pixel's colour depends on its
//! coordinates alone, so windows and threads cannot change it.
//!
//! When a step is a whole number of pixels and the pattern lands on whole
//! pixels, every pixel reads one of the cell's unchanged. Otherwise the four
//! around it are mixed, with the weights images use: as stored, premultiplied
//! in the target's own encoding.
//!
//! One scalar implementation serves every [`super::Simd`] choice (I-5).

use otf_2d_engine_color::{BlendSpace, Color};
use otf_2d_engine_geom::{Affine, Point, Vec2};
use otf_2d_engine_scene::Tiling;

use super::{FineTables, SolidPaint, scale};
use crate::math::{ceil, floor, sqrt};
use crate::pixels::PixelFormat;

/// The most bytes one pattern's cell may take: 4096 × 4096 pixels of an
/// 8-bit target, a quarter as many of a float one.
pub const MAX_PATTERN_CELL_BYTES: u64 = 64 << 20;

/// One step of a tiling pattern, as pixels to draw once and repeat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatternCell {
    pub width: u32,
    pub height: u32,
    /// Pattern space into the cell's pixels: the tile box's top-left corner
    /// lands at the origin, one step along at `(width, height)`.
    pub from_pattern: Affine,
    /// Device pixels into the cell's, before wrapping.
    from_device: Affine,
}

impl PatternCell {
    /// The cell of `tiling` under `transform`, pattern space to device
    /// space: as many pixels each way as a step covers, rounded up.
    ///
    /// `Ok(None)` when the transform flattens the pattern, so nothing can be
    /// painted with it; the size as the error when the cell would take more
    /// than [`MAX_PATTERN_CELL_BYTES`] at `bytes_per_pixel`.
    pub fn new(
        tiling: &Tiling,
        transform: Affine,
        bytes_per_pixel: usize,
    ) -> Result<Option<PatternCell>, (f64, f64)> {
        let [a, b, c, d, ..] = transform.as_coefficients();
        let pixels = |x: f64, y: f64, step: f64| {
            let length = sqrt(x * x + y * y) * step;
            let nearest = floor(length + 0.5);
            // A step a rounding error from whole is whole.
            let whole = if (length - nearest).abs() < 1.0 / 1024.0 {
                nearest
            } else {
                ceil(length)
            };
            whole.max(1.0)
        };
        let (width, height) = (pixels(a, b, tiling.x_step), pixels(c, d, tiling.y_step));
        let Some(inverse) = transform.inverse() else {
            return Ok(None);
        };
        if !inverse.as_coefficients().iter().all(|c| c.is_finite()) {
            return Ok(None);
        }
        let bytes = width * height * bytes_per_pixel as f64;
        if bytes.is_nan() || bytes > MAX_PATTERN_CELL_BYTES as f64 {
            return Err((width, height));
        }
        let from_pattern = Affine::translate(Vec2::new(-tiling.rect.x0, -tiling.rect.y0)).then(
            Affine::scale_non_uniform(width / tiling.x_step, height / tiling.y_step),
        );
        Ok(Some(PatternCell {
            width: width as u32,
            height: height as u32,
            from_pattern,
            from_device: inverse.then(from_pattern),
        }))
    }

    /// The bytes the cell takes at `bytes_per_pixel`.
    pub fn len(&self, bytes_per_pixel: usize) -> usize {
        self.width as usize * self.height as usize * bytes_per_pixel
    }
}

/// A drawn cell, prepared as the paint of one draw.
#[derive(Debug, Clone, Copy)]
pub struct PatternPaint<'a> {
    cell: PatternCell,
    /// Packed, in the target's format and blend space.
    pixels: &'a [u8],
    format: PixelFormat,
    /// An uncoloured pattern's colour, for each pipeline; the cell then
    /// gives only its alpha.
    stencil: Option<([u32; 4], [f32; 4])>,
}

impl<'a> PatternPaint<'a> {
    /// `pixels` hold `cell`, packed, in the target's `format`, drawn in
    /// `tables`' blend space. `color` is an uncoloured pattern's.
    ///
    /// `None` when there are fewer pixels than the cell has.
    pub fn new(
        cell: PatternCell,
        pixels: &'a [u8],
        color: Option<Color>,
        format: PixelFormat,
        tables: &FineTables,
    ) -> Option<PatternPaint<'a>> {
        let space: BlendSpace = tables.space();
        Some(PatternPaint {
            pixels: pixels.get(..cell.len(format.bytes_per_pixel()))?,
            cell,
            format,
            stencil: color.map(|color| {
                (
                    SolidPaint::new(color, format, tables).levels,
                    space.premul(color),
                )
            }),
        })
    }

    /// The four cell pixels around the centre of device pixel `(x, y)`, as
    /// indices, and their weights in 1/65536ths.
    #[inline]
    fn around(&self, x: u32, y: u32) -> Option<([usize; 4], [u32; 4])> {
        let p = self.cell.from_device * Point::new(x as f64 + 0.5, y as f64 + 0.5);
        if !(p.x.is_finite() && p.y.is_finite()) {
            return None;
        }
        let (x0, x1, wx) = wrap(p.x, self.cell.width);
        let (y0, y1, wy) = wrap(p.y, self.cell.height);
        let width = self.cell.width as usize;
        let (ix, iy) = (256 - wx, 256 - wy);
        Some((
            [
                y0 * width + x0,
                y0 * width + x1,
                y1 * width + x0,
                y1 * width + x1,
            ],
            [ix * iy, wx * iy, ix * wy, wx * wy],
        ))
    }

    /// The paint at `(x, y)` as premultiplied levels in target byte order.
    #[inline]
    pub(super) fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        let (at, weights) = self.around(x, y)?;
        let texels = self.pixels.as_chunks::<4>().0;
        let mut sums = [32768u32; 4];
        for (at, weight) in at.into_iter().zip(weights) {
            if weight == 0 {
                continue;
            }
            for (sum, &byte) in sums.iter_mut().zip(texels.get(at)?) {
                *sum += byte as u32 * weight;
            }
        }
        let texel = sums.map(|sum| (sum >> 16) as u8);
        if texel == [0; 4] {
            return None;
        }
        let alpha = tables.decode_alpha(texel[3]);
        Some(match self.stencil {
            Some((levels, _)) => levels.map(|level| scale(level, alpha)),
            None => [
                tables.decode(texel[0]),
                tables.decode(texel[1]),
                tables.decode(texel[2]),
                alpha,
            ],
        })
    }

    /// The paint at `(x, y)` for the `f32` pipeline, unclamped.
    #[inline]
    pub(super) fn color_f32_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        let (at, weights) = self.around(x, y)?;
        let texels = self.pixels.as_chunks::<16>().0;
        let mut color = [0.0f32; 4];
        for (at, weight) in at.into_iter().zip(weights) {
            if weight == 0 {
                continue;
            }
            let weight = weight as f32 / 65536.0;
            let channels = texels.get(at)?.as_chunks::<4>().0;
            for (sum, bytes) in color.iter_mut().zip(channels) {
                *sum += f32::from_ne_bytes(*bytes) * weight;
            }
        }
        if color == [0.0; 4] {
            return None;
        }
        Some(match self.stencil {
            Some((_, premul)) => premul.map(|channel| channel * color[3]),
            None => color,
        })
    }

    /// The format the cell was drawn in, which the target must share.
    pub(super) fn format(&self) -> PixelFormat {
        self.format
    }
}

/// The two texels around coordinate `t` of a cell `size` wide that repeats,
/// and the weight of the second in 1/256ths.
#[inline]
fn wrap(t: f64, size: u32) -> (usize, usize, u32) {
    let length = size as f64;
    let inside = t - floor(t / length) * length;
    let centred = (inside - 0.5).clamp(-0.5, length);
    let whole = floor(centred);
    let weight = ((centred - whole) * 256.0 + 0.5) as u32;
    let first = (whole as i64).rem_euclid(size as i64) as usize;
    let second = if first + 1 == size as usize {
        0
    } else {
        first + 1
    };
    if weight >= 256 {
        // The next texel exactly: read it alone.
        (second, second, 0)
    } else {
        (first, second, weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otf_2d_engine_geom::Rect;

    fn tiling(width: f64, height: f64) -> Tiling {
        Tiling::new(Rect::new(3.0, 5.0, 3.0 + width, 5.0 + height))
    }

    #[test]
    fn a_cell_covers_one_step_in_device_pixels() {
        let cell = PatternCell::new(&tiling(4.0, 2.5), Affine::scale(3.0), 4)
            .expect("fits")
            .expect("visible");
        assert_eq!((cell.width, cell.height), (12, 8));
        let corner = cell.from_pattern * Point::new(7.0, 7.5);
        assert!((corner.x - 12.0).abs() < 1e-9 && (corner.y - 8.0).abs() < 1e-9);
    }

    #[test]
    fn a_cell_past_the_limit_is_refused_with_its_size() {
        let fits = PatternCell::new(&tiling(4096.0, 4096.0), Affine::IDENTITY, 4);
        assert!(matches!(fits, Ok(Some(_))));
        let float = PatternCell::new(&tiling(4096.0, 4096.0), Affine::IDENTITY, 16);
        assert_eq!(float, Err((4096.0, 4096.0)));
        let over = PatternCell::new(&tiling(4097.0, 4096.0), Affine::IDENTITY, 4);
        assert_eq!(over, Err((4097.0, 4096.0)));
    }

    #[test]
    fn a_flattened_pattern_paints_nothing() {
        let flat = Affine::scale_non_uniform(1.0, 0.0);
        assert_eq!(PatternCell::new(&tiling(4.0, 4.0), flat, 4), Ok(None));
    }

    #[test]
    fn coordinates_wrap_both_ways() {
        // Pixel centres on texel centres: one texel, all the weight.
        assert_eq!(wrap(0.5, 4), (0, 1, 0));
        assert_eq!(wrap(3.5, 4), (3, 0, 0));
        assert_eq!(wrap(4.5, 4), (0, 1, 0));
        assert_eq!(wrap(-0.5, 4), (3, 0, 0));
        // Halfway across the seam mixes the last texel and the first.
        assert_eq!(wrap(4.0, 4), (3, 0, 128));
        assert_eq!(wrap(8.0, 1), (0, 0, 128));
        for t in [-1e18, 1e18, 7.999_999_999, f64::MAX] {
            let (first, second, weight) = wrap(t, 5);
            assert!(first < 5 && second < 5 && weight < 256, "{t}");
        }
    }
}
