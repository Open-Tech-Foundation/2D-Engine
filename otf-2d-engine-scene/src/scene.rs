//! The scene arena.
//!
//! A `Scene` is not a tree of objects. It is a set of parallel buffers with
//! `u32` handles between them (Doc 02 §2). That is what makes it `Send + Sync`
//! without a lock, hashable in one pass, serialisable without pointer fixups,
//! and cheap to reuse across frames.
//!
//! # Invariants this file exists to hold
//!
//! * **I-1** — no interior mutability. Encoding takes `&mut Scene`; once
//!   encoding is over the scene is read-only data.
//! * **I-2** — no pointers. Every cross-reference is an index.
//! * **I-9** — `reset` clears without deallocating, so a steady-state frame
//!   allocates nothing.

use alloc::vec::Vec;
use core::hash::Hasher;

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ColorSpace, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, PathShape, PathVerb, Point, Rect};

use crate::codec::{HashSink, Record};
use crate::handles::{
    FontRef, GlyphRunRef, ImageRef, NO_REF, NodeHash, NodeId, PaintRef, PathRef, PatternRef,
    ShadowRef, SpotRef, StopsRef, StrokeRef, TransformRef, VariationsRef,
};
use crate::hash::FxHasher;
use crate::records::ClipRunDesc;
use crate::records::{
    ALTERNATE_CMYK, ALTERNATE_RGB, ColorStopRec, ContentTagDesc, DrawKind, DrawTag, DropShadowDesc,
    FLAG_EVEN_ODD, FLAG_OVERPRINT, FLAG_OVERPRINT_NONZERO, FontDesc, GlyphRec, GlyphRunDesc,
    JOIN_BEVEL, JOIN_MITER, JOIN_ROUND, LAYER_ISOLATED, LAYER_MASKED, LayerDesc, NodeDesc,
    PAINT_FLAG_HAS_FOCAL, PATTERN_UNCOLORED, PRINT_CMYK, PRINT_SPOT, PaintDesc, PaintKind,
    PathDesc, PatternDesc, PrintColorDesc, RunRec, SHADOW_INSET, ShadowDesc, ShapeKind, StrokeDesc,
    TransformRec,
};
use crate::style::FontIdentity;
use crate::style::TextRenderMode;
use crate::style::{
    BoxShadow, ColorStop, ContentTag, DropShadow, Extend, FillRule, Glyph, GlyphOptions, Join,
    LayerOptions, MaskKind, OverprintMode, Paint, PaintColor, Sampling, SourceText, StrokeStyle,
    Tiling,
};
use crate::unit::SceneUnit;
use crate::vector::{GlyphRunView, PathView, StrokeView};
use otf_2d_engine_color::BlendSpace;

/// How far back interning looks for an identical entry.
///
/// A full hash map would dedupe more, but it would allocate every frame and
/// break I-9. Consumers overwhelmingly repeat the *most recent* transform and
/// paint — a UI draws a run of shapes under one transform — so a short linear
/// scan catches nearly all of it for no allocation and no state.
const INTERN_WINDOW: usize = 8;

/// An immutable, flat, `Send + Sync` scene description.
///
/// Build one with `SceneBuilder` (T1.4). Reuse it across frames with
/// [`Scene::reset`], which keeps every allocation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    /// One tag per draw command, in submission order.
    pub(crate) tags: Vec<DrawTag>,
    /// Path point coordinates, densely packed as `x, y` pairs.
    ///
    /// `f64` per D-21: this is scene space, whose magnitude is unbounded.
    pub(crate) path_data: Vec<f64>,
    /// Path verbs, densely packed. Parallel to runs of `path_data`.
    pub(crate) path_verbs: Vec<u8>,
    /// Path descriptors: offsets and lengths into the two buffers above.
    pub(crate) paths: Vec<PathDesc>,
    /// Affine transforms, deduplicated within a short window.
    pub(crate) transforms: Vec<TransformRec>,
    /// Paints: solid, gradient, image.
    pub(crate) paints: Vec<PaintDesc>,
    /// Gradient stops, densely packed. Runs are delimited by `stop_runs`.
    pub(crate) stops: Vec<ColorStopRec>,
    /// One entry per interned stop run. Indexed by [`StopsRef`].
    pub(crate) stop_runs: Vec<RunRec>,
    /// Stroke styles.
    pub(crate) strokes: Vec<StrokeDesc>,
    /// Dash patterns, densely packed.
    pub(crate) dash_data: Vec<f32>,
    /// Glyph runs.
    pub(crate) glyph_runs: Vec<GlyphRunDesc>,
    /// The face behind each font handle a glyph run names, sorted by handle
    /// (D-97).
    pub(crate) fonts: Vec<FontDesc>,
    /// Glyphs, densely packed.
    pub(crate) glyphs: Vec<GlyphRec>,
    /// Variable-font axis coordinates, densely packed.
    pub(crate) variations: Vec<f32>,
    /// One entry per interned variation run. Indexed by [`VariationsRef`].
    pub(crate) variation_runs: Vec<RunRec>,
    /// Layer push/pop records.
    pub(crate) layers: Vec<LayerDesc>,
    /// Content hashes for structural sharing (Doc 03 §3). Reserved until M6.
    pub(crate) node_hashes: Vec<u64>,
    /// Node identities and extents, parallel to `node_hashes`. Reserved.
    pub(crate) node_descs: Vec<NodeDesc>,
    /// UTF-8 carried for vector writers and never read by the raster path:
    /// glyph-run source text (D-63), and from TV.7–TV.8 spot names and tag
    /// strings. Runs are delimited by the records that point into it.
    pub(crate) text: Vec<u8>,
    /// Glyph → source-text cluster byte offsets, one per glyph of a run that
    /// has them (D-63).
    pub(crate) clusters: Vec<u32>,
    /// CMYK and spot colours as the producer gave them (D-64).
    pub(crate) print_colors: Vec<PrintColorDesc>,
    /// Spot colour names, as runs of `text`. Indexed by [`SpotRef`].
    pub(crate) spots: Vec<RunRec>,
    /// Content tags opened by `BeginTag` draws (D-65); strings in `text`.
    pub(crate) content_tags: Vec<ContentTagDesc>,
    /// Box shadows (D-99).
    pub(crate) shadows: Vec<ShadowDesc>,
    /// Tiling patterns (D-105).
    pub(crate) patterns: Vec<PatternDesc>,
    /// The glyph runs text clips are made of (D-106).
    pub(crate) clip_runs: Vec<ClipRunDesc>,
    /// The shadows layers cast (D-110).
    pub(crate) drop_shadows: Vec<DropShadowDesc>,
    /// The physical meaning of a coordinate value of 1.0.
    pub(crate) unit: SceneUnit,
    /// Where the scene's colours mix (D-100).
    pub(crate) blend_space: BlendSpace,
}

/// Arena usage, for consumer budgeting (Doc 02 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SceneMemory {
    pub tags: usize,
    pub path_data: usize,
    pub path_verbs: usize,
    pub paths: usize,
    pub transforms: usize,
    pub paints: usize,
    pub stops: usize,
    pub stop_runs: usize,
    pub strokes: usize,
    pub dash_data: usize,
    pub glyph_runs: usize,
    pub fonts: usize,
    pub glyphs: usize,
    pub variations: usize,
    pub variation_runs: usize,
    pub layers: usize,
    pub nodes: usize,
    pub text: usize,
    pub clusters: usize,
    pub print_colors: usize,
    pub spots: usize,
    pub content_tags: usize,
    pub shadows: usize,
    pub patterns: usize,
    pub clip_runs: usize,
    pub drop_shadows: usize,
}

