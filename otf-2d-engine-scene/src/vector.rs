//! The vector read interface (TV.2, D-61; Doc 02 §7).
//!
//! The public, stable way for a vector writer — `otf-pdf`, or this
//! repository's `otf-2d-engine-svg` front-end (D-96) — to read a scene after
//! stage 2. It hands out **views** that decode the arena on demand, never
//! the arena's buffers, so the encoding stays internal
//! (Doc 02 §8) and can change without breaking a writer.
//!
//! Everything arrives as given: curves stay `QuadTo`/`CurveTo`, strokes stay
//! styles with their dash pattern, CMYK and spot colours stay what they were
//! (D-64), and source text, overprint and content tags come along (D-63,
//! D-65, D-76). Nothing here is flattened, expanded or converted.
//!
//! Resolve with [`crate::ResolveParams::without_culling`] and a target that
//! covers the page: a culled draw is not in the resolved scene at all.
#![deny(missing_docs)]

use core::fmt;

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_geom::{Affine, Path, PathEl, PathShape, PathVerb, Point, Rect, Size, Vec2};

use crate::handles::{FontRef, ImageRef, NO_REF, SpotRef, StopsRef, VariationsRef};
use crate::handles::{GlyphRunRef, PaintRef, StrokeRef, TransformRef};
use crate::records::{ClipRunDesc, DropShadowDesc, GlyphRec, GlyphRunDesc, PathDesc, StrokeDesc}; // ci-allow: TV.2 private
use crate::resolve::{ResolvedDraw, ResolvedKind, ResolvedScene};
use crate::scene::Scene;
use crate::style::TextRenderMode;
use crate::style::{
    BoxShadow, Cap, ColorStop, Dash, DropShadow, FillRule, Glyph, GlyphOptions, Hinting, Join,
    MaskKind, OverprintMode, Paint, Sampling, SourceText, StrokeStyle,
};
use crate::unit::SceneUnit;

// ------------------------------------------------------------------ units

/// The scene's unit is [`SceneUnit::Logical`]: a vector writer cannot know
/// how large anything is (D-19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UnitRequired;

impl fmt::Display for UnitRequired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the scene has no physical unit; vector output needs one")
    }
}

impl core::error::Error for UnitRequired {}

/// What a vector writer is asked to produce.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct VectorParams {
    /// Page or canvas extent, in the scene's unit.
    pub extent: Size,
}

impl VectorParams {
    /// A page or canvas of `extent`, in the scene's unit.
    pub fn new(extent: Size) -> VectorParams {
        VectorParams { extent }
    }
}

/// A vector format writer. Attaches after stage 2 and reads the scene
/// through [`ResolvedScene::items`]. Implemented by outside projects
/// (`otf-pdf`) and by the front-end leaf `otf-2d-engine-svg`, never by the
/// core (D-61, D-96).
///
/// Construction is deliberately not abstracted: a PDF writer needs a
/// document and its metadata, which no common constructor could describe.
pub trait VectorBackend {
    /// Where the output goes: a byte buffer, a document, a stream.
    type Sink;
    /// What can go wrong. Must accept [`UnitRequired`], which every writer
    /// meets for a `Logical` scene.
    type Error: From<UnitRequired>;

    /// Writes `resolved` to `sink`.
    fn emit(
        &mut self,
        resolved: &ResolvedScene<'_>,
        sink: &mut Self::Sink,
        params: &VectorParams,
    ) -> Result<(), Self::Error>;
}

// ------------------------------------------------------------------ paths

/// A path in the scene, read in place. Curves are curves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathView<'a> {
    /// Kept whole and decoded on demand: stages 2 and 3 take a view per
    /// draw, and building the shape up front cost small fills 3%.
    pub(crate) desc: PathDesc, // ci-allow: TV.2 private
    pub(crate) verbs: &'a [u8],
    /// `x, y` pairs.
    pub(crate) data: &'a [f64],
}

impl<'a> PathView<'a> {
    /// The bounding rectangle of the path's points, control points included.
    #[inline]
    pub fn bounds(&self) -> Rect {
        let [x0, y0, x1, y1] = self.desc.bounds;
        Rect::new(x0, y0, x1, y1)
    }

    /// The primitive the path was recognised as, if any (Doc 02 §3): a
    /// writer can emit `re` or `<rect>` for one.
    #[inline]
    pub fn shape(&self) -> PathShape {
        crate::scene::path_shape(&self.desc)
    }

