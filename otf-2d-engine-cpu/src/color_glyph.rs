//! Colour glyphs (T4.4, D-95): a `COLR` paint graph painted into RGBA.
//!
//! otf-fonts walks a glyph's paint graph ([`Instance::paint_color`]); this
//! module is the painter it reports to. It paints into a small float canvas
//! of its own — one per glyph, kept across glyphs and frames — and the result
//! is kept in the colour glyph cache and drawn like an image. Nothing here is
//! part of the scene: `COLRv1` needs sweep gradients, two-circle radial
//! gradients and 28 composite modes, and the scene has none of them yet.
//!
//! Colour follows the engine's conventions, so a colour glyph's layer looks
//! as the same shape drawn as a path would. It composites in the scene's
//! blend space (D-100): linear light, or gamma-encoded sRGB as browsers
//! composite a colour glyph's layers.
//!
//! - **Pixels** are premultiplied `f32`, in the blend space.
//! - **Gradients** interpolate premultiplied sRGB-encoded stops, as the
//!   engine's gradients do (D-71), decoded to linear light in a linear-light
//!   scene.
//! - **Fills** composite source-over in the blend space, under the coverage
//!   of the clips in force, rasterized by the same stages 3–5 as a path.
//! - **Layers** composite with the W3C Compositing and Blending formulas, in
//!   the blend space, restricted to the clip in force when the layer began.

use alloc::vec::Vec;

use otf_2d_engine_color::{BlendSpace, linear_to_srgb8, srgb_to_linear};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_raster::otf_fonts_core::{
    Brush, ColorPainter, ColorStop, CompositeMode, Extend, FOREGROUND_COLOR, GlyphId,
    Rect as FontRect, Rgba, Transform,
};
use otf_2d_engine_raster::{
    GlyphOutlines, OutlineSink, RawPath, SurfaceSize, TileGeometry, clip_segments,
};
use otf_2d_engine_scene::FillRule;

use crate::text::Raster;

/// A colour glyph's canvas and the stacks its walk keeps, reused across
/// glyphs so painting allocates nothing once they have grown.
#[derive(Debug, Default)]
pub(crate) struct ColorCanvas {
    width: u32,
    height: u32,
    /// The layer stack: `layers[0]` is the glyph, `layers[depth]` the one
    /// being painted. Buffers past `depth` are spare.
    layers: Vec<Vec<[f32; 4]>>,
    depth: usize,
    /// Each open layer's mode, and the clip depth it began under.
    modes: Vec<(CompositeMode, usize)>,
    /// The clip stack: `clips[i - 1]` is the coverage of the first `i` clips
    /// intersected. Buffers past `clip_depth` are spare.
    clips: Vec<Vec<u8>>,
    /// Per clip, the rectangle its axis-aligned clip boxes leave, in canvas
    /// pixels, and whether that rectangle alone is the clip (no glyph clip
    /// or rotated box in force). Clip boxes cut outlines geometrically, so a
    /// glyph's edge and its box's edge in one pixel do not multiply.
    rects: Vec<(Rect, bool)>,
    clip_depth: usize,
    /// Font units, y up, to canvas pixels.
    transforms: Vec<Affine>,
    /// Gradient stops prepared for one fill: offset, and premultiplied
    /// sRGB-encoded colour.
    stops: Vec<(f32, [f32; 4])>,
    /// An outline in design units, and its coverage.
    path: RawPath,
    coverage: Vec<u8>,
    /// The bounds walk's stacks.
    bound_transforms: Vec<Affine>,
    bound_clips: Vec<Option<Rect>>,
}

/// Palette colours: the font's palette 0 and the text colour.
#[derive(Clone, Copy)]
pub(crate) struct Colors<'a> {
    pub palette: &'a [Rgba],
    /// What [`FOREGROUND_COLOR`] means: the run's colour, opaque.
    pub foreground: Rgba,
    /// Where the glyph's layers composite: the scene's blend space.
    pub space: BlendSpace,
}

impl Colors<'_> {
    /// Entry `index` faded by `alpha`, straight sRGB-encoded in `0..=1`.
    /// An index past the palette is transparent black, as browsers draw it.
    fn get(&self, index: u16, alpha: f32) -> [f32; 4] {
        let entry = if index == FOREGROUND_COLOR {
            self.foreground
        } else {
            match self.palette.get(usize::from(index)) {
                Some(entry) => *entry,
                None => return [0.0; 4],
            }
        };
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        [
            f32::from(entry.r) / 255.0,
            f32::from(entry.g) / 255.0,
            f32::from(entry.b) / 255.0,
            f32::from(entry.a) / 255.0 * alpha,
        ]
    }
}

