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
//! # A run at a time (D-116)
//!
//! The pixels of a row are worked out up to [`RUN`] at a time: the `t` of
//! each, then the colour, where neighbours that fall between the same two
//! stops share the search and the stops' difference, then the bytes. Every
//! pixel still gets exactly the arithmetic [`GradientPaint::levels_at`] does,
//! in the same order, so it holds the same byte. The loops are compiled for
//! the baseline and for AVX2 from one source (see [`super::run`]), so I-5's
//! bit-identity holds by construction.

#![allow(
    unsafe_code,
    reason = "calls the AVX2 build of a loop after runtime detection"
)]

use alloc::vec::Vec;

use otf_2d_engine_color::{BlendSpace, Color, ColorSpace, linear_to_srgb, srgb_to_linear};
use otf_2d_engine_geom::{Affine, Point};
use otf_2d_engine_scene::Extend;

use super::run::{Levels, Painted, RUN, whole};
use super::tables::byte_level;
use super::{FineTables, LINEAR_SCALE, Simd, scale};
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
    /// `t` follows the angle about `center`, once round clockwise (y down)
    /// from `start_angle` radians past straight up: 0 at `turns.0` of a turn
    /// from there and 1 at `turns.1` (D-118).
    Conic {
        center: Point,
        start_angle: f64,
        turns: (f64, f64),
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
    /// The device point is carried back through `inverse`, and `t` is
    /// `(turn − from)·per` for its [`turn`] past `start`.
    Conic {
        inverse: Affine,
        center: Point,
        /// In turns, within `[0, 1]`.
        start: f64,
        from: f64,
        per: f64,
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
    /// Every stop is opaque, so every pixel painted is.
    opaque: bool,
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
            GradientGeometry::Conic {
                center,
                start_angle,
                turns: (from, to),
            } => {
                let start = start_angle / core::f64::consts::TAU;
                let start = start - floor(start);
                let per = 1.0 / (to - from);
                if per.is_finite() {
                    Shape::Conic {
                        inverse,
                        center,
                        start,
                        from,
                        per,
                    }
                } else if extend == Extend::Pad {
                    // All the stops at one angle: the first colour before
                    // it, the last from it on. As near a step as `t` goes,
                    // begun early enough that the angle itself is past it.
                    Shape::Conic {
                        inverse,
                        center,
                        start,
                        from: from - 1e-9,
                        per: 1e300,
                    }
                } else {
                    Shape::Last
                }
            }
        };
        Some(GradientPaint {
            shape,
            extend,
            stops,
            order: format.channel_order(),
            space: BlendSpace::LinearLight,
            opaque: stops.iter().all(|stop| stop.color[3] == 1.0),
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
            Shape::Conic {
                inverse,
                center,
                start,
                from,
                per,
            } => {
                let p = inverse * Point::new(px, py);
                Some((turn(p.x - center.x, p.y - center.y, start) - from) * per)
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

    /// The paint over a run of pixels from `(x, y)`, for the `u8` pipeline:
    /// [`GradientPaint::levels_at`] for each of them. Where the whole run is
    /// `full`y covered and opaque, the bytes go straight into `pixels`.
    #[inline]
    pub(super) fn run(
        &self,
        at: (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        tables: &FineTables,
        simd: Simd,
    ) -> Painted {
        // One colour along the row: the last stop's everywhere, or a gradient
        // that runs straight down.
        if matches!(self.shape, Shape::Last | Shape::Linear { tx: 0.0, .. }) {
            let Some(color) = self.levels_at(at.0, at.1, tables) else {
                return Painted::Nothing;
            };
            if full && color[3] == LINEAR_SCALE {
                let [c0, c1, c2, _] = color.map(|level| tables.encode(level));
                pixels.fill([c0, c1, c2, 255]);
                return Painted::Stored;
            }
            levels.fill(pixels.len(), color);
            return Painted::Levels;
        }
        #[cfg(target_arch = "x86_64")]
        if simd == Simd::Avx2 {
            // SAFETY: `resolve` only yields `Avx2` when the CPU reports it.
            return unsafe { self.run_avx2(at, pixels, full, levels, tables) };
        }
        let _ = simd;
        self.run_body(at, pixels, full, levels, tables)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn run_avx2(
        &self,
        at: (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        tables: &FineTables,
    ) -> Painted {
        self.run_body(at, pixels, full, levels, tables)
    }

    #[inline(always)]
    fn run_body(
        &self,
        at: (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        tables: &FineTables,
    ) -> Painted {
        // A whole run, which most are, gets loops of a length known when they
        // are compiled.
        debug_assert!(pixels.len() <= RUN);
        match pixels.first_chunk_mut::<RUN>() {
            Some(pixels) => self.run_of(at, pixels, full, levels, tables),
            None => self.run_of(at, pixels, full, levels, tables),
        }
    }

    #[inline(always)]
    fn run_of(
        &self,
        (x, y): (u32, u32),
        pixels: &mut [[u8; 4]],
        full: bool,
        levels: &mut Levels,
        tables: &FineTables,
    ) -> Painted {
        let len = pixels.len();
        let mut ts = [0.0f64; RUN];
        let ts = &mut ts[..len];
        self.parameters(x, y, ts);
        let painted = ts
            .iter()
            .fold(0usize, |sum, t| sum.wrapping_add(usize::from(!t.is_nan())));
        if painted == 0 {
            return Painted::Nothing;
        }
        // With alpha one everywhere, nothing asks for it.
        let opaque = self.opaque && painted == len;
        let mut colors = [[0.0f32; RUN]; 4];
        self.colors(ts, if opaque { 3 } else { 4 }, &mut colors);
        let [r, g, b, a] = &colors;
        let (r, g, b, a) = (&r[..len], &g[..len], &b[..len], &a[..len]);
        let byte = |v: f32| whole(v.clamp(0.0, 1.0) * 255.0 + 0.5);

        let [red, green, blue] = self.order;
        if opaque {
            // Nothing is divided by alpha, and a byte is its own round trip
            // through the levels.
            if full {
                let shift = self.order.map(|slot| slot as u32 * 8);
                for (i, pixel) in pixels[..len].iter_mut().enumerate() {
                    let color = byte(r[i]).wrapping_shl(shift[0])
                        | byte(g[i]).wrapping_shl(shift[1])
                        | byte(b[i]).wrapping_shl(shift[2])
                        | 0xff00_0000;
                    *pixel = color.to_le_bytes();
                }
                return Painted::Stored;
            }
            for (slot, channel) in [(red, r), (green, g), (blue, b)] {
                for (level, &v) in levels.0[slot][..len].iter_mut().zip(channel) {
                    *level = byte(v);
                }
                decode(&mut levels.0[slot][..len], tables);
            }
            levels.0[3][..len].fill(LINEAR_SCALE);
            return Painted::Levels;
        }

        let mut alpha = [0u32; RUN];
        let alpha = &mut alpha[..len];
        for (level, &a) in alpha.iter_mut().zip(a) {
            // `quantize`, for an alpha between 0 and 1.
            *level = whole(a * LINEAR_SCALE as f32 + 0.5);
        }
        for (slot, channel) in [(red, r), (green, g), (blue, b)] {
            let out = &mut levels.0[slot][..len];
            for i in 0..len {
                // Divide alpha back out, as `levels_at` does. Where it is
                // zero this is NaN or worse, and scaled to nothing below.
                out[i] = byte(channel[i] / a[i]);
            }
            decode(out, tables);
            for (level, &alpha) in out.iter_mut().zip(&*alpha) {
                *level = scale(*level, alpha);
            }
        }
        levels.0[3][..len].copy_from_slice(alpha);
        Painted::Levels
    }

    /// The gradient parameter at each pixel of a run, after the extend mode:
    /// in `[0, 1]`, or NaN where the gradient does not paint.
    #[inline(always)]
    fn parameters(&self, x: u32, y: u32, ts: &mut [f64]) {
        let py = y as f64 + 0.5;
        // Pixel `i`'s centre: whole numbers this small add exactly.
        let left = f64::from(x);
        let centre = |i: usize| left + f64::from(i as i32) + 0.5;
        match self.shape {
            Shape::Last => ts.fill(1.0),
            Shape::Linear { tx, ty, t0 } => {
                let down = ty * py;
                for (i, t) in ts.iter_mut().enumerate() {
                    let px = centre(i);
                    *t = tx * px + down + t0;
                }
            }
            // The focal point is on the circle, or outside it: which of the
            // two circles through a point is the one is settled per pixel.
            Shape::Radial { a, .. } if a >= 0.0 => {
                for (i, t) in ts.iter_mut().enumerate() {
                    *t = self.t_at(x + i as u32, y).unwrap_or(f64::NAN);
                }
            }
            Shape::Radial {
                inverse,
                focal,
                axis,
                a,
            } => {
                // `conical_t` where it has exactly one answer: the point is
                // on one circle with a radius, and it is this root's.
                let [ia, ib, ic, id, ie, iff] = inverse.as_coefficients();
                let (across, down) = (ic * py, id * py);
                for (i, t) in ts.iter_mut().enumerate() {
                    let px = centre(i);
                    let dx = ia * px + across + ie - focal.x;
                    let dy = ib * px + down + iff - focal.y;
                    let b = dx * axis.0 + dy * axis.1;
                    let c = dx * dx + dy * dy;
                    *t = (b - sqrt(b * b - a * c)) / a;
                }
                // Rounding at the focal point itself, or a point too far to
                // square: decided as a single pixel is.
                if !ts.iter().fold(true, |all, &t| all & (t >= 0.0)) {
                    for (i, t) in ts.iter_mut().enumerate() {
                        *t = self.t_at(x + i as u32, y).unwrap_or(f64::NAN);
                    }
                }
            }
            Shape::Conic {
                inverse,
                center,
                start,
                from,
                per,
            } => {
                let [ia, ib, ic, id, ie, iff] = inverse.as_coefficients();
                let (across, down) = (ic * py, id * py);
                for (i, t) in ts.iter_mut().enumerate() {
                    let px = centre(i);
                    let dx = ia * px + across + ie - center.x;
                    let dy = ib * px + down + iff - center.y;
                    *t = (turn(dx, dy, start) - from) * per;
                }
            }
        }
        // `extend`, without its early return: infinity becomes NaN, which the
        // other two make of it by themselves.
        match self.extend {
            Extend::Pad => ts.iter_mut().for_each(|t| {
                *t = if t.abs() < f64::INFINITY {
                    t.clamp(0.0, 1.0)
                } else {
                    f64::NAN
                };
            }),
            Extend::Repeat => ts.iter_mut().for_each(|t| *t -= floor(*t)),
            Extend::Reflect => ts.iter_mut().for_each(|t| {
                let m = *t - 2.0 * floor(0.5 * *t);
                *t = if m > 1.0 { 2.0 - m } else { m };
            }),
        }
    }

    /// The first `channels` of [`GradientPaint::color_at`] for each of `ts`,
    /// which are extended; NaN is left transparent.
    #[inline(always)]
    fn colors(&self, ts: &[f64], channels: usize, colors: &mut [[f32; RUN]; 4]) {
        let stops = self.stops;
        let (first, last) = (stops[0], stops[stops.len() - 1]);
        let mut start = 0;
        while let Some(&t) = ts.get(start) {
            let rest = &ts[start..];
            // Pixels next to each other nearly always lie between the same
            // two stops, so the search is per stretch of them.
            let len = if t.is_nan() {
                stretch(rest, |t| t.is_nan())
            } else if t <= first.offset {
                let len = stretch(rest, |t| t <= first.offset);
                flat(colors, start, len, first.color);
                len
            } else if t >= last.offset {
                let len = stretch(rest, |t| (t >= last.offset) & (t > first.offset));
                flat(colors, start, len, last.color);
                len
            } else {
                // The first stop past `t`, which is strictly between the
                // first and the last.
                let next = stops.partition_point(|stop| stop.offset <= t);
                let (from, to) = (stops[next - 1], stops[next]);
                let len = stretch(rest, |t| {
                    (t > first.offset) & (t >= from.offset) & (t < to.offset)
                });
                // Never zero: a hard stop is stepped over by the search.
                let span = to.offset - from.offset;
                let mut factors = [0.0f32; RUN];
                let factors = &mut factors[..len];
                for (f, &t) in factors.iter_mut().zip(rest) {
                    *f = ((t - from.offset) / span) as f32;
                }
                for (channel, out) in colors.iter_mut().enumerate().take(channels) {
                    let base = from.color[channel];
                    let delta = to.color[channel] - base;
                    for (v, &f) in out[start..start + len].iter_mut().zip(&*factors) {
                        *v = base + delta * f;
                    }
                }
                len
            };
            start += len;
        }
    }
}

/// How many of `ts` from the first on `holds`; the first one does.
#[inline(always)]
fn stretch(ts: &[f64], holds: impl Fn(f64) -> bool) -> usize {
    let mut len = 0;
    for block in ts.chunks(8) {
        if block.iter().fold(true, |all, &t| all & holds(t)) {
            len += block.len();
        } else {
            len += block.iter().take_while(|&&t| holds(t)).count();
            break;
        }
    }
    // One at least, so a caller always moves on.
    len.max(1)
}

/// Gives `len` pixels from `start` one colour.
#[inline(always)]
fn flat(colors: &mut [[f32; RUN]; 4], start: usize, len: usize, color: [f32; 4]) {
    for (out, v) in colors.iter_mut().zip(color) {
        out[start..start + len].fill(v);
    }
}

/// Bytes to levels.
#[inline(always)]
fn decode(bytes: &mut [u32], tables: &FineTables) {
    match tables.space() {
        BlendSpace::Srgb => bytes.iter_mut().for_each(|v| *v = byte_level(*v)),
        BlendSpace::LinearLight => bytes.iter_mut().for_each(|v| *v = tables.decode(*v as u8)),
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

/// `atan(m) / (m·2π)` for `m` in `[0, 1]`, in powers of `m²`: fitted at
/// Chebyshev nodes, off by at most 5·10⁻¹⁰ of a turn, and by nothing at
/// `m = 1`, so a diagonal is an eighth of a turn exactly.
const TURN: [f64; 10] = [
    0.15915494287999252,
    -0.05305155691317066,
    0.031827925333218536,
    -0.022695520481788984,
    0.01739936189629841,
    -0.013289000025022741,
    0.009086085030558381,
    -0.004830649317659669,
    0.001669161222846537,
    -0.0002707496252723183,
];

/// How far the direction `(dx, dy)` lies clockwise (y down) past `start`,
/// which is measured from straight up; both in turns, the result in `[0, 1]`.
/// The centre itself counts as straight up. NaN where the direction cannot be
/// told.
///
/// Plain arithmetic and no branches, so a run of these compiles to vectors
/// and gives what one alone does.
#[inline(always)]
fn turn(dx: f64, dy: f64, start: f64) -> f64 {
    let (ax, ay) = (dx.abs(), dy.abs());
    let steep = ax > ay;
    let (low, high) = if steep { (ay, ax) } else { (ax, ay) };
    // At the centre, 0 over 1.
    let m = low / if high == 0.0 { 1.0 } else { high };
    let square = m * m;
    let [head @ .., last] = &TURN;
    let mut sum = *last;
    for &c in head.iter().rev() {
        sum = sum * square + c;
    }
    let eighth = sum * m;
    let quarter = if steep { 0.25 - eighth } else { eighth };
    let half = if dy > 0.0 { 0.5 - quarter } else { quarter };
    let whole = if dx < 0.0 { 1.0 - half } else { half };
    let past = whole - start;
    past - floor(past)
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
    use alloc::{format, vec};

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
    fn a_turn_is_the_angle_from_straight_up_clockwise() {
        let exact = [
            ((0.0, -3.0), 0.0),
            ((2.0, -2.0), 0.125),
            ((5.0, 0.0), 0.25),
            ((7.0, 7.0), 0.375),
            ((0.0, 1.0), 0.5),
            ((-4.0, 4.0), 0.625),
            ((-1.0, 0.0), 0.75),
            ((-9.0, -9.0), 0.875),
            ((0.0, 0.0), 0.0),
        ];
        for ((dx, dy), expected) in exact {
            assert_eq!(turn(dx, dy, 0.0), expected, "({dx}, {dy})");
        }
        for i in 0..100_000 {
            let angle = core::f64::consts::TAU * f64::from(i) / 100_000.0;
            let found = turn(3.0 * angle.sin(), -3.0 * angle.cos(), 0.0);
            let apart = (found - f64::from(i) / 100_000.0).abs();
            assert!(apart < 5e-10 || apart > 1.0 - 5e-10, "{i}: {found}");
        }
        assert!(turn(f64::INFINITY, f64::INFINITY, 0.0).is_nan());
        assert!(turn(f64::NAN, 1.0, 0.0).is_nan());
    }

    /// Checks every run of every row of a `160 × 9` surface against
    /// [`GradientPaint::levels_at`], pixel by pixel, and returns how many
    /// pixels were painted.
    fn check_runs(paint: &GradientPaint<'_>, what: &str) -> usize {
        let mut painted = 0;
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            let tables = FineTables::for_space(space);
            for simd in [Simd::Scalar, Simd::Avx2] {
                if !simd.is_available() {
                    continue;
                }
                // Whole runs, short ones, and one that starts off a block.
                for (y, len) in (0..9u32).zip([64, 64, 63, 1, 7, 8, 9, 33, 64]) {
                    for full in [false, true] {
                        for x in (y..160).step_by(len) {
                            let mut pixels = vec![[9u8; 4]; len];
                            let mut levels = Levels::new();
                            let how =
                                paint.run((x, y), &mut pixels, full, &mut levels, &tables, simd);
                            assert!(full || how != Painted::Stored);
                            for (i, pixel) in pixels.iter().enumerate() {
                                let one = paint.levels_at(x + i as u32, y, &tables);
                                painted += usize::from(one.is_some());
                                let at = format!("{what} {space:?} {simd:?} ({x}, {y}) + {i}");
                                match how {
                                    Painted::Nothing => assert_eq!(one, None, "{at}"),
                                    Painted::Levels => {
                                        let run = levels.0.each_ref().map(|c| c[i]);
                                        assert_eq!(run, one.unwrap_or([0; 4]), "{at}");
                                    }
                                    Painted::Stored => {
                                        let [r, g, b, a] = one.expect("stored, so painted");
                                        assert_eq!(a, LINEAR_SCALE, "{at}");
                                        let rgb = [r, g, b].map(|v| tables.encode(v));
                                        assert_eq!(*pixel, [rgb[0], rgb[1], rgb[2], 255], "{at}");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        painted
    }

    #[test]
    fn a_run_holds_what_each_of_its_pixels_does() {
        let stop = |offset: f32, r, g, b, a| (offset, Color::from_srgb8(r, g, b, a));
        let opaque = [stop(0.0, 255, 0, 0, 255), stop(1.0, 0, 0, 255, 255)];
        // Hard stops at both ends and inside, and a stop faded to nothing.
        let hard = [
            stop(0.0, 9, 8, 7, 255),
            stop(0.0, 200, 10, 90, 128),
            stop(0.4, 0, 0, 0, 0),
            stop(0.4, 0, 255, 0, 255),
            stop(1.0, 30, 60, 90, 1),
            stop(1.0, 255, 255, 255, 255),
        ];
        // More stops than a run has pixels.
        let dense: Vec<_> = (0..200u32)
            .map(|i| {
                stop(
                    i as f32 / 199.0,
                    i as u8,
                    (i * 7) as u8,
                    (i * 31) as u8,
                    255,
                )
            })
            .collect();
        // Ends inside `0..1`, so both flat parts show.
        let inner = [stop(0.3, 1, 2, 3, 200), stop(0.6, 250, 240, 230, 255)];
        let p = Point::new;
        let radial = |center, radius, focal| GradientGeometry::Radial {
            center,
            radius,
            focal,
        };
        // Its centre is a pixel's, which has no direction.
        let conic = |start_angle, turns| GradientGeometry::Conic {
            center: p(80.5, 4.5),
            start_angle,
            turns,
        };
        let geometries = [
            (
                "across",
                GradientGeometry::Linear {
                    start: p(0.0, 0.0),
                    end: p(160.0, 0.0),
                },
            ),
            (
                "down",
                GradientGeometry::Linear {
                    start: p(0.0, 0.0),
                    end: p(0.0, 9.0),
                },
            ),
            (
                "aslant",
                GradientGeometry::Linear {
                    start: p(130.0, 8.0),
                    end: p(20.0, 1.0),
                },
            ),
            (
                "no length",
                GradientGeometry::Linear {
                    start: p(3.0, 3.0),
                    end: p(3.0, 3.0),
                },
            ),
            ("centred", radial(p(80.5, 4.5), 40.0, p(80.5, 4.5))),
            ("focal inside", radial(p(80.0, 4.0), 50.0, p(60.0, 2.0))),
            (
                "focal on the circle",
                radial(p(80.0, 4.0), 50.0, p(30.0, 4.0)),
            ),
            ("focal outside", radial(p(100.0, 4.0), 20.0, p(60.5, 4.5))),
            ("no radius", radial(p(80.0, 4.0), 0.0, p(80.0, 4.0))),
            ("swept", conic(0.0, (0.0, 1.0))),
            ("swept from an angle", conic(-7.5, (0.1, 0.35))),
            ("swept backwards", conic(2.0, (0.8, -0.3))),
            ("swept nowhere", conic(1.0, (0.4, 0.4))),
        ];
        let mut prepared = Vec::new();
        for stops in [&opaque[..], &hard, &dense, &inner, &opaque[..1]] {
            GradientStop::prepare_into(stops.iter().copied(), &mut prepared);
            for (name, geometry) in geometries {
                for extend in [Extend::Pad, Extend::Repeat, Extend::Reflect] {
                    for transform in [Affine::IDENTITY, Affine::rotate(0.3)] {
                        let paint = GradientPaint::new(
                            geometry,
                            extend,
                            transform,
                            &prepared,
                            PixelFormat::Rgba8Premul,
                        )
                        .expect("a paint");
                        let what = format!("{name}, {} stops, {extend:?}", stops.len());
                        assert!(check_runs(&paint, &what) > 0, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_gradient_too_far_to_measure_paints_nothing_in_a_run_either() {
        let mut stops = Vec::new();
        let colors = [(0.0, Color::BLACK), (1.0, Color::WHITE)];
        GradientStop::prepare_into(colors.into_iter(), &mut stops);
        for geometry in [
            GradientGeometry::Linear {
                start: Point::new(1e308, 0.0),
                end: Point::new(1e308, 1e-3),
            },
            GradientGeometry::Radial {
                center: Point::new(1e200, 0.0),
                radius: 1.0,
                focal: Point::new(1e200, 0.0),
            },
            GradientGeometry::Conic {
                center: Point::new(f64::INFINITY, f64::INFINITY),
                start_angle: 0.0,
                turns: (0.0, 1.0),
            },
        ] {
            for extend in [Extend::Pad, Extend::Repeat, Extend::Reflect] {
                let format = PixelFormat::Rgba8Premul;
                let paint =
                    GradientPaint::new(geometry, extend, Affine::IDENTITY, &stops, format).unwrap();
                check_runs(&paint, "too far");
            }
        }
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