    /// True for a path with no elements.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    /// The path's elements in order, `QuadTo` and `CurveTo` intact.
    pub fn elements(&self) -> impl Iterator<Item = PathEl> + 'a {
        let mut points = self.points();
        let mut next = move || points.next().unwrap_or(Point::ORIGIN);
        self.verbs().map(move |verb| match verb {
            PathVerb::MoveTo => PathEl::MoveTo(next()),
            PathVerb::LineTo => PathEl::LineTo(next()),
            PathVerb::QuadTo => {
                let c = next();
                PathEl::QuadTo(c, next())
            }
            PathVerb::CurveTo => {
                let a = next();
                let b = next();
                PathEl::CurveTo(a, b, next())
            }
            PathVerb::ClosePath => PathEl::ClosePath,
        })
    }

    /// The verbs alone, in order.
    pub fn verbs(&self) -> impl Iterator<Item = PathVerb> + 'a {
        self.verbs.iter().map(|&v| crate::scene::decode_verb(v))
    }

    /// The points alone, in order: one per `MoveTo`/`LineTo`, two per
    /// `QuadTo`, three per `CurveTo`.
    pub fn points(&self) -> impl Iterator<Item = Point> + 'a {
        self.data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| Point::new(x, y))
    }

    /// Rebuilds an owned [`Path`], recognised shape included. Allocates.
    pub fn to_path(&self) -> Path {
        match self.shape() {
            PathShape::Rect(rect) => {
                return otf_2d_engine_geom::PathBuilder::new().rect(rect).build();
            }
            PathShape::RoundedRect(rect, radii) => {
                return otf_2d_engine_geom::PathBuilder::new()
                    .rounded_rect(rect, radii)
                    .build();
            }
            PathShape::General => {}
        }
        let mut builder =
            otf_2d_engine_geom::PathBuilder::with_capacity(self.verbs.len(), self.data.len() / 2);
        for element in self.elements() {
            match element {
                PathEl::MoveTo(p) => builder.move_to(p),
                PathEl::LineTo(p) => builder.line_to(p),
                PathEl::QuadTo(c, p) => builder.quad_to(c, p),
                PathEl::CurveTo(a, b, p) => builder.curve_to(a, b, p),
                PathEl::ClosePath => builder.close(),
            };
        }
        builder.finish()
    }

    /// The raw verb discriminants. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn raw_verbs(&self) -> &'a [u8] {
        self.verbs
    }

    /// The raw coordinates, as `x, y` pairs. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn raw_points(&self) -> &'a [f64] {
        self.data
    }
}

// ------------------------------------------------------------------ strokes

/// A stroke as a style — width, join, caps and the dash pattern as given —
/// never as its expanded outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeView<'a> {
    pub(crate) desc: StrokeDesc, // ci-allow: TV.2 private
    pub(crate) dash: &'a [f32],
}

impl<'a> StrokeView<'a> {
    /// Stroke width in scene units. Zero or less draws nothing.
    #[inline]
    pub fn width(&self) -> f32 {
        self.desc.width
    }

    /// How corners join.
    pub fn join(&self) -> Join {
        match self.desc.join {
            crate::records::JOIN_ROUND => Join::Round,
            crate::records::JOIN_BEVEL => Join::Bevel,
            _ => Join::Miter {
                limit: self.desc.miter_limit,
            },
        }
    }

    /// The cap at the start of each open subpath.
    pub fn start_cap(&self) -> Cap {
        cap_from_u32(self.desc.start_cap)
    }

    /// The cap at the end of each open subpath.
    pub fn end_cap(&self) -> Cap {
        cap_from_u32(self.desc.end_cap)
    }

    /// The dash pattern and its offset, or `None` for a solid stroke. A
    /// pattern that could draw nothing sensible was dropped at encode time.
    pub fn dash(&self) -> Option<(&'a [f32], f32)> {
        (!self.dash.is_empty()).then_some((self.dash, self.desc.dash_offset))
    }

    /// The same as a [`StrokeStyle`]. Allocates only for a dash pattern of
    /// more than four entries.
    pub fn to_style(&self) -> StrokeStyle {
        StrokeStyle {
            width: self.width(),
            join: self.join(),
            start_cap: self.start_cap(),
            end_cap: self.end_cap(),
            dash: self
                .dash()
                .map(|(pattern, offset)| Dash::new(pattern, offset)),
        }
    }
}

