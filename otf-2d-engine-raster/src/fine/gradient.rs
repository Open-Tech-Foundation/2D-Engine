//! Gradient paints for stage 6 (T3.4).
//!
//! # Evaluated per pixel, not materialised
//!
//! Doc 01 §4 has paint evaluated inline in the fine loop, never rendered into
//! a temporary buffer first. So a gradient here is a function from a pixel's
//! centre to a colour: the centre is carried back through the draw's inverse
//! transform into the space the gradient was specified in, the gradient
//! parameter `t` is read off there, and the colour at `t` is blended exactly as
//! a solid colour is. Nothing is cached between pixels, so the colour of a
//! pixel depends on its coordinates alone — not on where its span starts or
//! which band it fell in — and threading cannot change the answer.
//!
//! # Interpolated in sRGB, premultiplied (D-71)
//!
//! Stops are interpolated as gamma-encoded sRGB values premultiplied by
//! alpha: what CSS, Canvas 2D and SVG do, and what a PDF DeviceRGB shading
//! does, so the documents and front-ends that feed the engine get the
//! gradients their sources describe. Premultiplied, so a stop fading to
//! transparent does not drag a grey fringe through the middle. The colour is
//! then rounded to the target's byte — an opaque gradient pixel comes out as
//! exactly that byte — and composited in linear light like everything else
//! (D-31): the interpolation space is a property of the paint, the blend is
//! the pipeline's.
//!
//! # Scalar only
//!
//! There is one implementation, and both the scalar and the AVX2 dispatch run
//! it, so I-5's bit-identity holds by construction. A SIMD gradient kernel is
//! an optimisation for later, measured against this one.

use alloc::vec::Vec;

use otf_2d_engine_color::{BlendSpace, Color, ColorSpace, linear_to_srgb, srgb_to_linear};
use otf_2d_engine_geom::{Affine, Point};
use otf_2d_engine_scene::Extend;

use super::{FineTables, scale};
use crate::math::{floor, sqrt};
use crate::pixels::{PixelFormat, quantize};

/// One gradient stop, prepared for the fine loop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// Position along the gradient, in `[0, 1]` and never before the stop
    /// ahead of it.
    pub offset: f64,
    /// sRGB-encoded RGBA, premultiplied by alpha, in R, G, B, A order.
    pub color: [f32; 4],
    /// The same without clamping the colour into sRGB: what the `f32`
    /// pipeline interpolates, so a wide-gamut stop keeps its gamut (D-87).
    pub extended: [f32; 4],
}

impl GradientStop {
    /// Prepares `stops` into `out`, replacing what was there.
    ///
    /// Offsets are clamped into `[0, 1]` and raised to the one before where
    /// they fall behind it, which is the CSS rule: stops are never reordered,
    /// and two at the same offset make a hard edge. `out` is reused across
    /// draws, so preparing allocates nothing once it has grown (I-9).
    pub fn prepare_into(stops: impl Iterator<Item = (f32, Color)>, out: &mut Vec<GradientStop>) {
        out.clear();
        let mut floor_offset = 0.0f64;
        for (offset, color) in stops {
            let offset = if offset.is_nan() {
                floor_offset
            } else {
                (offset as f64).clamp(floor_offset, 1.0)
            };
            floor_offset = offset;
            out.push(GradientStop {
                offset,
                color: encode_premul(color),
                extended: encode_premul_extended(color),
            });
        }
    }
}

/// A colour as sRGB-encoded components, premultiplied.
fn encode_premul(color: Color) -> [f32; 4] {
    let [r, g, b, a] = color.convert_to(ColorSpace::Srgb).to_straight();
    let a = if a.is_nan() { 0.0 } else { a.clamp(0.0, 1.0) };
    let encode = |v: f32| {
        let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        linear_to_srgb(v) * a
    };
    [encode(r), encode(g), encode(b), a]
}

/// [`encode_premul`] without the clamp on colour: components outside `0..=1`
/// are encoded through the sRGB curve mirrored about zero, as extended sRGB
/// is. Alpha still clamps; it has no gamut.
fn encode_premul_extended(color: Color) -> [f32; 4] {
    let [r, g, b, a] = color.convert_to(ColorSpace::Srgb).to_straight();
    let a = if a.is_nan() { 0.0 } else { a.clamp(0.0, 1.0) };
    let encode = |v: f32| {
        let v = if v.is_finite() { v } else { 0.0 };
        linear_to_srgb(v) * a
    };
    [encode(r), encode(g), encode(b), a]
}