impl SceneMemory {
    /// Total bytes across every buffer.
    pub fn total(&self) -> usize {
        self.tags
            + self.path_data
            + self.path_verbs
            + self.paths
            + self.transforms
            + self.paints
            + self.stops
            + self.stop_runs
            + self.strokes
            + self.dash_data
            + self.glyph_runs
            + self.fonts
            + self.glyphs
            + self.variations
            + self.variation_runs
            + self.layers
            + self.nodes
            + self.text
            + self.clusters
            + self.print_colors
            + self.spots
            + self.content_tags
            + self.shadows
            + self.patterns
            + self.clip_runs
            + self.drop_shadows
    }
}

// ---------------------------------------------------------------- construction

impl Scene {
    /// A scene in [`SceneUnit::Logical`] units.
    ///
    /// Raster-only: a vector backend rejects a logical scene, because it
    /// cannot know whether 1.0 is a pixel, a point or a millimetre, and
    /// guessing produces a plausible document at the wrong physical size
    /// (D-19).
    pub fn new() -> Self {
        Self::with_unit(SceneUnit::Logical)
    }

    /// A scene whose coordinates carry the given physical meaning.
    ///
    /// The unit is fixed at construction. It cannot be changed afterwards,
    /// and [`Scene::reset`] preserves it — a surface does not change what its
    /// coordinates mean between frames.
    pub fn with_unit(unit: SceneUnit) -> Self {
        Self {
            unit,
            ..Self::default()
        }
    }

    /// The physical meaning of one coordinate unit.
    #[inline]
    pub fn unit(&self) -> SceneUnit {
        self.unit
    }

    /// Where the scene's colours mix when they are composited (D-100):
    /// linear light unless its producer declared otherwise with
    /// [`SceneBuilder::set_blend_space`](crate::SceneBuilder::set_blend_space).
    #[inline]
    pub fn blend_space(&self) -> BlendSpace {
        self.blend_space
    }

    /// Sets the blend space. The builder allows it only before anything is
    /// drawn, so it holds for the whole scene.
    #[inline]
    pub(crate) fn set_blend_space(&mut self, space: BlendSpace) {
        self.blend_space = space;
    }

    /// Clears the contents, retaining every allocation.
    ///
    /// This is the steady-state frame boundary: one long-lived `Scene` per
    /// surface, `reset` per frame, so frame N+1 reuses frame N's memory and
    /// allocates nothing (I-9).
    pub fn reset(&mut self) {
        self.tags.clear();
        self.path_data.clear();
        self.path_verbs.clear();
        self.paths.clear();
        self.transforms.clear();
        self.paints.clear();
        self.stops.clear();
        self.stop_runs.clear();
        self.strokes.clear();
        self.dash_data.clear();
        self.glyph_runs.clear();
        self.fonts.clear();
        self.shadows.clear();
        self.patterns.clear();
        self.clip_runs.clear();
        self.drop_shadows.clear();
        self.glyphs.clear();
        self.variations.clear();
        self.variation_runs.clear();
        self.layers.clear();
        self.node_hashes.clear();
        self.node_descs.clear();
        self.text.clear();
        self.clusters.clear();
        self.print_colors.clear();
        self.spots.clear();
        self.content_tags.clear();
        // `unit` deliberately survives: it is a property of the surface, not
        // of the frame. The blend space is the content's, declared again by
        // whoever builds the next frame.
        self.blend_space = BlendSpace::default();
    }

    /// True when nothing has been encoded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// Current arena usage in bytes, per buffer.
    pub fn memory_usage(&self) -> SceneMemory {
        fn bytes<T>(v: &[T]) -> usize {
            core::mem::size_of_val(v)
        }
        SceneMemory {
            tags: bytes(&self.tags),
            path_data: bytes(&self.path_data),
            path_verbs: bytes(&self.path_verbs),
            paths: bytes(&self.paths),
            transforms: bytes(&self.transforms),
            paints: bytes(&self.paints),
            stops: bytes(&self.stops),
            stop_runs: bytes(&self.stop_runs),
            strokes: bytes(&self.strokes),
            dash_data: bytes(&self.dash_data),
            glyph_runs: bytes(&self.glyph_runs),
            fonts: bytes(&self.fonts),
            shadows: bytes(&self.shadows),
            patterns: bytes(&self.patterns),
            clip_runs: bytes(&self.clip_runs),
            drop_shadows: bytes(&self.drop_shadows),
            glyphs: bytes(&self.glyphs),
            variations: bytes(&self.variations),
            variation_runs: bytes(&self.variation_runs),
            layers: bytes(&self.layers),
            nodes: bytes(&self.node_hashes) + bytes(&self.node_descs),
            text: bytes(&self.text),
            clusters: bytes(&self.clusters),
            print_colors: bytes(&self.print_colors),
            spots: bytes(&self.spots),
            content_tags: bytes(&self.content_tags),
        }
    }

    /// Reserves room for `draws` draw commands, so the first frame does not
    /// grow its buffers repeatedly.
    pub fn reserve(&mut self, draws: usize) {
        self.tags.reserve(draws);
        self.paths.reserve(draws);
        self.transforms.reserve(draws);
        self.paints.reserve(draws);
    }
}

// ---------------------------------------------------------------- reading

impl Scene {
    #[inline]
    pub fn tags(&self) -> &[DrawTag] {
        &self.tags
    }

    #[inline]
    pub fn paths(&self) -> &[PathDesc] {
        &self.paths
    }

    /// Every affine in the arena, in encode order. Stage 2 walks this once to
    /// resolve draws to device space.
    #[inline]
    pub fn transforms(&self) -> &[TransformRec] {
        &self.transforms
    }

    /// Every path coordinate, as `x, y` pairs. Indexed by
    /// [`PathDesc::point_offset`].
    #[inline]
    pub fn path_data(&self) -> &[f64] {
        &self.path_data
    }

    /// Every path verb. Indexed by [`PathDesc::verb_offset`].
    #[inline]
    pub fn path_verbs(&self) -> &[u8] {
        &self.path_verbs
    }

    #[inline]
    pub fn paints(&self) -> &[PaintDesc] {
        &self.paints
    }

    #[inline]
    pub fn strokes(&self) -> &[StrokeDesc] {
        &self.strokes
    }

    #[inline]
    pub fn glyph_runs(&self) -> &[GlyphRunDesc] {
        &self.glyph_runs
    }

    /// The glyph runs text clips are made of (D-106).
    #[inline]
    pub fn clip_runs(&self) -> &[ClipRunDesc] {
        &self.clip_runs
    }

    /// The tiling patterns (D-105).
    #[inline]
    pub fn patterns(&self) -> &[PatternDesc] {
        &self.patterns
    }

    /// One tiling pattern's geometry.
    pub fn pattern(&self, handle: PatternRef) -> Option<Tiling> {
        let desc = self.patterns.get(handle.get()?)?;
        let [x0, y0, x1, y1] = desc.rect;
        Some(Tiling {
            rect: Rect::new(x0, y0, x1, y1),
            x_step: desc.step[0],
            y_step: desc.step[1],
            uncolored: desc.flags & PATTERN_UNCOLORED != 0,
        })
    }

    /// The box shadows (D-99).
    #[inline]
    pub fn shadows(&self) -> &[ShadowDesc] {
        &self.shadows
    }

    /// A box shadow, as its producer gave it.
    pub fn shadow(&self, handle: ShadowRef) -> Option<BoxShadow> {
        let desc = self.shadows.get(handle.get()?)?;
        let [x0, y0, x1, y1] = desc.rect;
        Some(BoxShadow {
            rect: otf_2d_engine_geom::Rect::new(x0, y0, x1, y1),
            radii: otf_2d_engine_geom::CornerRadii::from_array(desc.radii),
            offset: otf_2d_engine_geom::Vec2::new(desc.offset[0], desc.offset[1]),
            blur: desc.blur,
            spread: desc.spread,
            inset: desc.flags & SHADOW_INSET != 0,
        })
    }

