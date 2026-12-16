//! Image paints for stage 6 (T3.6, D-85).
//!
//! # Evaluated per pixel, not materialised
//!
//! As with gradients, an image is a function from a pixel's centre to a
//! colour (Doc 01 §4): the centre is carried back through the inverse of the
//! image's transform into image space and the caller's pixels are read there.
//! Nothing is resampled into a buffer first, and nothing is carried between
//! pixels, so a pixel's colour depends on its coordinates alone and threading
//! cannot change it.
//!
//! # Image space
//!
//! Texel `(i, j)` covers `[i, i+1) × [j, j+1)`, so the image covers exactly
//! `[0, w] × [0, h]` — how Canvas `drawImage`, SVG `<image>` and a PDF image
//! XObject place one. Nearest reads the texel the point falls in; bilinear
//! weighs the four texel centres around it, with the weights rounded to
//! 1/256. At identity a pixel centre lands on a texel centre, every weight
//! but one is zero, and the source byte comes through unchanged.
//!
//! # Filtered as stored, then composited in linear light
//!
//! Bilinear mixes the stored bytes — premultiplied, gamma-encoded — and rounds
//! the mix back to a byte, as D-71 interpolates gradient stops: what browsers
//! do, so an image matches the document that placed it. The byte then goes to
//! linear light and is composited like everything else (D-31).
//!
//! # Scalar only
//!
//! One implementation serves every [`super::Simd`] choice, so I-5 holds by
//! construction, as it does for gradients.

use otf_2d_engine_color::{BlendSpace, alpha8_to_f32, srgb8_to_linear};
use otf_2d_engine_geom::{Affine, Point};
use otf_2d_engine_scene::Sampling;

use super::{FineTables, LINEAR_SCALE, scale};
use crate::image::ImageView;
use crate::math::floor;
use crate::pixels::{PixelFormat, quantize};

/// What an image shows outside its own rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageEdge {
    /// Points outside read the nearest edge texel. For an image draw, whose
    /// geometry is the image's own rectangle: pixels on its antialiased edge
    /// have their centres just outside it, and must still show the image.
    Clamp,
    /// Nothing is painted outside. For an image used as the paint of a
    /// fill or a stroke, whose shape may reach past the image.
    Transparent,
}

/// An image prepared for one draw on one target.
#[derive(Debug, Clone, Copy)]
pub struct ImagePaint<'a> {
    view: ImageView<'a>,
    /// Device space to image space.
    inverse: Affine,
    sampling: Sampling,
    edge: ImageEdge,
    /// The draw's alpha as a linear level; [`LINEAR_SCALE`] for none.
    alpha: u32,
    /// The same unquantized, for the `f32` pipeline.
    opacity: f32,
    /// Source byte position of R, G and B.
    source: [usize; 3],
    /// Target byte position of R, G and B.
    target: [usize; 3],
    /// Where the `f32` pipeline blends (D-100).
    space: BlendSpace,
}