impl ColorCanvas {
    pub(crate) fn memory_usage(&self) -> usize {
        self.layers.iter().map(|l| l.capacity() * 16).sum::<usize>()
            + self.clips.iter().map(Vec::capacity).sum::<usize>()
            + self.rects.capacity() * 40
            + self.coverage.capacity()
            + self.stops.capacity() * 20
            + self.transforms.capacity() * 48
    }

    /// Starts a `width × height` glyph, `base` mapping font units to its
    /// pixels.
    fn begin(&mut self, width: u32, height: u32, base: Affine) {
        self.width = width;
        self.height = height;
        self.depth = 0;
        self.clip_depth = 0;
        self.modes.clear();
        self.transforms.clear();
        self.transforms.push(base);
        self.open_layer();
    }

    fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// Makes `layers[depth]` a cleared buffer of the canvas's size.
    fn open_layer(&mut self) {
        let pixels = self.pixels();
        if self.layers.len() <= self.depth {
            self.layers.push(Vec::new());
        }
        let layer = &mut self.layers[self.depth];
        layer.clear();
        layer.resize(pixels, [0.0; 4]);
    }

    /// The rectangle clip in force, and whether it is the whole clip.
    fn rect(&self) -> (Rect, bool) {
        match self.clip_depth.checked_sub(1) {
            Some(i) => self.rects[i],
            None => (
                Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height)),
                true,
            ),
        }
    }

    /// Pushes the coverage now in `self.coverage`, rasterized inside the
    /// rectangle in force, as a clip with rectangle `rect`. Unless
    /// `rect_only`, or the clip in force is its rectangle alone, it is
    /// intersected with the clip in force by multiplying coverage.
    fn push_coverage(&mut self, rect: Rect, rect_only: bool) {
        let pixels = self.pixels();
        let (_, parent_rect_only) = self.rect();
        if self.clips.len() <= self.clip_depth {
            self.clips.push(Vec::new());
            self.rects.push((rect, rect_only));
        }
        self.rects[self.clip_depth] = (rect, rect_only);
        let (below, above) = self.clips.split_at_mut(self.clip_depth);
        let clip = &mut above[0];
        clip.clear();
        clip.extend_from_slice(&self.coverage[..pixels]);
        if !parent_rect_only && let Some(parent) = self.clip_depth.checked_sub(1).map(|i| &below[i])
        {
            for (c, p) in clip.iter_mut().zip(parent) {
                *c = ((u32::from(*c) * u32::from(*p) + 127) / 255) as u8;
            }
        }
        self.clip_depth += 1;
    }

    /// The glyph, encoded into `out` as the engine's premultiplied 8-bit
    /// RGBA in `space`: in linear light each colour byte the sRGB encoding
    /// of its linear premultiplied value (D-85); in sRGB the encoded value
    /// premultiplied (D-100). Alpha is linear in both.
    fn encode(&self, out: &mut Vec<u8>, space: BlendSpace) {
        out.clear();
        out.reserve(self.pixels() * 4);
        let encode: fn(f32) -> u8 = match space {
            BlendSpace::LinearLight => linear_to_srgb8,
            BlendSpace::Srgb => |v| (v * 255.0 + 0.5) as u8,
        };
        for &[r, g, b, a] in &self.layers[0] {
            let a = clamp01(a);
            let channel = |v: f32| encode(clamp01(v).min(a));
            out.extend_from_slice(&[channel(r), channel(g), channel(b), (a * 255.0 + 0.5) as u8]);
        }
    }
}