    /// The shadows layers cast (D-110): each layer's in a run of its own.
    #[inline]
    pub fn drop_shadows(&self) -> &[DropShadowDesc] {
        &self.drop_shadows
    }

    /// The shadows `layer` casts, the first on top.
    #[inline]
    pub fn layer_shadows(&self, layer: &LayerDesc) -> &[DropShadowDesc] {
        let start = layer.drop_shadows as usize;
        self.drop_shadows
            .get(start..start.saturating_add(layer.drop_shadows_len as usize))
            .unwrap_or(&[])
    }

    /// The font records, sorted by handle (D-97).
    #[inline]
    pub fn fonts(&self) -> &[FontDesc] {
        &self.fonts
    }

    /// The face the producer recorded for `font`, or `None` when it
    /// recorded none (D-97). A renderer refuses a lent font that does not
    /// match it.
    pub fn font_identity(&self, font: FontRef) -> Option<FontIdentity> {
        let index = self
            .fonts
            .binary_search_by_key(&font.index(), |desc| desc.font)
            .ok()?;
        let desc = self.fonts[index];
        Some(FontIdentity::new(desc.fingerprint, desc.index))
    }

    /// Records `identity` for `font` (D-97): the low-level form of
    /// [`crate::SceneBuilder::add_font`], which checks the handle. `Err`
    /// with the identity already recorded when it differs; recording the
    /// same one again does nothing.
    pub fn encode_font(
        &mut self,
        font: FontRef,
        identity: FontIdentity,
    ) -> Result<(), FontIdentity> {
        match self
            .fonts
            .binary_search_by_key(&font.index(), |desc| desc.font)
        {
            Ok(at) => {
                let desc = self.fonts[at];
                let recorded = FontIdentity::new(desc.fingerprint, desc.index);
                if recorded == identity {
                    Ok(())
                } else {
                    Err(recorded)
                }
            }
            Err(at) => {
                self.fonts.insert(
                    at,
                    FontDesc {
                        font: font.index(),
                        index: identity.index,
                        fingerprint: identity.fingerprint,
                    },
                );
                Ok(())
            }
        }
    }

    #[inline]
    pub fn layers(&self) -> &[LayerDesc] {
        &self.layers
    }

    /// The interned gradient stop runs. Indexed by [`StopsRef`].
    #[inline]
    pub fn stop_runs(&self) -> &[RunRec] {
        &self.stop_runs
    }

    /// The interned variation runs. Indexed by [`VariationsRef`].
    #[inline]
    pub fn variation_runs(&self) -> &[RunRec] {
        &self.variation_runs
    }

    #[inline]
    pub fn stops(&self) -> &[ColorStopRec] {
        &self.stops
    }

    #[inline]
    pub fn dash_data(&self) -> &[f32] {
        &self.dash_data
    }

    #[inline]
    pub fn variations(&self) -> &[f32] {
        &self.variations
    }

    #[inline]
    pub fn glyphs(&self) -> &[GlyphRec] {
        &self.glyphs
    }

    /// Node content hashes, as raw `u64`. Reserved for the M6 node cache
    /// (Doc 03 §3).
    #[inline]
    pub fn node_hashes(&self) -> &[u64] {
        &self.node_hashes
    }

    /// The content hash of one node.
    #[inline]
    pub fn node_hash(&self, node: u32) -> Option<NodeHash> {
        self.node_hashes.get(node as usize).copied().map(NodeHash)
    }

    /// Node identities and extents. Reserved for the M6 node cache.
    #[inline]
    pub fn node_descs(&self) -> &[NodeDesc] {
        &self.node_descs
    }

    /// The affine behind a handle, or the identity for [`TransformRef::NONE`].
    pub fn transform(&self, handle: TransformRef) -> Affine {
        match handle.get().and_then(|i| self.transforms.get(i)) {
            Some(rec) => Affine::new(rec.0),
            None => Affine::IDENTITY,
        }
    }