/// The geometry of a gradient, in the coordinates of the path it paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientGeometry {
    /// `t` runs from 0 at `start` to 1 at `end`, constant across the line
    /// through each point perpendicular to them.
    Linear { start: Point, end: Point },
    /// `t` runs from 0 at `focal` to 1 on the circle of `radius` about
    /// `center` — a two-point conical gradient whose start circle has no
    /// radius. With the focal point at the centre it is the plain radial
    /// gradient, `|p − center| / radius`.
    Radial {
        center: Point,
        radius: f64,
        focal: Point,
    },
}

/// How `t` is read from a pixel, prepared for one draw.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    /// `t = tx·x + ty·y + t0` in device space: the inverse transform and the
    /// projection onto the gradient's axis fold into one affine function.
    Linear { tx: f64, ty: f64, t0: f64 },
    /// The device point is carried back through `inverse` and solved there.
    Radial {
        inverse: Affine,
        focal: Point,
        /// `center − focal`.
        axis: (f64, f64),
        /// `|axis|² − radius²`: negative while the focal point is inside the
        /// circle, which is the case where every point has a `t`.
        a: f64,
    },
    /// The geometry has no extent — a linear gradient whose ends coincide, a
    /// radial one with no radius. SVG paints the last stop's colour across the
    /// whole shape, and so does this.
    Last,
}

/// A gradient prepared for one draw on one target.
#[derive(Debug, Clone, Copy)]
pub struct GradientPaint<'a> {
    shape: Shape,
    extend: Extend,
    stops: &'a [GradientStop],
    /// Target byte position of each of R, G and B.
    order: [usize; 3],
    /// Where the `f32` pipeline blends (D-100).
    space: BlendSpace,
}