impl<'a> ImagePaint<'a> {
    /// The same paint for an `f32` pipeline blending in `space` (D-100);
    /// linear light unless set. The `u8` pipeline takes its space from its
    /// [`FineTables`].
    pub fn with_space(self, space: BlendSpace) -> ImagePaint<'a> {
        ImagePaint { space, ..self }
    }

    /// Prepares `view`, placed by `transform` (image space to device space)
    /// and faded by `alpha`, for a target in `format`.
    ///
    /// `None` when nothing would be painted: a view the renderer cannot read
    /// (see [`ImageView::check`]), a transform with no finite inverse, or an
    /// alpha of zero.
    pub fn new(
        view: ImageView<'a>,
        transform: Affine,
        sampling: Sampling,
        alpha: f32,
        edge: ImageEdge,
        format: PixelFormat,
    ) -> Option<ImagePaint<'a>> {
        view.check().ok()?;
        let inverse = transform.inverse()?;
        if !inverse.as_coefficients().iter().all(|c| c.is_finite()) {
            return None;
        }
        let opacity = alpha;
        let alpha = quantize(alpha);
        if alpha == 0 {
            return None;
        }
        Some(ImagePaint {
            view,
            inverse,
            sampling,
            edge,
            alpha,
            opacity,
            source: view.format.channel_order(),
            target: format.channel_order(),
            space: BlendSpace::LinearLight,
        })
    }

    /// The paint at pixel `(x, y)` as premultiplied linear levels in target
    /// byte order; `None` where nothing is painted.
    #[inline]
    pub(super) fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        let p = self.inverse * Point::new(x as f64 + 0.5, y as f64 + 0.5);
        let texel = self.sample(p.x, p.y)?;
        if texel == [0; 4] {
            return None;
        }
        let mut levels = [0u32; 4];
        for channel in 0..3 {
            levels[self.target[channel]] = tables.decode(texel[self.source[channel]]);
        }
        levels[3] = tables.decode_alpha(texel[3]);
        if self.alpha < LINEAR_SCALE {
            for level in &mut levels {
                *level = scale(*level, self.alpha);
            }
        }
        Some(levels)
    }

    /// The paint at pixel `(x, y)` for the `f32` pipeline: premultiplied
    /// linear RGBA, the sampled bytes decoded without a fixed-point step and
    /// faded by the unquantized alpha; `None` where nothing is painted.
    #[inline]
    pub(super) fn color_f32_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        let p = self.inverse * Point::new(x as f64 + 0.5, y as f64 + 0.5);
        let texel = self.sample(p.x, p.y)?;
        if texel == [0; 4] {
            return None;
        }
        let opacity = self.opacity.clamp(0.0, 1.0);
        let decode = match self.space {
            BlendSpace::LinearLight => srgb8_to_linear,
            BlendSpace::Srgb => alpha8_to_f32,
        };
        Some([
            decode(texel[self.source[0]]) * opacity,
            decode(texel[self.source[1]]) * opacity,
            decode(texel[self.source[2]]) * opacity,
            alpha8_to_f32(texel[3]) * opacity,
        ])
    }

    /// The stored bytes at image-space point `(u, v)`, in source byte order.
    #[inline]
    fn sample(&self, u: f64, v: f64) -> Option<[u8; 4]> {
        // A NaN from a degenerate transform fails every comparison, so it is
        // caught here before anything is converted to an index.
        if !(u.is_finite() && v.is_finite()) {
            return None;
        }
        let (width, height) = (self.view.width as f64, self.view.height as f64);
        if self.edge == ImageEdge::Transparent && !(u >= 0.0 && u < width && v >= 0.0 && v < height)
        {
            return None;
        }
        Some(match self.sampling {
            Sampling::Nearest => self.texel(index(u, self.view.width), index(v, self.view.height)),
            Sampling::Bilinear => {
                // Texel centres sit at half-integers; measure from them. The
                // clamp keeps the arithmetic small far outside the image and
                // changes nothing inside it.
                let (x0, wx) = split(u - 0.5, width);
                let (y0, wy) = split(v - 0.5, height);
                let last_x = self.view.width as i64 - 1;
                let last_y = self.view.height as i64 - 1;
                let x1 = (x0 + 1).clamp(0, last_x) as u32;
                let y1 = (y0 + 1).clamp(0, last_y) as u32;
                let x0 = x0.clamp(0, last_x) as u32;
                let y0 = y0.clamp(0, last_y) as u32;
                let t00 = self.texel(x0, y0);
                let t10 = self.texel(x1, y0);
                let t01 = self.texel(x0, y1);
                let t11 = self.texel(x1, y1);
                let (ix, iy) = (256 - wx, 256 - wy);
                let w00 = ix * iy;
                let w10 = wx * iy;
                let w01 = ix * wy;
                let w11 = wx * wy;
                let mut out = [0u8; 4];
                for (channel, byte) in out.iter_mut().enumerate() {
                    let sum = t00[channel] as u32 * w00
                        + t10[channel] as u32 * w10
                        + t01[channel] as u32 * w01
                        + t11[channel] as u32 * w11;
                    // The weights sum to 65536, so this is a rounded mean of
                    // bytes and cannot exceed 255.
                    *byte = ((sum + 32768) >> 16) as u8;
                }
                out
            }
        })
    }

    /// The four bytes of texel `(x, y)`, which lies inside the image.
    #[inline]
    fn texel(&self, x: u32, y: u32) -> [u8; 4] {
        // The property tests run in debug builds and hold every index here.
        debug_assert!(
            x < self.view.width && y < self.view.height,
            "texel ({x}, {y}) outside {}×{}",
            self.view.width,
            self.view.height
        );
        let at = y as usize * self.view.stride + x as usize * 4;
        match self.view.pixels.get(at..at + 4) {
            Some(&[a, b, c, d]) => [a, b, c, d],
            // `check` has proven every texel is there; this is never taken.
            _ => [0; 4],
        }
    }
}

/// The texel index along one axis for coordinate `t`, clamped to the image.
#[inline]
fn index(t: f64, size: u32) -> u32 {
    // `t` is finite. Comparing in floating point first keeps the cast in
    // range whatever `t` is.
    if t < 0.0 {
        0
    } else if t >= size as f64 {
        size - 1
    } else {
        t as u32
    }
}