    /// A path's geometry, read in place.
    pub fn path(&self, handle: PathRef) -> Option<PathView<'_>> {
        let desc = *self.paths.get(handle.get()?)?;
        let verbs = self
            .path_verbs
            .get(desc.verb_offset as usize..(desc.verb_offset + desc.verb_len) as usize)?;
        let data = self
            .path_data
            .get(desc.point_offset as usize..(desc.point_offset + desc.point_len) as usize)?;
        Some(PathView { desc, verbs, data })
    }

    /// A stroke style, read in place.
    pub(crate) fn stroke_view(&self, handle: StrokeRef) -> Option<StrokeView<'_>> {
        let desc = *self.strokes.get(handle.get()?)?;
        Some(StrokeView {
            desc,
            dash: self.stroke_dash(&desc),
        })
    }

    /// A glyph run, read in place.
    pub(crate) fn glyph_run_view(&self, handle: GlyphRunRef) -> Option<GlyphRunView<'_>> {
        let desc = *self.glyph_runs.get(handle.get()?)?;
        Some(GlyphRunView {
            scene: self,
            desc,
            glyphs: self.run_glyphs(&desc),
        })
    }

    /// A paint as the builder was given it, handles and all.
    pub(crate) fn decode_paint(&self, handle: PaintRef) -> Option<Paint> {
        let desc = self.paints.get(handle.get()?)?;
        let [g0, g1, g2, g3, g4, _] = desc.geometry;
        let stops = || {
            self.stop_runs
                .iter()
                .position(|run| run.offset == desc.stops_offset && run.len == desc.stops_len)
                .map_or(StopsRef::NONE, |i| StopsRef::new(i as u32))
        };
        let extend = match desc.mode {
            1 => Extend::Repeat,
            2 => Extend::Reflect,
            _ => Extend::Pad,
        };
        Some(match PaintKind::from_u32(desc.kind)? {
            PaintKind::Solid => Paint::Solid(self.paint_color(desc)?),
            PaintKind::LinearGradient => Paint::LinearGradient {
                start: Point::new(g0, g1),
                end: Point::new(g2, g3),
                stops: stops(),
                extend,
            },
            PaintKind::RadialGradient => Paint::RadialGradient {
                center: Point::new(g0, g1),
                radius: g2,
                focal: (desc.flags & PAINT_FLAG_HAS_FOCAL != 0).then(|| Point::new(g3, g4)),
                stops: stops(),
                extend,
            },
            PaintKind::ConicGradient => Paint::ConicGradient {
                center: Point::new(g0, g1),
                start_angle: g2,
                turns: (g3, g4),
                stops: stops(),
                extend,
            },
            PaintKind::Pattern => {
                let pattern = PatternRef::new(desc.image);
                let uncolored = self.pattern(pattern)?.uncolored;
                Paint::Pattern {
                    pattern,
                    transform: TransformRef::new(desc.transform),
                    color: match uncolored {
                        true => Some(self.paint_color(desc)?),
                        false => None,
                    },
                }
            }
            PaintKind::Image => Paint::Image {
                image: ImageRef::new(desc.image),
                sampling: if desc.mode == 0 {
                    Sampling::Nearest
                } else {
                    Sampling::Bilinear
                },
                transform: TransformRef::new(desc.transform),
            },
        })
    }

    /// The stops backing a gradient paint.
    pub fn paint_stops(&self, desc: &PaintDesc) -> &[ColorStopRec] {
        let start = desc.stops_offset as usize;
        let end = start.saturating_add(desc.stops_len as usize);
        self.stops.get(start..end).unwrap_or(&[])
    }

    /// The glyphs of a run.
    pub fn run_glyphs(&self, desc: &GlyphRunDesc) -> &[GlyphRec] {
        let start = desc.glyph_offset as usize;
        let end = start.saturating_add(desc.glyph_len as usize);
        self.glyphs.get(start..end).unwrap_or(&[])
    }

    /// The source text of a run, if it carries any (D-63).
    pub fn run_text(&self, desc: &GlyphRunDesc) -> Option<SourceText<'_>> {
        if desc.text_offset == NO_REF {
            return None;
        }
        let start = desc.text_offset as usize;
        let bytes = self
            .text
            .get(start..start.checked_add(desc.text_len as usize)?)?;
        // Encoded from a `&str` and re-checked on decode, so this holds; a
        // failure would mean a hand-built record, which reads as no text.
        let text = core::str::from_utf8(bytes).ok()?;
        let start = desc.cluster_offset as usize;
        let clusters = self
            .clusters
            .get(start..start.checked_add(desc.cluster_len as usize)?)?;
        Some(SourceText { text, clusters })
    }

    /// The content tag a `BeginTag` or `EndTag` draw names (D-65), or `None`
    /// for an index this scene does not hold.
    pub fn content_tag(&self, index: u32) -> Option<ContentTag<'_>> {
        let desc = self.content_tags.get(index as usize)?;
        Some(ContentTag {
            role: self.text_run(desc.role),
            id: self.text_run(desc.id),
            alt: self.text_run(desc.alt),
            lang: self.text_run(desc.lang),
        })
    }

    /// A run of `text` as a string; `None` when absent or out of range.
    fn text_run(&self, run: RunRec) -> Option<&str> {
        if run.offset == NO_REF {
            return None;
        }
        let start = run.offset as usize;
        core::str::from_utf8(self.text.get(start..start.checked_add(run.len as usize)?)?).ok()
    }

    /// The raw content-tag records. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn content_tags(&self) -> &[ContentTagDesc] {
        &self.content_tags
    }

    /// A solid paint's colour as it was given: RGB, CMYK or a spot (D-64);
    /// or the colour an uncoloured pattern is painted in (D-105). `None` for
    /// a paint with no colour of its own.
    pub fn paint_color(&self, desc: &PaintDesc) -> Option<PaintColor> {
        let colored = match PaintKind::from_u32(desc.kind)? {
            PaintKind::Solid => true,
            PaintKind::Pattern => self.pattern(PatternRef::new(desc.image))?.uncolored,
            _ => false,
        };
        colored.then(|| self.decode_color(desc.color, desc.color_space, desc.print_color))
    }

    /// A gradient stop's colour as it was given.
    pub fn stop_color(&self, stop: &ColorStopRec) -> PaintColor {
        self.decode_color(stop.color, stop.color_space, stop.print_color)
    }

    /// The name of a spot colour, or `None` for a handle this scene did not
    /// intern.
    pub fn spot_name(&self, spot: SpotRef) -> Option<&str> {
        let run = self.spots.get(spot.get()?)?;
        let start = run.offset as usize;
        core::str::from_utf8(self.text.get(start..start.checked_add(run.len as usize)?)?).ok()
    }

    /// How a draw overprints, if it does (D-76).
    pub fn draw_overprint(tag: &DrawTag) -> Option<OverprintMode> {
        if tag.flags & FLAG_OVERPRINT == 0 {
            None
        } else if tag.flags & FLAG_OVERPRINT_NONZERO != 0 {
            Some(OverprintMode::Nonzero)
        } else {
            Some(OverprintMode::Standard)
        }
    }

    /// Rebuilds a [`PaintColor`] from a record's RGB slot and print index.
    fn decode_color(&self, rgba: [f32; 4], space: u32, print: u32) -> PaintColor {
        let rgb = ProcessColor::Rgb(color_from_record(rgba, space));
        let Some(desc) = (print != NO_REF)
            .then(|| self.print_colors.get(print as usize))
            .flatten()
        else {
            return PaintColor::Process(rgb);
        };
        let [c, m, y, k, a] = desc.cmyk;
        let cmyk = ProcessColor::Cmyk(Cmyk { c, m, y, k, a });
        match desc.kind {
            PRINT_SPOT => PaintColor::Spot {
                spot: SpotRef::new(desc.spot),
                tint: desc.tint,
                alternate: if desc.alternate == ALTERNATE_CMYK {
                    cmyk
                } else {
                    rgb
                },
            },
            _ => PaintColor::Process(cmyk),
        }
    }

    /// The raw print-colour records. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn print_colors(&self) -> &[PrintColorDesc] {
        &self.print_colors
    }

    /// The raw spot-name runs. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn spots(&self) -> &[RunRec] {
        &self.spots
    }

    /// The raw text buffer. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn text_data(&self) -> &[u8] {
        &self.text
    }

    /// The raw cluster buffer. Not public API (Doc 02 §8).
    #[doc(hidden)]
    #[inline]
    pub fn cluster_data(&self) -> &[u32] {
        &self.clusters
    }

    /// The variation coordinates of a run.
    pub fn run_variations(&self, desc: &GlyphRunDesc) -> &[f32] {
        let start = desc.variations_offset as usize;
        let end = start.saturating_add(desc.variations_len as usize);
        self.variations.get(start..end).unwrap_or(&[])
    }

    /// The dash pattern of a stroke.
    pub fn stroke_dash(&self, desc: &StrokeDesc) -> &[f32] {
        let start = desc.dash_offset_index as usize;
        let end = start.saturating_add(desc.dash_len as usize);
        self.dash_data.get(start..end).unwrap_or(&[])
    }

    /// A 64-bit content hash over every buffer and the unit.
    ///
    /// Non-cryptographic and deliberately so (Doc 03 §3): this identifies
    /// content for caching, it does not defend against adversarial input.
    /// Two scenes with this hash equal are equal byte for byte in practice.
    pub fn content_hash(&self) -> u64 {
        let mut hasher = FxHasher::default();
        hasher.write_u8(self.unit.to_u8());
        hasher.write_u8(self.blend_space as u8);
        hash_buffer(&mut hasher, &self.tags);
        hash_buffer(&mut hasher, &self.path_data);
        hash_buffer(&mut hasher, &self.path_verbs);
        hash_buffer(&mut hasher, &self.paths);
        hash_buffer(&mut hasher, &self.transforms);
        hash_buffer(&mut hasher, &self.paints);
        hash_buffer(&mut hasher, &self.stops);
        hash_buffer(&mut hasher, &self.stop_runs);
        hash_buffer(&mut hasher, &self.strokes);
        hash_buffer(&mut hasher, &self.dash_data);
        hash_buffer(&mut hasher, &self.glyph_runs);
        hash_buffer(&mut hasher, &self.fonts);
        hash_buffer(&mut hasher, &self.shadows);
        hash_buffer(&mut hasher, &self.patterns);
        hash_buffer(&mut hasher, &self.clip_runs);
        hash_buffer(&mut hasher, &self.drop_shadows);
        hash_buffer(&mut hasher, &self.glyphs);
        hash_buffer(&mut hasher, &self.variations);
        hash_buffer(&mut hasher, &self.variation_runs);
        hash_buffer(&mut hasher, &self.layers);
        hash_buffer(&mut hasher, &self.node_hashes);
        hash_buffer(&mut hasher, &self.node_descs);
        hash_buffer(&mut hasher, &self.text);
        hash_buffer(&mut hasher, &self.clusters);
        hash_buffer(&mut hasher, &self.print_colors);
        hash_buffer(&mut hasher, &self.spots);
        hash_buffer(&mut hasher, &self.content_tags);
        hasher.finish()
    }
}

/// Hashes a buffer's encoded bytes as one run, exactly as the serialiser
/// writes them.
fn hash_buffer<T: Record>(hasher: &mut FxHasher, items: &[T]) {
    let mut sink = HashSink::new(hasher);
    T::encode_all(items, &mut sink);
    sink.finish();
}

