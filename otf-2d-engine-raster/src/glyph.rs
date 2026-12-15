//! Glyph outlines from fonts the caller lends (T4.1, D-91).
//!
//! A scene names a font only by [`FontRef`]. The caller lends the fonts for
//! one render through a [`FontRegistry`], as [`otf_fonts_core::Font`]s — the
//! same `Font` a shaper from `otf-fonts` reads, so nothing is parsed twice
//! (Doc 02 §6). [`GlyphOutlines`] resolves one font at one point in its
//! variation space and draws glyphs from it into a [`PathBuilder`].

use core::fmt;

use alloc::borrow::Cow;
use alloc::vec::Vec;

use otf_2d_engine_geom::{Affine, PathBuilder, PathVerb, Point, Rect};
use otf_2d_engine_scene::FontRef;
use otf_fonts_core::{
    Collection, Error as FontError, FaceId, Font, GlyphId, Instance, Pen, Variations,
};

/// Where the renderer finds the font behind a [`FontRef`].
///
/// The answer for a handle must not change during a render. A registry that
/// holds its fonts lends them; one that makes them on demand, such as a
/// [`Collection`], hands out a clone, which shares the font's bytes.
pub trait FontRegistry {
    /// The font for `font`, or `None` when the caller has none — which fails
    /// the render.
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>>;
}

/// A slice is a registry indexed by the handle: `FontRef::new(i)` is
/// `fonts[i]`.
impl FontRegistry for [Font] {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.get(font.get()?).map(Cow::Borrowed)
    }
}

impl<const N: usize> FontRegistry for [Font; N] {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.as_slice().font(font)
    }
}

impl FontRegistry for alloc::vec::Vec<Font> {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.as_slice().font(font)
    }
}

/// A font collection is a registry indexed by face: `FontRef::new(i)` is
/// `FaceId(i)`, the face the drawing API matched (Doc 05). Render a scene
/// built from a collection with that same collection: no list of fonts is
/// built in between, so none can be in another order. A face whose source
/// fails to load is a missing font.
impl FontRegistry for Collection {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.font(FaceId(font.get()?)).map(Cow::Owned)
    }
}

/// Why a font cannot be drawn from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlyphError {
    /// The font has no usable `head` table, so its units per em are unknown.
    NoUnitsPerEm,
    /// More variation values than the font has axes (D-90).
    TooManyCoordinates {
        /// Values given.
        given: usize,
        /// Axes the font has; 0 for a static font.
        axes: usize,
    },
    /// A variation value was NaN or infinite.
    InvalidCoordinate {
        /// Its position in the run's values.
        index: usize,
    },
    /// The font's data is damaged; the message says where.
    Malformed(alloc::string::String),
}

impl fmt::Display for GlyphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoUnitsPerEm => f.write_str("font has no usable units per em"),
            Self::TooManyCoordinates { given, axes } => {
                write!(f, "{given} variation values for a font with {axes} axes")
            }
            Self::InvalidCoordinate { index } => {
                write!(f, "variation value {index} is not finite")
            }
            Self::Malformed(message) => write!(f, "damaged font: {message}"),
        }
    }
}

impl core::error::Error for GlyphError {}

impl From<FontError> for GlyphError {
    fn from(error: FontError) -> Self {
        match error {
            FontError::TooManyCoordinates { given, axes } => {
                Self::TooManyCoordinates { given, axes }
            }
            other => Self::Malformed(alloc::format!("{other}")),
        }
    }
}

/// One font at one point in its variation space, ready to draw glyphs from.
///
/// Building it resolves the variations once; [`outline`](Self::outline) is
/// then cheap and can be called from any number of threads. Outlines are
/// unhinted (v1 has no hinting) and read in design units, so they are exact
/// at any size.
#[derive(Clone, Debug)]
pub struct GlyphOutlines {
    instance: Instance,
    units_per_em: u16,
    glyph_count: u32,
}

impl GlyphOutlines {
    /// Resolves `font` at `variations`: one value per axis in the font's
    /// `fvar` order, in the axis's own units, missing axes at their defaults
    /// (D-90).
    pub fn new(font: &Font, variations: &[f32]) -> Result<Self, GlyphError> {
        if let Some(index) = variations.iter().position(|v| !v.is_finite()) {
            return Err(GlyphError::InvalidCoordinate { index });
        }
        let info = font.info();
        let units_per_em = info.units_per_em;
        if units_per_em == 0 {
            return Err(GlyphError::NoUnitsPerEm);
        }
        if variations.len() > info.axes.len() {
            return Err(GlyphError::TooManyCoordinates {
                given: variations.len(),
                axes: info.axes.len(),
            });
        }
        let settings: Variations = info
            .axes
            .iter()
            .zip(variations)
            .map(|(axis, &value)| (axis.tag, value))
            .collect();
        // Drawn at the font's own units per em, the points are exact design
        // units (no 26.6 rounding); the caller's transform does the scaling.
        let instance = font.instance(f32::from(units_per_em), &settings)?;
        Ok(Self {
            instance,
            units_per_em,
            glyph_count: info.glyph_count,
        })
    }

    /// The font's design units per em.
    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    /// The resolved font instance, at the font's own units per em: its
    /// colour-glyph walk ([`Instance::paint_color`]) reports design units.
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// How many glyphs the font has.
    pub fn glyph_count(&self) -> u32 {
        self.glyph_count
    }