fn cap_from_u32(v: u32) -> Cap {
    match v {
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Butt,
    }
}

// ------------------------------------------------------------------ glyphs

/// A glyph run, read in place: font, size, positioned glyphs, outline
/// options and the source text it was shaped from.
#[derive(Debug, Clone, Copy)]
pub struct GlyphRunView<'a> {
    pub(crate) scene: &'a Scene,
    pub(crate) desc: GlyphRunDesc,     // ci-allow: TV.2 private
    pub(crate) glyphs: &'a [GlyphRec], // ci-allow: TV.2 private
}

impl<'a> GlyphRunView<'a> {
    /// The font, as the caller's registry knows it.
    #[inline]
    pub fn font(&self) -> FontRef {
        FontRef::new(self.desc.font)
    }

    /// Em size in scene units.
    #[inline]
    pub fn size(&self) -> f32 {
        self.desc.size
    }

    /// How many glyphs the run has.
    #[inline]
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    /// True for a run with no glyphs, which the builder never encodes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    /// The glyphs, positioned in run-local space.
    pub fn glyphs(&self) -> impl ExactSizeIterator<Item = Glyph> + 'a {
        self.glyphs.iter().map(|g| Glyph {
            id: g.id,
            x: g.x,
            y: g.y,
        })
    }

    /// The outline options. `variations` names this scene's coordinates;
    /// [`GlyphRunView::variations`] reads them.
    pub fn options(&self) -> GlyphOptions {
        let variations = self
            .scene
            .variation_runs()
            .iter()
            .position(|run| {
                run.offset == self.desc.variations_offset && run.len == self.desc.variations_len
            })
            .filter(|_| self.desc.variations_len > 0)
            .map_or(VariationsRef::NONE, |i| VariationsRef::new(i as u32));
        GlyphOptions {
            hinting: Hinting::None,
            synthetic_bold: self.desc.synthetic_bold,
            synthetic_skew: self.desc.synthetic_skew,
            variations,
        }
    }

    /// What the run does with its glyphs (D-106). An
    /// [`Invisible`](crate::TextRenderMode::Invisible) one draws nothing and
    /// is here for its text.
    pub fn mode(&self) -> TextRenderMode {
        TextRenderMode::from_u32(self.desc.mode).unwrap_or_default()
    }

    /// How a mode that strokes strokes the outlines, in the run's space, and
    /// with what. `None` for every other mode.
    pub fn stroke(&self) -> Option<(StrokeView<'a>, Paint)> {
        let style = self.scene.stroke_view(StrokeRef::new(self.desc.stroke))?;
        let paint = self
            .scene
            .decode_paint(PaintRef::new(self.desc.stroke_paint))?;
        Some((style, paint))
    }

    /// Variable-font axis coordinates, empty for the default instance: one
    /// value per axis in `fvar` order, in user-space units (D-90).
    pub fn variations(&self) -> &'a [f32] {
        self.scene.run_variations(&self.desc)
    }

    /// The text the run was shaped from, with a cluster offset per glyph,
    /// if the producer gave it (D-63).
    pub fn text(&self) -> Option<SourceText<'a>> {
        self.scene.run_text(&self.desc)
    }

    /// The letter spacing [`GlyphRunView::glyphs`]' positions already hold
    /// (D-121), in run-local space: added after each cluster beyond its
    /// advance and kerning. `Some(0.0)` when the producer says there is none,
    /// `None` when it does not say.
    pub fn letter_spacing(&self) -> Option<f32> {
        (self.desc.letter_spacing_known != 0).then_some(self.desc.letter_spacing)
    }
}

impl PartialEq for GlyphRunView<'_> {
    /// Equal when they draw the same glyphs the same way and carry the same
    /// text and letter spacing, whichever scene they come from.
    fn eq(&self, other: &Self) -> bool {
        self.desc.font == other.desc.font
            && self.desc.size == other.desc.size
            && self.desc.synthetic_bold == other.desc.synthetic_bold
            && self.desc.synthetic_skew == other.desc.synthetic_skew
            && self.mode() == other.mode()
            && self.stroke() == other.stroke()
            && self.glyphs == other.glyphs
            && self.variations() == other.variations()
            && self.text() == other.text()
            && self.letter_spacing() == other.letter_spacing()
    }
}

// ------------------------------------------------------------------ clips