/// The primitive a path record says it is (Doc 02 §3).
pub(crate) fn path_shape(desc: &PathDesc) -> PathShape {
    let [x0, y0, x1, y1] = desc.bounds;
    let bounds = Rect::new(x0, y0, x1, y1);
    match ShapeKind::from_u32(desc.shape) {
        Some(ShapeKind::Rect) => PathShape::Rect(bounds),
        Some(ShapeKind::RoundedRect) => {
            let [tl, tr, br, bl] = desc.radii;
            PathShape::RoundedRect(bounds, otf_2d_engine_geom::RectRadii::new(tl, tr, br, bl))
        }
        _ => PathShape::General,
    }
}

#[inline]
fn encode_verb(verb: PathVerb) -> u8 {
    match verb {
        PathVerb::MoveTo => 0,
        PathVerb::LineTo => 1,
        PathVerb::QuadTo => 2,
        PathVerb::CurveTo => 3,
        PathVerb::ClosePath => 4,
    }
}

#[inline]
pub(crate) fn decode_verb(v: u8) -> PathVerb {
    match v {
        0 => PathVerb::MoveTo,
        1 => PathVerb::LineTo,
        2 => PathVerb::QuadTo,
        3 => PathVerb::CurveTo,
        _ => PathVerb::ClosePath,
    }
}

// ---------------------------------------------------------------- encoding

/// Raw, unvalidated arena appends.
///
/// `SceneBuilder` (T1.4) is the validating front door and the only thing
/// consumers should use. These are public because the raster and cache crates
/// build scenes in tests and benchmarks, but the encoding format is explicitly
/// not part of the stable API (Doc 02 §8).
#[doc(hidden)]
impl Scene {
    /// Appends an affine, reusing a recent identical entry when there is one.
    pub fn encode_transform(&mut self, affine: Affine) -> TransformRef {
        let rec = TransformRec(affine.as_coefficients());
        let start = self.transforms.len().saturating_sub(INTERN_WINDOW);
        for (offset, existing) in self.transforms[start..].iter().enumerate() {
            if *existing == rec {
                return TransformRef::new((start + offset) as u32);
            }
        }
        self.transforms.push(rec);
        TransformRef::new((self.transforms.len() - 1) as u32)
    }

    /// Appends a run of gradient stops and returns a handle to the run.
    ///
    /// The handle indexes `stop_runs`, not `stops`, so it carries its own
    /// length: a caller can never pair a handle with the wrong count.
    pub fn encode_stops(&mut self, stops: &[ColorStop]) -> StopsRef {
        let offset = self.stops.len() as u32;
        for stop in stops {
            let (color, color_space, print_color) = self.encode_color(stop.color);
            self.stops.push(ColorStopRec {
                offset: stop.offset,
                color,
                color_space,
                print_color,
            });
        }
        self.stop_runs.push(RunRec {
            offset,
            len: stops.len() as u32,
        });
        StopsRef::new((self.stop_runs.len() - 1) as u32)
    }

    /// Appends variable-font axis coordinates and returns a handle to the run.
    pub fn encode_variations(&mut self, coords: &[f32]) -> VariationsRef {
        if coords.is_empty() {
            return VariationsRef::NONE;
        }
        let offset = self.variations.len() as u32;
        self.variations.extend_from_slice(coords);
        self.variation_runs.push(RunRec {
            offset,
            len: coords.len() as u32,
        });
        VariationsRef::new((self.variation_runs.len() - 1) as u32)
    }

    /// Appends a path's verbs, points, bounds and shape hint.
    pub fn encode_path(&mut self, path: &Path) -> PathRef {
        let verb_offset = self.path_verbs.len() as u32;
        self.path_verbs
            .extend(path.verbs().iter().map(|&v| encode_verb(v)));
        let point_offset = self.path_data.len() as u32;
        for p in path.points() {
            self.path_data.push(p.x);
            self.path_data.push(p.y);
        }

        let bounds = path.control_bounds();
        let (shape, radii) = match path.shape() {
            PathShape::General => (ShapeKind::General, [0.0; 4]),
            PathShape::Rect(_) => (ShapeKind::Rect, [0.0; 4]),
            PathShape::RoundedRect(_, r) => (
                ShapeKind::RoundedRect,
                [r.top_left, r.top_right, r.bottom_right, r.bottom_left],
            ),
        };

        self.paths.push(PathDesc {
            bounds: [bounds.x0, bounds.y0, bounds.x1, bounds.y1],
            radii,
            verb_offset,
            verb_len: self.path_verbs.len() as u32 - verb_offset,
            point_offset,
            point_len: self.path_data.len() as u32 - point_offset,
            shape: shape.to_u32(),
            reserved: 0,
        });
        PathRef::new((self.paths.len() - 1) as u32)
    }

    /// Interns a spot colour name: the same name gives the same handle.
    ///
    /// A linear scan rather than a map, so interning allocates nothing once
    /// the buffers have grown (I-9); a document names a handful of spots.
    pub fn encode_spot(&mut self, name: &str) -> SpotRef {
        let bytes = name.as_bytes();
        for (index, run) in self.spots.iter().enumerate() {
            let start = run.offset as usize;
            if self.text.get(start..start + run.len as usize) == Some(bytes) {
                return SpotRef::new(index as u32);
            }
        }
        let offset = self.text.len() as u32;
        self.text.extend_from_slice(bytes);
        self.spots.push(RunRec {
            offset,
            len: bytes.len() as u32,
        });
        SpotRef::new((self.spots.len() - 1) as u32)
    }

    /// Splits a paint colour into the record fields: RGB (premultiplied,
    /// linear) in the colour slot, CMYK and spots in a print record.
    fn encode_color(&mut self, color: PaintColor) -> ([f32; 4], u32, u32) {
        let (rgb, print) = match color {
            PaintColor::Process(ProcessColor::Rgb(rgb)) => return split_rgb(rgb, NO_REF),
            PaintColor::Process(ProcessColor::Cmyk(cmyk)) => (
                None,
                PrintColorDesc {
                    kind: PRINT_CMYK,
                    spot: NO_REF,
                    tint: 0.0,
                    alternate: ALTERNATE_RGB,
                    cmyk: cmyk_array(cmyk),
                },
            ),
            PaintColor::Spot {
                spot,
                tint,
                alternate,
            } => {
                let (rgb, alternate, cmyk) = match alternate {
                    ProcessColor::Rgb(rgb) => (Some(rgb), ALTERNATE_RGB, [0.0; 5]),
                    ProcessColor::Cmyk(cmyk) => (None, ALTERNATE_CMYK, cmyk_array(cmyk)),
                };
                (
                    rgb,
                    PrintColorDesc {
                        kind: PRINT_SPOT,
                        spot: spot.index(),
                        tint,
                        alternate,
                        cmyk,
                    },
                )
            }
        };
        let start = self.print_colors.len().saturating_sub(INTERN_WINDOW);
        let index = match self.print_colors[start..].iter().position(|p| *p == print) {
            Some(offset) => start + offset,
            None => {
                self.print_colors.push(print);
                self.print_colors.len() - 1
            }
        };
        match rgb {
            Some(rgb) => split_rgb(rgb, index as u32),
            None => ([0.0; 4], color_space_to_u32(ColorSpace::Srgb), index as u32),
        }
    }

    /// Marks the most recent draw as overprinting (D-76).
    pub(crate) fn mark_overprint(&mut self, mode: Option<OverprintMode>) {
        let Some(mode) = mode else { return };
        if let Some(tag) = self.tags.last_mut() {
            tag.flags |= FLAG_OVERPRINT;
            if mode == OverprintMode::Nonzero {
                tag.flags |= FLAG_OVERPRINT_NONZERO;
            }
        }
    }