    /// The transform from design units to a run's space for a glyph at
    /// `origin`, `size` units per em: scales by `size / units_per_em` and
    /// flips y, since fonts point y up and scenes point it down.
    pub fn glyph_transform(&self, size: f64, origin: Point) -> Affine {
        let scale = size / f64::from(self.units_per_em);
        Affine::new([scale, 0.0, 0.0, -scale, origin.x, origin.y])
    }

    /// Appends `glyph`'s outline to `path` (a [`PathBuilder`] or a
    /// [`RawPath`]), every point mapped through
    /// `transform` from design units.
    ///
    /// `Ok(false)` when the font has no outline for the glyph — an ID past
    /// its end, or a bitmap-only glyph — and nothing was appended; the
    /// renderer draws nothing for it. An empty glyph (a space) is `Ok(true)`
    /// with nothing appended. A damaged glyph is an error, and `path` may
    /// then hold part of it.
    pub fn outline(
        &self,
        glyph: u32,
        transform: Affine,
        path: &mut impl OutlineSink,
    ) -> Result<bool, GlyphError> {
        // Checked here: past the end, some formats (CFF) report damage
        // rather than a missing glyph.
        if glyph >= self.glyph_count {
            return Ok(false);
        }
        let mut pen = BuilderPen { path, transform };
        match self.instance.outline(GlyphId(glyph), &mut pen) {
            Ok(()) => Ok(true),
            Err(FontError::NoOutline(_)) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

/// Where [`GlyphOutlines::outline`] writes: a [`PathBuilder`], or a
/// [`RawPath`] the flattener reads without building a path.
pub trait OutlineSink {
    fn move_to(&mut self, p: Point);
    fn line_to(&mut self, p: Point);
    fn quad_to(&mut self, c: Point, p: Point);
    fn curve_to(&mut self, c0: Point, c1: Point, p: Point);
    fn close(&mut self);
}

impl OutlineSink for PathBuilder {
    fn move_to(&mut self, p: Point) {
        PathBuilder::move_to(self, p);
    }
    fn line_to(&mut self, p: Point) {
        PathBuilder::line_to(self, p);
    }
    fn quad_to(&mut self, c: Point, p: Point) {
        PathBuilder::quad_to(self, c, p);
    }
    fn curve_to(&mut self, c0: Point, c1: Point, p: Point) {
        PathBuilder::curve_to(self, c0, c1, p);
    }
    fn close(&mut self) {
        PathBuilder::close(self);
    }
}

/// A path as the flattener reads it: verb bytes ([`PathVerb`]
/// discriminants) and `x, y` pairs. Kept across draws, so filling it again
/// allocates nothing once it has grown.
#[derive(Clone, Debug, Default)]
pub struct RawPath {
    pub verbs: Vec<u8>,
    pub points: Vec<f64>,
}

impl RawPath {
    pub fn new() -> RawPath {
        RawPath::default()
    }

    /// Empties the path, keeping its capacity.
    pub fn clear(&mut self) {
        self.verbs.clear();
        self.points.clear();
    }

    /// True when nothing has been written.
    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    /// The bounds of every point, control points included; `None` when
    /// empty or not finite.
    pub fn control_bounds(&self) -> Option<Rect> {
        let (pairs, _) = self.points.as_chunks::<2>();
        let (&[x, y], rest) = pairs.split_first()?;
        let r = rest.iter().fold(Rect::new(x, y, x, y), |r, &[x, y]| {
            Rect::new(r.x0.min(x), r.y0.min(y), r.x1.max(x), r.y1.max(y))
        });
        [r.x0, r.y0, r.x1, r.y1]
            .iter()
            .all(|v| v.is_finite())
            .then_some(r)
    }

    fn push(&mut self, verb: PathVerb, points: &[Point]) {
        self.verbs.push(verb as u8);
        for p in points {
            self.points.extend([p.x, p.y]);
        }
    }
}

impl OutlineSink for RawPath {
    fn move_to(&mut self, p: Point) {
        self.push(PathVerb::MoveTo, &[p]);
    }
    fn line_to(&mut self, p: Point) {
        self.push(PathVerb::LineTo, &[p]);
    }
    fn quad_to(&mut self, c: Point, p: Point) {
        self.push(PathVerb::QuadTo, &[c, p]);
    }
    fn curve_to(&mut self, c0: Point, c1: Point, p: Point) {
        self.push(PathVerb::CurveTo, &[c0, c1, p]);
    }
    fn close(&mut self) {
        self.push(PathVerb::ClosePath, &[]);
    }
}

struct BuilderPen<'p, S> {
    path: &'p mut S,
    transform: Affine,
}

impl<S: OutlineSink> BuilderPen<'_, S> {
    fn point(&self, x: f32, y: f32) -> Point {
        self.transform * Point::new(f64::from(x), f64::from(y))
    }
}

impl<S: OutlineSink> Pen for BuilderPen<'_, S> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        self.path.move_to(p);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        self.path.line_to(p);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (c, p) = (self.point(cx, cy), self.point(x, y));
        self.path.quad_to(c, p);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
        self.path.curve_to(c0, c1, p);
    }

    fn close(&mut self) {
        self.path.close();
    }
}