/// One clip in effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClipElement<'a> {
    /// An axis-aligned rectangle, in device space after the resolve
    /// transform. A rectangular clip path under a scale and translation is
    /// reported this way, so a writer can emit a plain rectangle.
    Rect(Rect),
    /// A path, with the transform it is drawn under. Clipped by the non-zero
    /// rule (D-73).
    Path {
        /// The clip's outline.
        path: PathView<'a>,
        /// Its absolute transform.
        transform: Affine,
    },
    /// The union of the glyphs of runs already drawn (D-106).
    Text(TextClip<'a>),
}

/// The runs a text clip is made of.
#[derive(Debug, Clone, Copy)]
pub struct TextClip<'a> {
    scene: &'a Scene,
    runs: &'a [ClipRunDesc], // ci-allow: TV.2 private
    transform: Affine,
}

impl<'a> TextClip<'a> {
    /// Each run and its absolute transform, in the order drawn. Its glyphs
    /// clip filled, whatever its mode draws.
    pub fn runs(&self) -> impl Iterator<Item = (GlyphRunView<'a>, Affine)> + 'a {
        let TextClip {
            scene,
            runs,
            transform,
        } = *self;
        runs.iter().filter_map(move |clip| {
            let run = scene.glyph_run_view(GlyphRunRef::new(clip.run))?;
            let own = scene.transform(TransformRef::new(clip.transform));
            Some((run, own.then(transform)))
        })
    }
}

impl PartialEq for TextClip<'_> {
    /// Equal when they clip to the same runs in the same places, whichever
    /// scene they are from.
    fn eq(&self, other: &Self) -> bool {
        self.runs().eq(other.runs())
    }
}

/// The clips in effect for an item: the clip of every enclosing layer that
/// has one, outermost first. The target itself is not among them.
#[derive(Debug, Clone, Copy)]
pub struct ClipView<'a> {
    resolved: ResolvedScene<'a>,
    /// The innermost enclosing resolved layer, or `NO_REF`.
    layer: u32,
}

impl<'a> ClipView<'a> {
    /// True when no clip is in effect.
    pub fn is_empty(&self) -> bool {
        self.chain().all(|layer| self.element(layer).is_none())
    }

    /// The clips, outermost first.
    pub fn iter(&self) -> impl Iterator<Item = ClipElement<'a>> + 'a {
        let view = *self;
        let depth = self.chain().count();
        // Walk the parent links once per level, outermost first: depth is
        // bounded by `MAX_LAYER_DEPTH` and this allocates nothing.
        (0..depth).rev().filter_map(move |up| {
            let layer = view.chain().nth(up)?;
            view.element(layer)
        })
    }

    /// The clip the innermost enclosing layer adds itself, if any. This is
    /// what a writer pairs with a `BeginLayer` it emits as a group.
    pub fn own(&self) -> Option<ClipElement<'a>> {
        self.element(self.layer)
    }

    /// Enclosing layers, innermost first.
    fn chain(&self) -> impl Iterator<Item = u32> + 'a {
        let layers = self.resolved.layers();
        let mut next = self.layer;
        core::iter::from_fn(move || {
            let layer = layers.get(next as usize)?;
            let current = next;
            next = layer.parent;
            Some(current)
        })
    }

    fn element(&self, layer: u32) -> Option<ClipElement<'a>> {
        let resolved = self.resolved.layers().get(layer as usize)?;
        let scene = self.resolved.scene();
        let transform = self.resolved.draws()[resolved.first_draw as usize].transform;
        if resolved.text_clip_len > 0 {
            let start = resolved.text_clip as usize;
            let end = start.checked_add(resolved.text_clip_len as usize)?;
            return Some(ClipElement::Text(TextClip {
                scene,
                runs: scene.clip_runs().get(start..end)?,
                transform,
            }));
        }
        let path = scene.path(resolved.clip_path)?;
        let [a, b, c, d, _, _] = transform.as_coefficients();
        match path.shape() {
            PathShape::Rect(rect) if b == 0.0 && c == 0.0 && a != 0.0 && d != 0.0 => {
                Some(ClipElement::Rect(transform_rect(transform, rect)))
            }
            _ => Some(ClipElement::Path { path, transform }),
        }
    }
}

impl PartialEq for ClipView<'_> {
    /// Equal when the same clips are in effect, whichever scene they are from.
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