    /// Appends a paint, reusing a recent identical entry when there is one.
    ///
    /// A gradient's [`StopsRef`] is resolved against `stop_runs` here. A handle
    /// that names no run — only constructible through the raw
    /// [`StopsRef::new`], which is not how consumers build scenes — resolves to
    /// an empty run rather than an out-of-range one.
    pub fn encode_paint(&mut self, paint: &Paint) -> PaintRef {
        let run = |scene: &Self, handle: StopsRef| {
            handle
                .get()
                .and_then(|i| scene.stop_runs.get(i))
                .copied()
                .unwrap_or_default()
        };
        let desc = match *paint {
            Paint::Solid(color) => {
                let (color, color_space, print_color) = self.encode_color(color);
                PaintDesc {
                    kind: PaintKind::Solid.to_u32(),
                    mode: 0,
                    color_space,
                    flags: 0,
                    color,
                    geometry: [0.0; 6],
                    stops_offset: 0,
                    stops_len: 0,
                    image: NO_REF,
                    transform: NO_REF,
                    print_color,
                    reserved: 0,
                }
            }
            Paint::LinearGradient {
                start,
                end,
                stops,
                extend,
            } => PaintDesc {
                kind: PaintKind::LinearGradient.to_u32(),
                mode: extend as u32,
                color_space: color_space_to_u32(ColorSpace::Srgb),
                flags: 0,
                color: [0.0; 4],
                geometry: [start.x, start.y, end.x, end.y, 0.0, 0.0],
                stops_offset: run(self, stops).offset,
                stops_len: run(self, stops).len,
                image: NO_REF,
                transform: NO_REF,
                print_color: NO_REF,
                reserved: 0,
            },
            Paint::RadialGradient {
                center,
                radius,
                focal,
                stops,
                extend,
            } => {
                let f = focal.unwrap_or(center);
                PaintDesc {
                    kind: PaintKind::RadialGradient.to_u32(),
                    mode: extend as u32,
                    color_space: color_space_to_u32(ColorSpace::Srgb),
                    flags: if focal.is_some() {
                        PAINT_FLAG_HAS_FOCAL
                    } else {
                        0
                    },
                    color: [0.0; 4],
                    geometry: [center.x, center.y, radius, f.x, f.y, 0.0],
                    stops_offset: run(self, stops).offset,
                    stops_len: run(self, stops).len,
                    image: NO_REF,
                    transform: NO_REF,
                    print_color: NO_REF,
                    reserved: 0,
                }
            }
            Paint::ConicGradient {
                center,
                start_angle,
                turns,
                stops,
                extend,
            } => PaintDesc {
                kind: PaintKind::ConicGradient.to_u32(),
                mode: extend as u32,
                color_space: color_space_to_u32(ColorSpace::Srgb),
                flags: 0,
                color: [0.0; 4],
                geometry: [center.x, center.y, start_angle, turns.0, turns.1, 0.0],
                stops_offset: run(self, stops).offset,
                stops_len: run(self, stops).len,
                image: NO_REF,
                transform: NO_REF,
                print_color: NO_REF,
                reserved: 0,
            },
            Paint::Image {
                image,
                sampling,
                transform,
            } => PaintDesc {
                kind: PaintKind::Image.to_u32(),
                mode: sampling as u32,
                color_space: color_space_to_u32(ColorSpace::Srgb),
                flags: 0,
                color: [0.0; 4],
                geometry: [0.0; 6],
                stops_offset: 0,
                stops_len: 0,
                image: image.index(),
                transform: transform.index(),
                print_color: NO_REF,
                reserved: 0,
            },
            Paint::Pattern {
                pattern,
                transform,
                color,
            } => {
                let (color, color_space, print_color) = match color {
                    Some(color) => self.encode_color(color),
                    None => ([0.0; 4], color_space_to_u32(ColorSpace::Srgb), NO_REF),
                };
                PaintDesc {
                    kind: PaintKind::Pattern.to_u32(),
                    mode: 0,
                    color_space,
                    flags: 0,
                    color,
                    geometry: [0.0; 6],
                    stops_offset: 0,
                    stops_len: 0,
                    image: pattern.index(),
                    transform: transform.index(),
                    print_color,
                    reserved: 0,
                }
            }
        };

        let start = self.paints.len().saturating_sub(INTERN_WINDOW);
        for (offset, existing) in self.paints[start..].iter().enumerate() {
            if *existing == desc {
                return PaintRef::new((start + offset) as u32);
            }
        }
        self.paints.push(desc);
        PaintRef::new((self.paints.len() - 1) as u32)
    }

    /// Appends a stroke style and its dash pattern.
    pub fn encode_stroke(&mut self, style: &StrokeStyle) -> StrokeRef {
        let (dash_offset_index, dash_len, dash_offset) = match &style.dash {
            Some(dash) if !dash.is_degenerate() => {
                let start = self.dash_data.len() as u32;
                self.dash_data.extend_from_slice(&dash.pattern);
                (start, dash.pattern.len() as u32, dash.offset)
            }
            _ => (0, 0, 0.0),
        };
        let (join, miter_limit) = match style.join {
            Join::Miter { limit } => (JOIN_MITER, limit),
            Join::Round => (JOIN_ROUND, 0.0),
            Join::Bevel => (JOIN_BEVEL, 0.0),
        };
        self.strokes.push(StrokeDesc {
            width: style.width,
            miter_limit,
            join,
            start_cap: style.start_cap as u32,
            end_cap: style.end_cap as u32,
            dash_offset,
            dash_offset_index,
            dash_len,
        });
        StrokeRef::new((self.strokes.len() - 1) as u32)
    }

    /// Appends a glyph run.
    pub fn encode_glyph_run(
        &mut self,
        font: FontRef,
        size: f32,
        glyphs: &[Glyph],
        options: &GlyphOptions,
        source: Option<SourceText<'_>>,
    ) -> GlyphRunRef {
        let glyph_offset = self.glyphs.len() as u32;
        self.glyphs.extend(glyphs.iter().map(|g| GlyphRec {
            id: g.id,
            x: g.x,
            y: g.y,
        }));
        let variations = options
            .variations
            .get()
            .and_then(|i| self.variation_runs.get(i))
            .copied()
            .unwrap_or_default();
        let (text_offset, text_len, cluster_offset, cluster_len) = match source {
            Some(source) => {
                let text_offset = self.text.len() as u32;
                self.text.extend_from_slice(source.text.as_bytes());
                let cluster_offset = self.clusters.len() as u32;
                self.clusters.extend_from_slice(source.clusters);
                (
                    text_offset,
                    source.text.len() as u32,
                    cluster_offset,
                    source.clusters.len() as u32,
                )
            }
            None => (NO_REF, 0, 0, 0),
        };
        self.glyph_runs.push(GlyphRunDesc {
            font: font.index(),
            size,
            glyph_offset,
            glyph_len: glyphs.len() as u32,
            variations_offset: variations.offset,
            variations_len: variations.len,
            synthetic_bold: options.synthetic_bold,
            synthetic_skew: options.synthetic_skew,
            hinting: options.hinting as u32,
            text_offset,
            text_len,
            cluster_offset,
            cluster_len,
            mode: TextRenderMode::Fill as u32,
            stroke: NO_REF,
            stroke_paint: NO_REF,
            letter_spacing: 0.0,
            letter_spacing_known: 0,
        });
        GlyphRunRef::new((self.glyph_runs.len() - 1) as u32)
    }