/// Splits a texel-centre coordinate into the texel at or before it and the
/// weight of the one after, in 1/256ths.
#[inline]
fn split(t: f64, size: f64) -> (i64, u32) {
    let t = t.clamp(-1.0, size);
    let whole = floor(t);
    let weight = ((t - whole) * 256.0 + 0.5) as u32;
    // A fraction a hair under one rounds to 256: all the weight on the next
    // texel, which is the same point.
    (whole as i64, weight.min(256))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint<'a>(view: ImageView<'a>, transform: Affine, sampling: Sampling) -> ImagePaint<'a> {
        ImagePaint::new(
            view,
            transform,
            sampling,
            1.0,
            ImageEdge::Clamp,
            PixelFormat::Rgba8Premul,
        )
        .expect("paint")
    }

    #[test]
    fn at_identity_both_samplers_read_the_texel_under_the_centre() {
        let bytes: [u8; 16] = [
            10, 20, 30, 255, 40, 50, 60, 255, //
            70, 80, 90, 255, 100, 110, 120, 255,
        ];
        let view = ImageView::new(&bytes, 2, 2, PixelFormat::Rgba8Premul);
        for sampling in [Sampling::Nearest, Sampling::Bilinear] {
            let p = paint(view, Affine::IDENTITY, sampling);
            assert_eq!(p.sample(0.5, 0.5), Some([10, 20, 30, 255]));
            assert_eq!(p.sample(1.5, 0.5), Some([40, 50, 60, 255]));
            assert_eq!(p.sample(1.5, 1.5), Some([100, 110, 120, 255]));
        }
    }

    #[test]
    fn bilinear_halfway_is_the_rounded_mean_of_the_bytes() {
        let bytes: [u8; 8] = [0, 0, 0, 255, 255, 101, 3, 255];
        let view = ImageView::new(&bytes, 2, 1, PixelFormat::Rgba8Premul);
        let p = paint(view, Affine::IDENTITY, Sampling::Bilinear);
        // Halfway between the centres at 0.5 and 1.5: (0 + 255) / 2 rounds
        // up to 128, 101 / 2 to 51, 3 / 2 to 2.
        assert_eq!(p.sample(1.0, 0.5), Some([128, 51, 2, 255]));
        // A quarter of the way.
        assert_eq!(p.sample(0.75, 0.5), Some([64, 25, 1, 255]));
    }

    #[test]
    fn clamp_reads_the_edge_and_transparent_reads_nothing() {
        let bytes: [u8; 8] = [9, 9, 9, 255, 200, 200, 200, 255];
        let view = ImageView::new(&bytes, 2, 1, PixelFormat::Rgba8Premul);
        let clamp = paint(view, Affine::IDENTITY, Sampling::Bilinear);
        assert_eq!(clamp.sample(-3.0, 0.5), Some([9, 9, 9, 255]));
        assert_eq!(clamp.sample(1e300, -1e300), Some([200, 200, 200, 255]));
        let transparent = ImagePaint::new(
            view,
            Affine::IDENTITY,
            Sampling::Nearest,
            1.0,
            ImageEdge::Transparent,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
        assert_eq!(transparent.sample(-0.01, 0.5), None);
        assert_eq!(transparent.sample(2.0, 0.5), None);
        assert_eq!(transparent.sample(1.99, 0.99), Some([200, 200, 200, 255]));
        assert_eq!(transparent.sample(f64::NAN, 0.5), None);
    }

    #[test]
    fn nothing_to_paint_is_no_paint() {
        let bytes = [0u8; 4];
        let view = ImageView::new(&bytes, 1, 1, PixelFormat::Rgba8Premul);
        let make = |transform: Affine, alpha: f32| {
            ImagePaint::new(
                view,
                transform,
                Sampling::Nearest,
                alpha,
                ImageEdge::Clamp,
                PixelFormat::Rgba8Premul,
            )
        };
        assert!(make(Affine::IDENTITY, 1.0).is_some());
        assert!(make(Affine::IDENTITY, 0.0).is_none());
        assert!(make(Affine::IDENTITY, f32::NAN).is_none());
        assert!(make(Affine::scale(0.0), 1.0).is_none());
        let empty = ImageView::new(&bytes, 0, 1, PixelFormat::Rgba8Premul);
        assert!(
            ImagePaint::new(
                empty,
                Affine::IDENTITY,
                Sampling::Nearest,
                1.0,
                ImageEdge::Clamp,
                PixelFormat::Rgba8Premul
            )
            .is_none()
        );
    }

    #[test]
    fn source_and_target_orders_are_both_honoured() {
        // A BGRA texel holding red, drawn into an RGBA target.
        let bytes: [u8; 4] = [0, 0, 255, 255];
        let view = ImageView::new(&bytes, 1, 1, PixelFormat::Bgra8Premul);
        let tables = FineTables::new();
        let p = paint(view, Affine::IDENTITY, Sampling::Nearest);
        assert_eq!(
            p.levels_at(0, 0, &tables),
            Some([LINEAR_SCALE, 0, 0, LINEAR_SCALE])
        );
    }
}