fn transform_rect(transform: Affine, rect: Rect) -> Rect {
    let p0 = transform * Point::new(rect.x0, rect.y0);
    let p1 = transform * Point::new(rect.x1, rect.y1);
    Rect::new(
        p0.x.min(p1.x),
        p0.y.min(p1.y),
        p0.x.max(p1.x),
        p0.y.max(p1.y),
    )
}

// ------------------------------------------------------------------ items

/// The index of a layer within one resolved scene, in `BeginLayer` order.
pub type LayerIndex = u32;

/// One thing to write, in paint order (Doc 02 §7).
///
/// Paints carry handles: [`ResolvedScene::stops`], [`ResolvedScene::spot_name`]
/// and [`ResolvedScene::transform`] read what they name. Adding a variant is
/// a minor change; changing one is major.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum DrawItem<'a> {
    /// A filled path.
    Fill {
        /// How the path's winding decides inside.
        rule: FillRule,
        /// The outline.
        path: PathView<'a>,
        /// Absolute transform, the resolve transform included.
        transform: Affine,
        /// What it is painted with.
        paint: Paint,
        /// The clips in effect.
        clip: ClipView<'a>,
        /// How it overprints, if it does (D-76).
        overprint: Option<OverprintMode>,
    },
    /// A stroked path: the stroke as a style, dashes included, not its
    /// expanded outline.
    Stroke {
        /// Width, joins, caps and dashes.
        style: StrokeView<'a>,
        /// The centre line.
        path: PathView<'a>,
        /// Absolute transform; the width scales with it.
        transform: Affine,
        /// What it is painted with.
        paint: Paint,
        /// The clips in effect.
        clip: ClipView<'a>,
        /// How it overprints, if it does (D-76).
        overprint: Option<OverprintMode>,
    },
    /// A run of glyphs from one font at one size.
    Glyphs {
        /// The run, with its source text.
        run: GlyphRunView<'a>,
        /// Absolute transform of run-local space.
        transform: Affine,
        /// What it is painted with.
        paint: Paint,
        /// The clips in effect.
        clip: ClipView<'a>,
        /// How it overprints, if it does (D-76).
        overprint: Option<OverprintMode>,
    },
    /// An image from the caller's registry: its rectangle `[0, w] × [0, h]`
    /// in image space (texel `(i, j)` covers `[i, i+1) × [j, j+1)`), placed
    /// by `transform` (Doc 02 §5).
    Image {
        /// The image.
        image: ImageRef,
        /// Absolute transform from image space.
        transform: Affine,
        /// How pixels are reconstructed.
        sampling: Sampling,
        /// Constant opacity.
        alpha: f32,
        /// The clips in effect.
        clip: ClipView<'a>,
    },
    /// A box shadow (D-99): blurred, and seen only outside its box (or,
    /// inset, only inside it). [`BoxShadow::shadow_shape`] and
    /// [`BoxShadow::box_shape`] give the shapes CSS defines.
    Shadow {
        /// The shadow, in the space `transform` maps to the device.
        shadow: BoxShadow,
        /// Absolute transform, the resolve transform included.
        transform: Affine,
        /// Its colour: always [`Paint::Solid`].
        paint: Paint,
        /// The clips in effect.
        clip: ClipView<'a>,
    },
    /// Opens a layer: everything until the matching `EndLayer` is
    /// composited as one group.
    BeginLayer {
        /// Which layer.
        layer: LayerIndex,
        /// How the group composites onto what is beneath.
        blend: BlendMode,
        /// Group opacity.
        alpha: f32,
        /// Whether something inside blends past its own layer
        /// ([`ResolvedLayer::mixes`](crate::ResolvedLayer::mixes)).
        mixes: bool,
        /// Blends inside see only this layer's content (D-104).
        isolated: bool,
        /// Elements inside replace each other rather than overlap (D-104).
        knockout: bool,
        /// The last layer directly inside is this one's mask (D-109).
        masked: bool,
        /// This layer is the mask of the one around it: it is not shown, and
        /// what is in it says how much of that layer is (D-109).
        mask: Option<MaskKind>,
        /// The shadows it casts (D-110); none for most layers.
        shadows: LayerShadows<'a>,
        /// The clips in effect inside the layer, its own last
        /// ([`ClipView::own`]).
        clip: ClipView<'a>,
        /// Device-space extent of the layer's content, clipped.
        bounds: Rect,
    },
    /// Closes a layer.
    EndLayer {
        /// Which layer.
        layer: LayerIndex,
    },
    /// Opens a content tag (D-65): structure for tagged PDF, an ID for SVG.
    BeginTag {
        /// Structure role, e.g. `"P"` or `"Figure"`.
        role: Option<&'a str>,
        /// Stable identifier.
        id: Option<&'a str>,
        /// Alternate text.
        alt: Option<&'a str>,
        /// BCP 47 language tag.
        lang: Option<&'a str>,
    },
    /// Closes the innermost open content tag.
    EndTag,
}