fn clamp01(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

fn affine(t: Transform) -> Affine {
    Affine::new([
        f64::from(t.xx),
        f64::from(t.yx),
        f64::from(t.xy),
        f64::from(t.yy),
        f64::from(t.dx),
        f64::from(t.dy),
    ])
}

fn point(p: otf_2d_engine_raster::otf_fonts_core::Point) -> Point {
    Point::new(f64::from(p.x), f64::from(p.y))
}

/// Rasterizes `path` (design units) under `transform` into `out`, the
/// coverage of a `width × height` canvas cut to `inside`, by the stages 3–5
/// a fill uses.
#[allow(clippy::too_many_arguments)]
fn rasterize(
    path: &RawPath,
    transform: Affine,
    width: u32,
    height: u32,
    inside: Rect,
    tolerance: f64,
    tile: TileGeometry,
    raster: &mut Raster<'_>,
    out: &mut Vec<u8>,
) {
    out.clear();
    out.resize(width as usize * height as usize, 0);
    let inside = inside.intersect(Rect::new(0.0, 0.0, f64::from(width), f64::from(height)));
    if inside.is_empty() {
        return;
    }
    raster.flattener.reset();
    raster
        .flattener
        .add_path(&path.verbs, &path.points, transform, tolerance);
    clip_segments(
        raster.flattener.segments(),
        inside.x0 as f32,
        inside.y0 as f32,
        inside.x1 as f32,
        inside.y1 as f32,
        raster.clipped,
    );
    if raster.clipped.is_empty() {
        return;
    }
    let surface = SurfaceSize::new(width, height);
    let bins = raster.binner.bin(raster.clipped, tile, surface);
    let strips = raster.striper.generate(&bins, FillRule::NonZero);
    strips.write_coverage(0, 0, width, height, out);
}

/// The rectangle `r` as a closed path.
fn rect_path(path: &mut RawPath, r: FontRect) {
    path.clear();
    let (x0, y0, x1, y1) = (
        f64::from(r.x_min),
        f64::from(r.y_min),
        f64::from(r.x_max),
        f64::from(r.y_max),
    );
    path.move_to(Point::new(x0, y0));
    path.line_to(Point::new(x1, y0));
    path.line_to(Point::new(x1, y1));
    path.line_to(Point::new(x0, y1));
    path.close();
}

/// One walk: the canvas, and what painting it needs.
pub(crate) struct Paint<'a, 'r> {
    pub canvas: &'a mut ColorCanvas,
    pub outlines: &'a GlyphOutlines,
    pub raster: &'a mut Raster<'r>,
    pub colors: Colors<'a>,
    pub tolerance: f64,
    pub tile: TileGeometry,
}

impl Paint<'_, '_> {
    fn transform(&self) -> Affine {
        self.canvas
            .transforms
            .last()
            .copied()
            .unwrap_or(Affine::IDENTITY)
    }

    /// Paints `glyph` into a `width × height` canvas, `base` mapping font
    /// units to its pixels, and encodes it into `out`. `false`, with `out`
    /// left empty, when the walk fails: a damaged graph paints nothing.
    pub(crate) fn glyph(
        &mut self,
        glyph: u32,
        width: u32,
        height: u32,
        base: Affine,
        out: &mut Vec<u8>,
    ) -> bool {
        out.clear();
        self.canvas.begin(width, height, base);
        let outlines = self.outlines;
        match outlines.instance().paint_color(GlyphId(glyph), self) {
            Ok(Some(_)) if self.canvas.depth == 0 => {
                self.canvas.encode(out, self.colors.space);
                true
            }
            _ => false,
        }
    }

    /// Fills the clip in force with `color_at`, a premultiplied linear
    /// colour for a pixel centre in font units.
    fn fill_with(&mut self, color_at: impl Fn(Point) -> Option<[f32; 4]>) {
        let Some(inverse) = self.transform().inverse() else {
            return;
        };
        let canvas = &mut *self.canvas;
        let width = canvas.width as usize;
        let clip = canvas
            .clip_depth
            .checked_sub(1)
            .map(|i| core::mem::take(&mut canvas.clips[i]));
        let layer = &mut canvas.layers[canvas.depth];
        for (i, pixel) in layer.iter_mut().enumerate() {
            let k = match &clip {
                Some(clip) => match clip[i] {
                    0 => continue,
                    c => f32::from(c) / 255.0,
                },
                None => 1.0,
            };
            let centre = Point::new((i % width) as f64 + 0.5, (i / width) as f64 + 0.5);
            let Some(src) = color_at(inverse * centre) else {
                continue;
            };
            let keep = 1.0 - src[3] * k;
            for c in 0..4 {
                pixel[c] = src[c] * k + pixel[c] * keep;
            }
        }
        if let (Some(clip), Some(i)) = (clip, canvas.clip_depth.checked_sub(1)) {
            canvas.clips[i] = clip;
        }
    }

    /// Prepares `stops` as premultiplied sRGB-encoded colours.
    fn prepare_stops(&mut self, stops: &[ColorStop]) {
        let colors = self.colors;
        self.canvas.stops.clear();
        let mut floor = 0.0f32;
        for stop in stops {
            let offset = if stop.offset.is_finite() {
                stop.offset.max(floor)
            } else {
                floor
            };
            floor = offset;
            let [r, g, b, a] = colors.get(stop.palette_index, stop.alpha);
            self.canvas.stops.push((offset, [r * a, g * a, b * a, a]));
        }
    }
}

/// `t` folded by `extend`.
fn extend_t(t: f32, extend: Extend) -> f32 {
    match extend {
        Extend::Pad => t,
        Extend::Repeat => t - t.floor(),
        Extend::Reflect => {
            let m = t - 2.0 * (t / 2.0).floor();
            if m > 1.0 { 2.0 - m } else { m }
        }
    }
}

/// The colour at `t` on `stops` (premultiplied sRGB-encoded), in `space`:
/// as it is in sRGB, decoded to premultiplied linear light otherwise;
/// `None` where it is transparent.
fn stop_color(stops: &[(f32, [f32; 4])], t: f32, space: BlendSpace) -> Option<[f32; 4]> {
    let (first, last) = (stops.first()?, stops.last()?);
    let encoded = if t <= first.0 {
        first.1
    } else if t >= last.0 {
        last.1
    } else {
        let i = stops.partition_point(|(offset, _)| *offset <= t);
        let (o0, c0) = stops[i - 1];
        let (o1, c1) = stops[i];
        let span = o1 - o0;
        let f = if span > 0.0 { (t - o0) / span } else { 1.0 };
        core::array::from_fn(|c| c0[c] + (c1[c] - c0[c]) * f)
    };
    let a = encoded[3];
    if a.is_nan() || a <= 0.0 {
        return None;
    }
    if space == BlendSpace::Srgb {
        return Some(encoded);
    }
    Some([
        srgb_to_linear(encoded[0] / a) * a,
        srgb_to_linear(encoded[1] / a) * a,
        srgb_to_linear(encoded[2] / a) * a,
        a,
    ])
}

/// `t` of a two-point conical gradient at `p`: the largest `t` whose circle
/// passes through `p` with a radius of zero or more (the canvas and `COLR`
/// rule), or `None` where no circle does.
fn conical_t(p: Point, c0: Point, r0: f64, c1: Point, r1: f64) -> Option<f64> {
    let (cdx, cdy) = (c1.x - c0.x, c1.y - c0.y);
    let (pdx, pdy) = (p.x - c0.x, p.y - c0.y);
    let dr = r1 - r0;
    let a = cdx * cdx + cdy * cdy - dr * dr;
    let b = pdx * cdx + pdy * cdy + r0 * dr;
    let c = pdx * pdx + pdy * pdy - r0 * r0;
    let radius_ok = |t: f64| r0 + t * dr >= 0.0;
    if a.abs() < 1e-9 {
        if b.abs() < 1e-12 {
            return None;
        }
        let t = c / (2.0 * b);
        return radius_ok(t).then_some(t);
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let (t0, t1) = ((b + root) / a, (b - root) / a);
    let (hi, lo) = if t0 > t1 { (t0, t1) } else { (t1, t0) };
    if radius_ok(hi) {
        Some(hi)
    } else if radius_ok(lo) {
        Some(lo)
    } else {
        None
    }
}

impl ColorPainter for Paint<'_, '_> {
    fn push_transform(&mut self, transform: Transform) {
        let next = affine(transform).then(self.transform());
        self.canvas.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.canvas.transforms.len() > 1 {
            self.canvas.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let transform = self.transform();
        let canvas = &mut *self.canvas;
        canvas.path.clear();
        // A glyph without an outline clips everything away.
        let _ = self
            .outlines
            .outline(glyph.0, Affine::IDENTITY, &mut canvas.path);
        let (rect, _) = canvas.rect();
        rasterize(
            &canvas.path,
            transform,
            canvas.width,
            canvas.height,
            rect,
            self.tolerance,
            self.tile,
            self.raster,
            &mut canvas.coverage,
        );
        canvas.push_coverage(rect, false);
    }

    fn push_clip_box(&mut self, clip_box: FontRect) {
        let transform = self.transform();
        let canvas = &mut *self.canvas;
        let (rect, rect_only) = canvas.rect();
        let [a, b, c, d, _, _] = transform.as_coefficients();
        let box_rect = Rect::new(
            f64::from(clip_box.x_min),
            f64::from(clip_box.y_min),
            f64::from(clip_box.x_max),
            f64::from(clip_box.y_max),
        );
        let (inside, still_rect) = if (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0) {
            // Axis-aligned: a rectangle, cut geometrically from here on.
            let next = transformed(box_rect, transform).intersect(rect);
            let next = if next.is_empty() {
                Rect::new(0.0, 0.0, 0.0, 0.0)
            } else {
                next
            };
            (next, rect_only)
        } else {
            (rect, false)
        };
        rect_path(&mut canvas.path, clip_box);
        rasterize(
            &canvas.path,
            transform,
            canvas.width,
            canvas.height,
            inside,
            self.tolerance,
            self.tile,
            self.raster,
            &mut canvas.coverage,
        );
        canvas.push_coverage(inside, still_rect);
    }

    fn pop_clip(&mut self) {
        self.canvas.clip_depth = self.canvas.clip_depth.saturating_sub(1);
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let space = self.colors.space;
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let [r, g, b, a] = self.colors.get(palette_index, alpha);
                if a.is_nan() || a <= 0.0 {
                    return;
                }
                let color = match self.colors.space {
                    BlendSpace::LinearLight => [
                        srgb_to_linear(r) * a,
                        srgb_to_linear(g) * a,
                        srgb_to_linear(b) * a,
                        a,
                    ],
                    BlendSpace::Srgb => [r * a, g * a, b * a, a],
                };
                self.fill_with(|_| Some(color));
            }
            Brush::LinearGradient {
                p0,
                p1,
                stops,
                extend,
            } => {
                self.prepare_stops(stops);
                let (p0, p1) = (point(p0), point(p1));
                let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
                let length = dx * dx + dy * dy;
                if length.is_nan() || length <= 0.0 {
                    return;
                }
                let prepared = core::mem::take(&mut self.canvas.stops);
                self.fill_with(|p| {
                    let t = ((p.x - p0.x) * dx + (p.y - p0.y) * dy) / length;
                    stop_color(&prepared, extend_t(t as f32, extend), space)
                });
                self.canvas.stops = prepared;
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                stops,
                extend,
            } => {
                self.prepare_stops(stops);
                let (c0, c1) = (point(c0), point(c1));
                let (r0, r1) = (f64::from(r0), f64::from(r1));
                let prepared = core::mem::take(&mut self.canvas.stops);
                self.fill_with(|p| {
                    let t = conical_t(p, c0, r0, c1, r1)?;
                    stop_color(&prepared, extend_t(t as f32, extend), space)
                });
                self.canvas.stops = prepared;
            }
            Brush::SweepGradient {
                center,
                start_angle,
                end_angle,
                stops,
                extend,
            } => {
                self.prepare_stops(stops);
                let center = point(center);
                let span = end_angle - start_angle;
                if span.is_nan() || span == 0.0 {
                    return;
                }
                let prepared = core::mem::take(&mut self.canvas.stops);
                self.fill_with(|p| {
                    // Counter-clockwise from +x with y up: the font's own
                    // orientation, since `p` is in font units.
                    let mut angle = (p.y - center.y).atan2(p.x - center.x).to_degrees() as f32;
                    if angle < 0.0 {
                        angle += 360.0;
                    }
                    let t = (angle - start_angle) / span;
                    stop_color(&prepared, extend_t(t, extend), space)
                });
                self.canvas.stops = prepared;
            }
        }
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        let canvas = &mut *self.canvas;
        canvas.modes.push((mode, canvas.clip_depth));
        canvas.depth += 1;
        canvas.open_layer();
    }

    fn pop_layer(&mut self) {
        let canvas = &mut *self.canvas;
        let Some((mode, clip_depth)) = canvas.modes.pop() else {
            return;
        };
        let (below, above) = canvas.layers.split_at_mut(canvas.depth);
        let (src, dst) = (&above[0], &mut below[canvas.depth - 1]);
        let clip = clip_depth.checked_sub(1).map(|i| &canvas.clips[i]);
        for (i, (s, d)) in src.iter().zip(dst.iter_mut()).enumerate() {
            let merged = composite(mode, *s, *d);
            match clip {
                None => *d = merged,
                Some(clip) => {
                    let k = f32::from(clip[i]) / 255.0;
                    for c in 0..4 {
                        d[c] += (merged[c] - d[c]) * k;
                    }
                }
            }
        }
        canvas.depth -= 1;
    }
}

/// Where a colour glyph paints, in canvas pixels, and whether it uses the
/// text colour: found by walking the graph once without painting.
pub(crate) struct Bounds<'a> {
    pub outlines: &'a GlyphOutlines,
    pub path: &'a mut RawPath,
    transforms: &'a mut Vec<Affine>,
    clips: &'a mut Vec<Option<Rect>>,
    /// What everything outside every clip may reach: the em square.
    pub unclipped: Rect,
    pub painted: Option<Rect>,
    /// Some brush names [`FOREGROUND_COLOR`].
    pub uses_foreground: bool,
}