impl<'a> GradientPaint<'a> {
    /// The same paint for an `f32` pipeline blending in `space` (D-100);
    /// linear light unless set. Interpolation is the same in both (D-71);
    /// the `u8` pipeline takes its space from its [`FineTables`].
    pub fn with_space(self, space: BlendSpace) -> GradientPaint<'a> {
        GradientPaint { space, ..self }
    }

    /// Prepares a gradient drawn under `transform`.
    ///
    /// `None` when there is nothing to paint: no stops, or a transform that
    /// cannot be inverted — which also flattens the path it paints to
    /// nothing, so the draw would cover no pixel anyway.
    pub fn new(
        geometry: GradientGeometry,
        extend: Extend,
        transform: Affine,
        stops: &'a [GradientStop],
        format: PixelFormat,
    ) -> Option<GradientPaint<'a>> {
        if stops.is_empty() {
            return None;
        }
        let inverse = transform.inverse()?;
        if !inverse.as_coefficients().iter().all(|c| c.is_finite()) {
            return None;
        }
        let shape = match geometry {
            GradientGeometry::Linear { start, end } => {
                let (vx, vy) = (end.x - start.x, end.y - start.y);
                let length2 = vx * vx + vy * vy;
                if !length2.is_finite() || length2 <= 0.0 {
                    Shape::Last
                } else {
                    // p = inverse(d); t = (p − start)·v / |v|².
                    let [ia, ib, ic, id, ie, iff] = inverse.as_coefficients();
                    Shape::Linear {
                        tx: (ia * vx + ib * vy) / length2,
                        ty: (ic * vx + id * vy) / length2,
                        t0: ((ie - start.x) * vx + (iff - start.y) * vy) / length2,
                    }
                }
            }
            GradientGeometry::Radial {
                center,
                radius,
                focal,
            } => {
                if !radius.is_finite() || radius <= 0.0 {
                    Shape::Last
                } else {
                    let axis = (center.x - focal.x, center.y - focal.y);
                    Shape::Radial {
                        inverse,
                        focal,
                        axis,
                        a: axis.0 * axis.0 + axis.1 * axis.1 - radius * radius,
                    }
                }
            }
        };
        Some(GradientPaint {
            shape,
            extend,
            stops,
            order: format.channel_order(),
            space: BlendSpace::LinearLight,
        })
    }

    /// The gradient parameter at the centre of pixel `(x, y)`, before the
    /// extend mode; `None` where the gradient is not defined.
    #[inline]
    fn t_at(&self, x: u32, y: u32) -> Option<f64> {
        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
        match self.shape {
            Shape::Linear { tx, ty, t0 } => Some(tx * px + ty * py + t0),
            // Never read: `levels_at` paints the last stop before asking.
            Shape::Last => Some(1.0),
            Shape::Radial {
                inverse,
                focal,
                axis,
                a,
            } => {
                let p = inverse * Point::new(px, py);
                conical_t(p.x - focal.x, p.y - focal.y, axis, a)
            }
        }
    }

    /// The colour at `t`, as sRGB-encoded premultiplied RGBA: each stop's
    /// `color`, or with `extended` each stop's unclamped colour.
    #[inline]
    fn color_at(&self, t: f64, extended: bool) -> Option<[f32; 4]> {
        let t = extend(t, self.extend)?;
        let stops = self.stops;
        let pick = |stop: &GradientStop| {
            if extended { stop.extended } else { stop.color }
        };
        let first = stops[0];
        if t <= first.offset {
            return Some(pick(&first));
        }
        let last = stops[stops.len() - 1];
        if t >= last.offset {
            return Some(pick(&last));
        }
        // Stops are few — two or three in nearly every gradient there is — so
        // a walk beats a search. `t` is strictly inside, so a later stop with
        // an offset past it exists.
        let mut index = 1;
        while stops[index].offset <= t {
            index += 1;
        }
        let (from, to) = (stops[index - 1], stops[index]);
        // `to.offset > t >= from.offset`, so the span is never zero here: a
        // hard stop is stepped over by the walk, not divided by.
        let f = ((t - from.offset) / (to.offset - from.offset)) as f32;
        let (from, to) = (pick(&from), pick(&to));
        let mut color = [0.0f32; 4];
        for (channel, out) in color.iter_mut().enumerate() {
            *out = from[channel] + (to[channel] - from[channel]) * f;
        }
        Some(color)
    }

    /// The paint at pixel `(x, y)` for the `f32` pipeline: premultiplied
    /// linear RGBA in extended sRGB, with no rounding to a byte; `None` where
    /// nothing is painted.
    #[inline]
    pub(super) fn color_f32_at(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        let color = if self.shape == Shape::Last {
            self.stops[self.stops.len() - 1].extended
        } else {
            self.color_at(self.t_at(x, y)?, true)?
        };
        let alpha = color[3];
        if alpha.is_nan() || alpha <= 0.0 {
            return None;
        }
        // Interpolated encoded and premultiplied (D-71), which is what an
        // sRGB blend wants as it is (D-100).
        if self.space == BlendSpace::Srgb {
            return Some(color);
        }
        // To linear light by dividing alpha out, decoding, and multiplying
        // it back.
        Some([
            srgb_to_linear(color[0] / alpha) * alpha,
            srgb_to_linear(color[1] / alpha) * alpha,
            srgb_to_linear(color[2] / alpha) * alpha,
            alpha,
        ])
    }

    /// The paint at pixel `(x, y)` as premultiplied linear levels in target
    /// byte order, ready for the blend; `None` where nothing is painted.
    #[inline]
    pub(super) fn levels_at(&self, x: u32, y: u32, tables: &FineTables) -> Option<[u32; 4]> {
        let color = if self.shape == Shape::Last {
            // Not `t = 1` through the extend mode: repeat would fold that
            // back to the first stop.
            self.stops[self.stops.len() - 1].color
        } else {
            self.color_at(self.t_at(x, y)?, false)?
        };
        let alpha = quantize(color[3]);
        if alpha == 0 {
            return None;
        }
        let mut levels = [0u32; 4];
        for (channel, &slot) in self.order.iter().enumerate() {
            // Divide alpha back out, round to the target's byte, and only then
            // go to linear light: the colour a browser would have written.
            let encoded = (color[channel] / color[3]).clamp(0.0, 1.0);
            let byte = (encoded * 255.0 + 0.5) as u8;
            levels[slot] = scale(tables.decode(byte), alpha);
        }
        levels[3] = alpha;
        Some(levels)
    }
}

/// Applies an extend mode, mapping any `t` into `[0, 1]`.
#[inline]
fn extend(t: f64, mode: Extend) -> Option<f64> {
    if !t.is_finite() {
        return None;
    }
    Some(match mode {
        Extend::Pad => t.clamp(0.0, 1.0),
        Extend::Repeat => t - floor(t),
        Extend::Reflect => {
            let m = t - 2.0 * floor(0.5 * t);
            if m > 1.0 { 2.0 - m } else { m }
        }
    })
}