/// The items of a resolved scene, in paint order. See [`ResolvedScene::items`].
#[derive(Debug, Clone)]
pub struct Items<'a> {
    resolved: ResolvedScene<'a>,
    draw: usize,
    tag: usize,
    /// The innermost open resolved layer, or `NO_REF`.
    layer: u32,
}

impl<'a> Iterator for Items<'a> {
    type Item = DrawItem<'a>;

    fn next(&mut self) -> Option<DrawItem<'a>> {
        let draws = self.resolved.draws();
        loop {
            // Tags come before the draw they are placed at.
            if let Some(tag) = self.resolved.tags().get(self.tag)
                && tag.at as usize <= self.draw
            {
                self.tag += 1;
                if !tag.begin {
                    return Some(DrawItem::EndTag);
                }
                let Some(content) = self.resolved.scene().content_tag(tag.tag) else {
                    continue;
                };
                return Some(DrawItem::BeginTag {
                    role: content.role,
                    id: content.id,
                    alt: content.alt,
                    lang: content.lang,
                });
            }
            let draw = draws.get(self.draw)?;
            self.draw += 1;
            if let Some(item) = self.item(draw) {
                return Some(item);
            }
        }
    }
}

impl<'a> Items<'a> {
    fn clip(&self) -> ClipView<'a> {
        ClipView {
            resolved: self.resolved,
            layer: self.layer,
        }
    }

    /// Decodes one resolved draw. `None` only for a handle that names
    /// nothing, which a scene from `SceneBuilder` never holds.
    fn item(&mut self, draw: &ResolvedDraw) -> Option<DrawItem<'a>> {
        let scene = self.resolved.scene();
        let paint = || scene.decode_paint(draw.paint);
        Some(match draw.kind {
            ResolvedKind::Fill { rule, path } => DrawItem::Fill {
                rule,
                path: scene.path(path)?,
                transform: draw.transform,
                paint: paint()?,
                clip: self.clip(),
                overprint: draw.overprint,
            },
            ResolvedKind::Stroke { style, path } => DrawItem::Stroke {
                style: scene.stroke_view(style)?,
                path: scene.path(path)?,
                transform: draw.transform,
                paint: paint()?,
                clip: self.clip(),
                overprint: draw.overprint,
            },
            ResolvedKind::Glyphs { run } => DrawItem::Glyphs {
                run: scene.glyph_run_view(run)?,
                transform: draw.transform,
                paint: paint()?,
                clip: self.clip(),
                overprint: draw.overprint,
            },
            ResolvedKind::Image {
                image,
                sampling,
                alpha,
            } => DrawItem::Image {
                image,
                transform: draw.transform,
                sampling,
                alpha,
                clip: self.clip(),
            },
            ResolvedKind::Shadow { shadow } => DrawItem::Shadow {
                shadow: scene.shadow(shadow)?,
                transform: draw.transform,
                paint: paint()?,
                clip: self.clip(),
            },
            ResolvedKind::BeginLayer { layer } => {
                let resolved = self.resolved.layers().get(layer as usize)?;
                self.layer = layer;
                DrawItem::BeginLayer {
                    layer,
                    blend: resolved.blend,
                    alpha: resolved.alpha,
                    mixes: resolved.mixes,
                    isolated: resolved.isolated,
                    knockout: resolved.knockout,
                    masked: resolved.masked,
                    mask: resolved.mask,
                    shadows: LayerShadows {
                        scene,
                        records: resolved.shadows(scene),
                        transform: draw.transform,
                    },
                    clip: self.clip(),
                    bounds: resolved.bounds,
                }
            }
            ResolvedKind::EndLayer { layer } => {
                self.layer = self
                    .resolved
                    .layers()
                    .get(layer as usize)
                    .map_or(NO_REF, |l| l.parent);
                DrawItem::EndLayer { layer }
            }
        })
    }
}