impl<'a> Bounds<'a> {
    /// A walk with stacks borrowed from `canvas`, so it allocates nothing
    /// once they have grown.
    pub(crate) fn new(
        outlines: &'a GlyphOutlines,
        path: &'a mut RawPath,
        canvas: &'a mut ColorCanvas,
        base: Affine,
        unclipped: Rect,
    ) -> Self {
        canvas.bound_transforms.clear();
        canvas.bound_transforms.push(base);
        canvas.bound_clips.clear();
        Bounds {
            outlines,
            path,
            transforms: &mut canvas.bound_transforms,
            clips: &mut canvas.bound_clips,
            unclipped,
            painted: None,
            uses_foreground: false,
        }
    }

    fn transform(&self) -> Affine {
        self.transforms.last().copied().unwrap_or(Affine::IDENTITY)
    }

    fn push_bounds(&mut self, bounds: Option<Rect>) {
        let parent = self.clips.last().copied().flatten();
        let next = match (bounds, parent, self.clips.is_empty()) {
            (None, _, _) => Some(Rect::new(0.0, 0.0, 0.0, 0.0)),
            (Some(b), None, true) => Some(b),
            (Some(b), Some(p), _) => Some(b.intersect(p)),
            (Some(_), None, false) => Some(Rect::new(0.0, 0.0, 0.0, 0.0)),
        };
        self.clips.push(next);
    }
}