    /// Records the letter spacing in `run`'s positions (D-121).
    pub(crate) fn set_run_letter_spacing(&mut self, run: GlyphRunRef, spacing: Option<f32>) {
        if let Some(desc) = self.glyph_runs.get_mut(run.index() as usize) {
            desc.letter_spacing = spacing.unwrap_or(0.0);
            desc.letter_spacing_known = u32::from(spacing.is_some());
        }
    }

    /// Sets what `run` does with its glyphs (D-106), and the stroke of a mode
    /// that strokes.
    pub(crate) fn set_run_mode(
        &mut self,
        run: GlyphRunRef,
        mode: TextRenderMode,
        stroke: Option<(&StrokeStyle, &Paint)>,
    ) {
        let (stroke, stroke_paint) = match stroke {
            Some((style, paint)) => (
                self.encode_stroke(style).index(),
                self.encode_paint(paint).index(),
            ),
            None => (NO_REF, NO_REF),
        };
        if let Some(desc) = run.get().and_then(|i| self.glyph_runs.get_mut(i)) {
            desc.mode = mode as u32;
            desc.stroke = stroke;
            desc.stroke_paint = stroke_paint;
        }
    }

    /// Appends a fill command.
    pub fn encode_fill(
        &mut self,
        rule: FillRule,
        transform: TransformRef,
        paint: PaintRef,
        path: PathRef,
    ) {
        self.tags.push(DrawTag {
            kind: DrawKind::Fill.to_u8(),
            flags: if rule == FillRule::EvenOdd {
                FLAG_EVEN_ODD
            } else {
                0
            },
            reserved: 0,
            transform: transform.index(),
            paint: paint.index(),
            payload: path.index(),
            aux: NO_REF,
        });
    }

    /// Appends a stroke command.
    pub fn encode_stroke_draw(
        &mut self,
        style: StrokeRef,
        transform: TransformRef,
        paint: PaintRef,
        path: PathRef,
    ) {
        self.tags.push(DrawTag {
            kind: DrawKind::Stroke.to_u8(),
            flags: 0,
            reserved: 0,
            transform: transform.index(),
            paint: paint.index(),
            payload: path.index(),
            aux: style.index(),
        });
    }

    /// Appends a glyph-run command.
    pub fn encode_glyphs(&mut self, run: GlyphRunRef, transform: TransformRef, paint: PaintRef) {
        self.tags.push(DrawTag {
            kind: DrawKind::Glyphs.to_u8(),
            flags: 0,
            reserved: 0,
            transform: transform.index(),
            paint: paint.index(),
            payload: run.index(),
            aux: NO_REF,
        });
    }

    /// Appends an image command. `alpha` rides in the paint's colour slot.
    pub fn encode_image(
        &mut self,
        image: ImageRef,
        transform: TransformRef,
        sampling: Sampling,
        alpha: f32,
    ) {
        let paint = self.encode_paint(&Paint::Image {
            image,
            sampling,
            transform,
        });
        // Alpha travels as a premultiplied white so the fine loop needs no
        // separate per-draw opacity field.
        self.paints[paint.index() as usize].color = [alpha, alpha, alpha, alpha];
        self.tags.push(DrawTag {
            kind: DrawKind::Image.to_u8(),
            flags: 0,
            reserved: 0,
            transform: transform.index(),
            paint: paint.index(),
            payload: image.index(),
            aux: NO_REF,
        });
    }

    /// Appends a box shadow drawn under `transform` in `paint`, a solid
    /// colour (D-99).
    pub fn encode_shadow(&mut self, shadow: &BoxShadow, transform: TransformRef, paint: PaintRef) {
        let r = shadow.rect;
        self.shadows.push(ShadowDesc {
            rect: [r.x0, r.y0, r.x1, r.y1],
            radii: shadow.radii.to_array(),
            offset: [shadow.offset.x, shadow.offset.y],
            blur: shadow.blur,
            spread: shadow.spread,
            flags: if shadow.inset { SHADOW_INSET } else { 0 },
            reserved: 0,
        });
        self.tags.push(DrawTag {
            kind: DrawKind::Shadow.to_u8(),
            flags: 0,
            reserved: 0,
            transform: transform.index(),
            paint: paint.index(),
            payload: (self.shadows.len() - 1) as u32,
            aux: NO_REF,
        });
    }

    /// Begins a tiling pattern's content (D-105), returning its index.
    pub fn encode_begin_pattern(&mut self, tiling: &Tiling) -> u32 {
        let index = self.patterns.len() as u32;
        self.patterns.push(PatternDesc {
            rect: [
                tiling.rect.x0,
                tiling.rect.y0,
                tiling.rect.x1,
                tiling.rect.y1,
            ],
            step: [tiling.x_step, tiling.y_step],
            begin_tag: self.tags.len() as u32,
            end_tag: NO_REF,
            flags: if tiling.uncolored {
                PATTERN_UNCOLORED
            } else {
                0
            },
            depth: 1,
        });
        self.push_tag_marker(DrawKind::BeginPattern, index);
        index
    }

    /// Ends the pattern at `index`, whose content is painted with patterns
    /// at most `uses` deep.
    pub fn encode_end_pattern(&mut self, index: u32, uses: u32) {
        let end_tag = self.tags.len() as u32;
        if let Some(desc) = self.patterns.get_mut(index as usize) {
            desc.end_tag = end_tag;
            desc.depth = uses + 1;
        }
        self.push_tag_marker(DrawKind::EndPattern, index);
    }

    /// Opens a layer, returning its index in the layer arena.
    pub fn encode_push_layer(
        &mut self,
        blend: BlendMode,
        alpha: f32,
        transform: TransformRef,
        clip: PathRef,
    ) -> u32 {
        self.encode_push_layer_with(
            &LayerOptions {
                blend,
                alpha,
                ..LayerOptions::default()
            },
            transform,
            clip,
        )
    }

    /// The same, with every option a layer has.
    pub fn encode_push_layer_with(
        &mut self,
        options: &LayerOptions,
        transform: TransformRef,
        clip: PathRef,
    ) -> u32 {
        let push_tag = self.tags.len() as u32;
        let layer = self.layers.len() as u32;
        self.layers.push(LayerDesc {
            blend: options.blend as u32,
            alpha: options.alpha,
            clip_path: clip.index(),
            transform: transform.index(),
            push_tag,
            pop_tag: NO_REF,
            flags: options.flags(),
            text_clip: 0,
            text_clip_len: 0,
            drop_shadows: 0,
            drop_shadows_len: 0,
        });
        self.tags.push(DrawTag {
            kind: DrawKind::PushLayer.to_u8(),
            flags: 0,
            reserved: 0,
            transform: transform.index(),
            paint: NO_REF,
            payload: layer,
            aux: NO_REF,
        });
        layer
    }

    /// Gives the layer at `layer` a shadow beneath those it has (D-110).
    /// Called right after the layer is opened.
    pub(crate) fn encode_drop_shadow(&mut self, layer: u32, shadow: &DropShadow) {
        let paint = self.encode_paint(&Paint::Solid(shadow.color)).index();
        let start = self.drop_shadows.len() as u32;
        self.drop_shadows.push(DropShadowDesc {
            offset: [shadow.offset.x, shadow.offset.y],
            sigma: shadow.sigma,
            paint,
            reserved: 0,
        });
        if let Some(desc) = self.layers.get_mut(layer as usize) {
            if desc.drop_shadows_len == 0 {
                desc.drop_shadows = start;
            }
            desc.drop_shadows_len += 1;
            // Its shadows are cast by its own content alone.
            desc.flags |= LAYER_ISOLATED;
        }
    }