/// The shadows a layer casts (D-110), the first on top. Beneath the layer's
/// content and cast by all of it, its clip and mask applied; not clipped by
/// its own clip.
#[derive(Debug, Clone, Copy)]
pub struct LayerShadows<'a> {
    scene: &'a Scene,
    records: &'a [DropShadowDesc], // ci-allow: TV.2 private
    transform: Affine,
}

impl<'a> LayerShadows<'a> {
    /// Whether the layer casts none.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// How many it casts.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Maps the shadows' lengths to the device: [`DropShadow::on_device`]
    /// takes it.
    pub fn transform(&self) -> Affine {
        self.transform
    }

    /// The shadows, the first on top.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = DropShadow> + use<'a> {
        let scene = self.scene;
        self.records.iter().filter_map(move |desc| {
            let Paint::Solid(color) = scene.decode_paint(PaintRef::new(desc.paint))? else {
                return None;
            };
            Some(DropShadow {
                offset: Vec2::new(desc.offset[0], desc.offset[1]),
                sigma: desc.sigma,
                color,
            })
        })
    }
}

impl PartialEq for LayerShadows<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.transform == other.transform && self.iter().eq(other.iter())
    }
}

/// A gradient's stops, read in place. See [`ResolvedScene::stops`].
#[derive(Debug, Clone)]
pub struct Stops<'a> {
    scene: &'a Scene,
    range: core::ops::Range<usize>,
}

impl Iterator for Stops<'_> {
    type Item = ColorStop;

    fn next(&mut self) -> Option<ColorStop> {
        let stop = self.scene.stops().get(self.range.next()?)?;
        Some(ColorStop {
            offset: stop.offset,
            color: self.scene.stop_color(stop),
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.range.size_hint()
    }
}

impl ExactSizeIterator for Stops<'_> {}

impl<'a> ResolvedScene<'a> {
    /// What one coordinate unit means.
    #[inline]
    pub fn unit(&self) -> SceneUnit {
        self.scene().unit()
    }

    /// Where the scene's colours mix (D-100). A writer whose format
    /// composites in gamma-encoded sRGB, as SVG and PDF do, maps a
    /// [`BlendSpace::Srgb`](crate::BlendSpace::Srgb) scene exactly; a
    /// linear-light scene differs there wherever it is translucent.
    #[inline]
    pub fn blend_space(&self) -> crate::BlendSpace {
        self.scene().blend_space()
    }

    /// The unit, if it is a physical one. [`UnitRequired`] for
    /// [`SceneUnit::Logical`], which a vector writer cannot size.
    pub fn physical_unit(&self) -> Result<SceneUnit, UnitRequired> {
        match self.unit() {
            SceneUnit::Logical => Err(UnitRequired),
            unit => Ok(unit),
        }
    }

    /// Every item, in paint order: draws, layer boundaries and content tags.
    /// Allocates nothing.
    pub fn items(&self) -> Items<'a> {
        Items {
            resolved: *self,
            draw: 0,
            tag: 0,
            layer: NO_REF,
        }
    }

    /// The stops a gradient paint names, as given: CMYK and spot colours
    /// included. Empty for a handle this scene does not hold.
    pub fn stops(&self, stops: StopsRef) -> Stops<'a> {
        let scene = self.scene();
        let range = stops
            .get()
            .and_then(|i| scene.stop_runs().get(i))
            .map_or(0..0, |run| {
                let start = run.offset as usize;
                start..start + run.len as usize
            });
        Stops { scene, range }
    }

    /// The name of a spot colour a paint uses.
    pub fn spot_name(&self, spot: SpotRef) -> Option<&'a str> {
        self.scene().spot_name(spot)
    }

    /// A transform an image paint names, in scene space. Identity for a
    /// handle this scene does not hold.
    pub fn transform(&self, transform: crate::handles::TransformRef) -> Affine {
        self.scene().transform(transform)
    }

    /// Variable-font coordinates a [`GlyphOptions::variations`] names.
    pub fn variations(&self, variations: VariationsRef) -> &'a [f32] {
        let scene = self.scene();
        variations
            .get()
            .and_then(|i| scene.variation_runs().get(i))
            .and_then(|run| {
                let start = run.offset as usize;
                scene.variations().get(start..start + run.len as usize)
            })
            .unwrap_or(&[])
    }
}