/// `t` for the point `p − focal` on a two-point conical gradient from the
/// focal point (radius 0) to a circle about `focal + axis`, where
/// `a = |axis|² − radius²` carries the radius.
///
/// The circle at `t` is centred at `focal + t·axis` with radius `t·radius`,
/// and the point lies on it where `|p − t·axis|² = (t·radius)²` — a quadratic
/// `a·t² − 2b·t + c = 0`. Of its roots the larger one with a non-negative
/// radius wins, which is the Canvas 2D and SVG 2 rule: later circles paint
/// over earlier ones. With the focal point inside the circle `a < 0` and there
/// is always exactly one; with it outside, the gradient is a cone and points
/// beyond it get none.
#[inline]
fn conical_t(px: f64, py: f64, axis: (f64, f64), a: f64) -> Option<f64> {
    let b = px * axis.0 + py * axis.1;
    let c = px * px + py * py;
    if a == 0.0 {
        // The focal point is on the circle: the quadratic is linear.
        if b > 0.0 {
            return Some(c / (2.0 * b));
        }
        return if c == 0.0 { Some(0.0) } else { None };
    }
    let discriminant = b * b - a * c;
    if discriminant < 0.0 {
        return None;
    }
    let root = sqrt(discriminant);
    let (t0, t1) = ((b + root) / a, (b - root) / a);
    let (high, low) = if t0 > t1 { (t0, t1) } else { (t1, t0) };
    // The radius is positive (`Shape::Last` takes the rest), so a circle has a
    // non-negative radius exactly when its `t` is non-negative.
    if high >= 0.0 {
        Some(high)
    } else if low >= 0.0 {
        Some(low)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extend_modes_fold_t_into_the_unit_interval() {
        let cases = [
            (-0.25, [0.0, 0.75, 0.25]),
            (0.25, [0.25, 0.25, 0.25]),
            (1.25, [1.0, 0.25, 0.75]),
            (2.25, [1.0, 0.25, 0.25]),
            (-1.75, [0.0, 0.25, 0.25]),
        ];
        for (t, [pad, repeat, reflect]) in cases {
            assert_eq!(extend(t, Extend::Pad), Some(pad), "pad {t}");
            assert!(
                (extend(t, Extend::Repeat).unwrap() - repeat).abs() < 1e-12,
                "repeat {t}"
            );
            assert!(
                (extend(t, Extend::Reflect).unwrap() - reflect).abs() < 1e-12,
                "reflect {t}"
            );
        }
        assert_eq!(extend(f64::NAN, Extend::Pad), None);
        assert_eq!(extend(f64::INFINITY, Extend::Repeat), None);
    }

    #[test]
    fn a_centred_radial_is_distance_over_radius() {
        let a = -100.0; // axis zero, radius ten
        for (x, y) in [(3.0, 4.0), (0.0, 10.0), (-6.0, 8.0), (0.0, 0.0)] {
            let t = conical_t(x, y, (0.0, 0.0), a).unwrap();
            assert!((t - (x * x + y * y).sqrt() / 10.0).abs() < 1e-12);
        }
    }

    #[test]
    fn a_focal_radial_reaches_one_on_the_circle_and_zero_at_the_focus() {
        // Circle of radius 10 about (4, 0) relative to the focus.
        let axis = (4.0, 0.0);
        let a = 16.0 - 100.0;
        assert_eq!(conical_t(0.0, 0.0, axis, a), Some(0.0));
        for angle in 0..16 {
            let theta = angle as f64 * core::f64::consts::TAU / 16.0;
            let (x, y) = (4.0 + 10.0 * theta.cos(), 10.0 * theta.sin());
            let t = conical_t(x, y, axis, a).unwrap();
            assert!((t - 1.0).abs() < 1e-12, "t = {t} on the circle at {theta}");
        }
    }

    #[test]
    fn a_focus_outside_the_circle_paints_only_its_cone() {
        // Circle of radius 2 about (10, 0): the cone from the origin has a
        // half-angle of asin(0.2), so straight up is outside it.
        let axis = (10.0, 0.0);
        let a = 100.0 - 4.0;
        assert_eq!(conical_t(0.0, 5.0, axis, a), None);
        assert!(conical_t(10.0, 0.0, axis, a).is_some());
    }

    #[test]
    fn offsets_are_clamped_and_never_run_backwards() {
        let black = Color::from_srgb8(0, 0, 0, 255);
        let mut out = Vec::new();
        GradientStop::prepare_into(
            [
                (-0.5, black),
                (0.6, black),
                (0.3, black),
                (f32::NAN, black),
                (1.5, black),
            ]
            .into_iter(),
            &mut out,
        );
        let offsets: Vec<f64> = out.iter().map(|s| s.offset).collect();
        let expected = [
            0.0,
            0.6000000238418579,
            0.6000000238418579,
            0.6000000238418579,
            1.0,
        ];
        assert_eq!(offsets, expected);
    }
}