/// `r`'s corners under `t`, bounded.
pub(crate) fn transformed(r: Rect, t: Affine) -> Rect {
    let corners = [
        t * Point::new(r.x0, r.y0),
        t * Point::new(r.x1, r.y0),
        t * Point::new(r.x0, r.y1),
        t * Point::new(r.x1, r.y1),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in corners {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    Rect::new(x0, y0, x1, y1)
}

impl ColorPainter for Bounds<'_> {
    fn push_transform(&mut self, transform: Transform) {
        let next = affine(transform).then(self.transform());
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.path.clear();
        let transform = self.transform();
        let bounds = match self.outlines.outline(glyph.0, transform, self.path) {
            Ok(true) => self.path.control_bounds(),
            _ => None,
        };
        self.push_bounds(bounds);
    }

    fn push_clip_box(&mut self, clip_box: FontRect) {
        let r = Rect::new(
            f64::from(clip_box.x_min),
            f64::from(clip_box.y_min),
            f64::from(clip_box.x_max),
            f64::from(clip_box.y_max),
        );
        let bounds = transformed(r, self.transform());
        self.push_bounds(Some(bounds));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let stops = match brush {
            Brush::Solid { palette_index, .. } => {
                self.uses_foreground |= palette_index == FOREGROUND_COLOR;
                &[][..]
            }
            Brush::LinearGradient { stops, .. }
            | Brush::RadialGradient { stops, .. }
            | Brush::SweepGradient { stops, .. } => stops,
        };
        self.uses_foreground |= stops.iter().any(|s| s.palette_index == FOREGROUND_COLOR);
        let area = match self.clips.last() {
            Some(Some(clip)) => *clip,
            Some(None) => return,
            None => self.unclipped,
        };
        if area.is_empty() {
            return;
        }
        self.painted = Some(match self.painted {
            Some(p) => p.union(area),
            None => area,
        });
    }

    fn push_layer(&mut self, _: CompositeMode) {}

    fn pop_layer(&mut self) {}
}

/// Merges premultiplied `src` over `dst` with `mode`: the W3C Compositing
/// and Blending Level 1 formulas, in whatever space the colours are in.
pub(crate) fn composite(mode: CompositeMode, src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    use CompositeMode as M;
    let (sa, da) = (src[3], dst[3]);
    // Porter-Duff: co = cs·Fa + cb·Fb.
    let porter_duff =
        |fa: f32, fb: f32| -> [f32; 4] { core::array::from_fn(|c| src[c] * fa + dst[c] * fb) };
    match mode {
        M::Clear => [0.0; 4],
        M::Src => src,
        M::Dest => dst,
        M::SrcOver => porter_duff(1.0, 1.0 - sa),
        M::DestOver => porter_duff(1.0 - da, 1.0),
        M::SrcIn => porter_duff(da, 0.0),
        M::DestIn => porter_duff(0.0, sa),
        M::SrcOut => porter_duff(1.0 - da, 0.0),
        M::DestOut => porter_duff(0.0, 1.0 - sa),
        M::SrcAtop => porter_duff(da, 1.0 - sa),
        M::DestAtop => porter_duff(1.0 - da, sa),
        M::Xor => porter_duff(1.0 - da, 1.0 - sa),
        M::Plus => core::array::from_fn(|c| (src[c] + dst[c]).min(1.0)),
        _ => {
            // Blends: co = cs·(1 − ab) + cb·(1 − as) + as·ab·B(Cb, Cs), with
            // Cs and Cb the unpremultiplied colours.
            let unpremul = |p: [f32; 4]| -> [f32; 3] {
                if p[3] > 0.0 {
                    [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
                } else {
                    [0.0; 3]
                }
            };
            let (cs, cb) = (unpremul(src), unpremul(dst));
            let blended = blend(mode, cb, cs);
            let mut out = [0.0; 4];
            for c in 0..3 {
                out[c] = src[c] * (1.0 - da) + dst[c] * (1.0 - sa) + sa * da * blended[c];
            }
            out[3] = sa + da - sa * da;
            out
        }
    }
}

/// `B(Cb, Cs)` for the separable and non-separable blend modes.
fn blend(mode: CompositeMode, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
    use CompositeMode as M;
    let separable =
        |f: fn(f32, f32) -> f32| -> [f32; 3] { core::array::from_fn(|c| f(cb[c], cs[c])) };
    fn multiply(b: f32, s: f32) -> f32 {
        b * s
    }
    fn screen(b: f32, s: f32) -> f32 {
        b + s - b * s
    }
    fn hard_light(b: f32, s: f32) -> f32 {
        if s <= 0.5 {
            multiply(b, 2.0 * s)
        } else {
            screen(b, 2.0 * s - 1.0)
        }
    }
    match mode {
        M::Multiply => separable(multiply),
        M::Screen => separable(screen),
        M::Overlay => separable(|b, s| hard_light(s, b)),
        M::Darken => separable(f32::min),
        M::Lighten => separable(f32::max),
        M::ColorDodge => separable(|b, s| {
            if b == 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }),
        M::ColorBurn => separable(|b, s| {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }),
        M::HardLight => separable(hard_light),
        M::SoftLight => separable(|b, s| {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }),
        M::Difference => separable(|b, s| (b - s).abs()),
        M::Exclusion => separable(|b, s| b + s - 2.0 * b * s),
        M::HslHue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        M::HslSaturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        M::HslColor => set_lum(cs, lum(cb)),
        M::HslLuminosity => set_lum(cb, lum(cs)),
        // Porter-Duff modes never reach here.
        _ => cs,
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        for v in &mut out {
            *v = l + (*v - l) * l / (l - n);
        }
    }
    if x > 1.0 {
        for v in &mut out {
            *v = l + (*v - l) * (1.0 - l) / (x - l);
        }
    }
    out
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    // The spec's Cmax, Cmid, Cmin by index.
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let [min, mid, max] = order;
    let mut out = [0.0; 3];
    if c[max] > c[min] {
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [CompositeMode; 28] = {
        use CompositeMode as M;
        [
            M::Clear,
            M::Src,
            M::Dest,
            M::SrcOver,
            M::DestOver,
            M::SrcIn,
            M::DestIn,
            M::SrcOut,
            M::DestOut,
            M::SrcAtop,
            M::DestAtop,
            M::Xor,
            M::Plus,
            M::Screen,
            M::Overlay,
            M::Darken,
            M::Lighten,
            M::ColorDodge,
            M::ColorBurn,
            M::HardLight,
            M::SoftLight,
            M::Difference,
            M::Exclusion,
            M::Multiply,
            M::HslHue,
            M::HslSaturation,
            M::HslColor,
            M::HslLuminosity,
        ]
    };

    /// Premultiplied test pixels: source 0.8·(0.9, 0.3, 0.5), backdrop
    /// 0.6·(0.2, 0.7, 0.4).
    const SRC: [f32; 4] = [0.72, 0.24, 0.40, 0.8];
    const DST: [f32; 4] = [0.12, 0.42, 0.24, 0.6];

    /// Each mode on the test pixels, computed independently from the W3C
    /// Compositing and Blending Level 1 formulas (in Python, f64), in the
    /// order of `ALL`.
    const EXPECTED: [[f64; 4]; 28] = [
        [0.000000, 0.000000, 0.000000, 0.000000],
        [0.720000, 0.240000, 0.400000, 0.800000],
        [0.120000, 0.420000, 0.240000, 0.600000],
        [0.744000, 0.324000, 0.448000, 0.920000],
        [0.408000, 0.516000, 0.400000, 0.920000],
        [0.432000, 0.144000, 0.240000, 0.480000],
        [0.096000, 0.336000, 0.192000, 0.480000],
        [0.288000, 0.096000, 0.160000, 0.320000],
        [0.024000, 0.084000, 0.048000, 0.120000],
        [0.456000, 0.228000, 0.288000, 0.600000],
        [0.384000, 0.432000, 0.352000, 0.800000],
        [0.312000, 0.180000, 0.208000, 0.440000],
        [0.840000, 0.660000, 0.640000, 1.000000],
        [0.753600, 0.559200, 0.544000, 0.920000],
        [0.484800, 0.458400, 0.400000, 0.920000],
        [0.408000, 0.324000, 0.400000, 0.920000],
        [0.744000, 0.516000, 0.448000, 0.920000],
        [0.792000, 0.660000, 0.592000, 0.920000],
        [0.365333, 0.180000, 0.208000, 0.920000],
        [0.715200, 0.381600, 0.400000, 0.920000],
        [0.503232, 0.475680, 0.400000, 0.920000],
        [0.648000, 0.372000, 0.256000, 0.920000],
        [0.667200, 0.458400, 0.448000, 0.920000],
        [0.398400, 0.280800, 0.304000, 0.920000],
        [0.719360, 0.347360, 0.455360, 0.920000],
        [0.377568, 0.533568, 0.388768, 0.920000],
        [0.751200, 0.331200, 0.455200, 0.920000],
        [0.400800, 0.508800, 0.392800, 0.920000],
    ];

    #[test]
    fn every_composite_mode_follows_the_w3c_formulas() {
        for (mode, expected) in ALL.iter().zip(EXPECTED) {
            let got = composite(*mode, SRC, DST);
            for c in 0..4 {
                assert!(
                    (f64::from(got[c]) - expected[c]).abs() < 1e-5,
                    "{mode:?} channel {c}: {} against {}",
                    got[c],
                    expected[c]
                );
            }
        }
    }

    #[test]
    fn extend_modes_fold_t() {
        assert_eq!(extend_t(1.25, Extend::Pad), 1.25);
        assert!((extend_t(1.25, Extend::Repeat) - 0.25).abs() < 1e-6);
        assert!((extend_t(1.25, Extend::Reflect) - 0.75).abs() < 1e-6);
        assert!((extend_t(-0.25, Extend::Reflect) - 0.25).abs() < 1e-6);
        assert!((extend_t(-0.25, Extend::Repeat) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn two_circle_gradients_find_the_outer_circle() {
        let c = Point::new(0.0, 0.0);
        // Concentric, 0 → 10: t is the distance over 10.
        let t = conical_t(Point::new(5.0, 0.0), c, 0.0, c, 10.0).unwrap();
        assert!((t - 0.5).abs() < 1e-9);
        // From a circle of 2 to one of 10.
        let t = conical_t(Point::new(6.0, 0.0), c, 2.0, c, 10.0).unwrap();
        assert!((t - 0.5).abs() < 1e-9);
        // A cone: nothing outside it.
        let far = conical_t(
            Point::new(0.0, 50.0),
            Point::new(0.0, 0.0),
            1.0,
            Point::new(10.0, 0.0),
            1.0,
        );
        assert!(far.is_none());
    }
}