    /// Opens a layer that masks the one at `masked` (D-109).
    pub(crate) fn encode_push_mask(&mut self, kind: MaskKind, masked: u32) -> u32 {
        if let Some(desc) = self.layers.get_mut(masked as usize) {
            desc.flags |= LAYER_MASKED;
        }
        let layer = self.encode_push_layer_with(
            &LayerOptions::default(),
            TransformRef::NONE,
            PathRef::NONE,
        );
        if let Some(desc) = self.layers.get_mut(layer as usize) {
            desc.flags = LAYER_ISOLATED | kind.flag();
        }
        layer
    }

    /// Opens a layer clipped to the clipping runs drawn in the innermost
    /// open layer since its last text clip (D-106). `None`, with nothing
    /// encoded, when there are none.
    pub(crate) fn encode_push_text_clip(&mut self) -> Option<u32> {
        let start = self.clip_runs.len();
        let mut at = self.tags.len();
        while let Some(tag) = at.checked_sub(1).and_then(|i| self.tags.get(i)).copied() {
            at -= 1;
            // Back past what is closed, to where the open layer begins.
            let begins = match DrawKind::from_u8(tag.kind) {
                Some(DrawKind::Glyphs) => {
                    let clips = self
                        .glyph_runs
                        .get(tag.payload as usize)
                        .is_some_and(|run| {
                            TextRenderMode::from_u32(run.mode).is_some_and(TextRenderMode::clips)
                        });
                    if clips {
                        self.clip_runs.push(ClipRunDesc {
                            run: tag.payload,
                            transform: tag.transform,
                        });
                    }
                    continue;
                }
                Some(DrawKind::PopLayer) => match self.layers.get(tag.payload as usize) {
                    Some(layer) if layer.text_clip_len == 0 => layer.push_tag,
                    // The runs before it went to that clip.
                    _ => break,
                },
                Some(DrawKind::EndPattern) => match self.patterns.get(tag.payload as usize) {
                    Some(pattern) => pattern.begin_tag,
                    None => break,
                },
                Some(DrawKind::PushLayer | DrawKind::BeginPattern) => break,
                _ => continue,
            };
            at = at.min(begins as usize);
        }
        let len = self.clip_runs.len() - start;
        if len == 0 {
            return None;
        }
        self.clip_runs[start..].reverse();
        let layer = self.encode_push_layer_with(
            &LayerOptions::default(),
            TransformRef::NONE,
            PathRef::NONE,
        );
        if let Some(desc) = self.layers.get_mut(layer as usize) {
            desc.text_clip = start as u32;
            desc.text_clip_len = len as u32;
        }
        Some(layer)
    }

    /// Closes the layer at `layer`, recording where its pop landed.
    pub fn encode_pop_layer(&mut self, layer: u32) {
        let pop_tag = self.tags.len() as u32;
        if let Some(desc) = self.layers.get_mut(layer as usize) {
            desc.pop_tag = pop_tag;
        }
        self.tags.push(DrawTag {
            kind: DrawKind::PopLayer.to_u8(),
            flags: 0,
            reserved: 0,
            transform: NO_REF,
            paint: NO_REF,
            payload: layer,
            aux: NO_REF,
        });
    }

    /// Opens a content tag, returning its index. Never drawn (D-66).
    pub fn encode_begin_tag(&mut self, tag: &ContentTag<'_>) -> u32 {
        let index = self.content_tags.len() as u32;
        let desc = ContentTagDesc {
            role: self.push_text(tag.role),
            id: self.push_text(tag.id),
            alt: self.push_text(tag.alt),
            lang: self.push_text(tag.lang),
        };
        self.content_tags.push(desc);
        self.push_tag_marker(DrawKind::BeginTag, index);
        index
    }

    /// Closes the content tag at `index`.
    pub fn encode_end_tag(&mut self, index: u32) {
        self.push_tag_marker(DrawKind::EndTag, index);
    }

    fn push_text(&mut self, text: Option<&str>) -> RunRec {
        let Some(text) = text else {
            return RunRec {
                offset: NO_REF,
                len: 0,
            };
        };
        let offset = self.text.len() as u32;
        self.text.extend_from_slice(text.as_bytes());
        RunRec {
            offset,
            len: text.len() as u32,
        }
    }

    fn push_tag_marker(&mut self, kind: DrawKind, index: u32) {
        self.tags.push(DrawTag {
            kind: kind.to_u8(),
            flags: 0,
            reserved: 0,
            transform: NO_REF,
            paint: NO_REF,
            payload: index,
            aux: NO_REF,
        });
    }

    /// Opens a reusable subtree, returning its node index.
    ///
    /// Reserved: written from T1.3 so the arena layout can express it, read by
    /// the node cache in M6 (Doc 03 §9). Nothing consumes it before then.
    pub fn encode_push_node(&mut self, id: NodeId, parent: u32) -> u32 {
        self.node_descs.push(NodeDesc {
            id: id.0,
            tag_offset: self.tags.len() as u32,
            tag_len: 0,
            parent,
            reserved: 0,
        });
        self.node_hashes.push(NodeHash::UNSET.0);
        (self.node_descs.len() - 1) as u32
    }

    /// Closes a subtree, recording how many tags it contributed.
    pub fn encode_pop_node(&mut self, node: u32, hash: NodeHash) {
        let tags = self.tags.len() as u32;
        if let Some(desc) = self.node_descs.get_mut(node as usize) {
            desc.tag_len = tags.saturating_sub(desc.tag_offset);
        }
        if let Some(slot) = self.node_hashes.get_mut(node as usize) {
            *slot = hash.0;
        }
    }

    /// The stops behind a handle, or an empty slice for an unknown one.
    pub fn stops_of(&self, handle: StopsRef) -> &[ColorStopRec] {
        let Some(run) = handle.get().and_then(|i| self.stop_runs.get(i)) else {
            return &[];
        };
        let start = run.offset as usize;
        self.stops
            .get(start..start.saturating_add(run.len as usize))
            .unwrap_or(&[])
    }

    /// The variation coordinates behind a handle, or an empty slice: one
    /// value per axis in `fvar` order, in user-space units (D-90).
    pub fn variations_of(&self, handle: VariationsRef) -> &[f32] {
        let Some(run) = handle.get().and_then(|i| self.variation_runs.get(i)) else {
            return &[];
        };
        let start = run.offset as usize;
        self.variations
            .get(start..start.saturating_add(run.len as usize))
            .unwrap_or(&[])
    }

    /// The number of layer records, so a builder can tell whether any are open.
    #[inline]
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }
}

/// `ColorSpace` is `#[non_exhaustive]`, so an unrecognised variant must have a
/// defined encoding rather than a compile error here. sRGB is the safe answer:
/// it is the default and cannot itself be the unrecognised one.
fn color_space_to_u32(space: ColorSpace) -> u32 {
    match space {
        ColorSpace::Srgb => 0,
        ColorSpace::DisplayP3 => 1,
        ColorSpace::Rec2020 => 2,
        _ => 0,
    }
}

/// An RGB colour as the record's colour slot and space, with `print`.
fn split_rgb(rgb: Color, print: u32) -> ([f32; 4], u32, u32) {
    (rgb.to_premul(), color_space_to_u32(rgb.space), print)
}

fn cmyk_array(cmyk: Cmyk) -> [f32; 5] {
    [cmyk.c, cmyk.m, cmyk.y, cmyk.k, cmyk.a]
}

/// Decodes `color_space_to_u32`, falling back to sRGB for unknown values.
pub fn color_space_from_u32(v: u32) -> ColorSpace {
    match v {
        1 => ColorSpace::DisplayP3,
        2 => ColorSpace::Rec2020,
        _ => ColorSpace::Srgb,
    }
}

/// Rebuilds a [`Color`] from a stored premultiplied record.
pub fn color_from_record(rgba: [f32; 4], space: u32) -> Color {
    Color::from_premul_f32(
        rgba[0],
        rgba[1],
        rgba[2],
        rgba[3],
        color_space_from_u32(space),
    )
}
