//! The encoding API (Doc 02 §5).
//!
//! Note what is missing: no `save`, no `restore`, no current point, no current
//! paint, no current transform. Every call carries everything it needs (I-3).
//! A builder holds a mutable borrow of one [`Scene`] and a small fixed-size
//! stack; it never allocates, so a re-encoded frame stays inside I-9.
//!
//! # Validation is total (I-8)
//!
//! Every method returns `Result<(), EncodeError>`, and a scene that encoded
//! without error is guaranteed rasterizable: no mid-render failure, no partial
//! output, no panic. Consumers encode on worker threads, where a panic is
//! expensive and a poisoned scene is worse.
//!
//! Two structural guarantees back that up beyond the per-argument checks:
//!
//! * Layers are balanced unconditionally — dropping a builder with layers
//!   still open closes them. [`SceneBuilder::finish`] reports that it had to,
//!   for consumers that want to know.
//! * Nodes are balanced by the borrow checker: [`NodeScope`] holds the builder
//!   for the length of the subtree and closes the node when it drops.

use core::fmt;
use core::ops::{Deref, DerefMut};

use otf_2d_engine_color::{BlendMode, BlendSpace, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, Path};

use crate::handles::{
    FontRef, ImageRef, NO_REF, NodeHash, NodeId, PatternRef, SpotRef, StopsRef, TransformRef,
    VariationsRef,
};
use crate::records::LAYER_MASKED;
use crate::scene::Scene;
use crate::style::{
    BoxShadow, ColorStop, ContentTag, Dash, DrawOptions, DropShadow, FillRule, FontIdentity, Glyph,
    GlyphOptions, Join, LayerOptions, MaskKind, Paint, PaintColor, Sampling, SourceText,
    StrokeStyle, TextRenderMode, TextRun, Tiling,
};

/// The deepest layer nesting a scene may contain.
///
/// Stage 6 composites layers with a stack of scratch buffers, so depth is a
/// memory cost, not just a counter. Real content nests a handful deep; 256 is
/// far past anything an authoring tool emits and keeps the builder's own stack
/// at a kilobyte, which is what lets it be a fixed-size array and allocate
/// nothing.
pub const MAX_LAYER_DEPTH: u32 = 256;

/// The deepest content tags may nest (D-65).
///
/// Tags cost no raster work, but the builder tracks them in a fixed-size
/// array so it allocates nothing (I-9). Structure trees nest a few levels;
/// 256 is far past any real document.
pub const MAX_TAG_DEPTH: u32 = 256;

/// How deep patterns may nest (D-105): a pattern may be painted with
/// patterns that are not.
///
/// Every use of a pattern may draw its content anew, so work multiplies with
/// each level; two is what real documents use.
pub const MAX_PATTERN_DEPTH: u32 = 2;

/// The most points one path may contribute.
///
/// Arena offsets are `u32` (I-2), so the hard ceiling is `u32::MAX` elements
/// across the whole scene. This per-path limit sits far below it, so a single
/// runaway path is rejected with a clear error long before the arena itself
/// runs out of addressing.
///
/// A megapoint is roughly ten times the largest path real content produces —
/// a detailed map coastline runs to a few tens of thousands — and it is small
/// enough that hitting the limit is cheap to test, which matters more than the
/// exact figure: a limit no test can reach is a limit nothing verifies.
pub const MAX_PATH_POINTS: usize = 1 << 20;

/// The most glyphs one run may contain.
pub const MAX_GLYPHS_PER_RUN: usize = 1 << 20;

/// Why an encode call was refused.
///
/// `#[non_exhaustive]`: adding a rejection reason is not a breaking change,
/// and a consumer that matches exhaustively today would otherwise pin the set
/// forever (Doc 02 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// A coordinate, transform coefficient, colour component, dimension or
    /// alpha was `NaN` or infinite.
    ///
    /// These are rejected rather than clamped because there is no correct
    /// clamp: an infinite coordinate is a bug in the consumer, and silently
    /// picking a finite stand-in hides it until the output looks wrong.
    NonFiniteCoordinate,
    /// [`SceneBuilder::pop_layer`] with no layer open, or
    /// [`SceneBuilder::finish`] with one still open.
    UnbalancedLayer,
    /// Layer nesting exceeded [`MAX_LAYER_DEPTH`].
    LayerDepthExceeded {
        /// The limit that was hit.
        max: u32,
    },
    /// [`SceneBuilder::pop_tag`] with no tag open; a tag and a layer
    /// crossing (a pop that would close one while the other, opened inside
    /// it, is still open); or [`SceneBuilder::finish`] with a tag still open
    /// (D-65).
    UnbalancedTag,
    /// A [`ContentTag`] with neither a role nor an ID. `alt` and `lang`
    /// qualify a tag; alone they are not one.
    EmptyTag,
    /// Tag nesting exceeded [`MAX_TAG_DEPTH`].
    TagDepthExceeded {
        /// The limit that was hit.
        max: u32,
    },
    /// A path exceeded [`MAX_PATH_POINTS`], or a run would push an arena
    /// buffer past the `u32` addressing every handle depends on.
    PathTooLarge {
        /// The number of elements that would still have fit.
        limit: usize,
    },
    /// A glyph run was empty, too long, or carried a non-finite size or
    /// position.
    InvalidGlyphRun,
    /// A glyph run's source text has a cluster count that is neither zero nor
    /// the glyph count, or an offset past the text or inside a UTF-8
    /// sequence (D-63).
    InvalidSourceText,
    /// A CMYK component or alpha, or a spot tint, outside `0..=1`; a spot
    /// name that is empty; or a [`SpotRef`] this scene did not intern (D-64).
    InvalidColor,
    /// A glyph run names a font no [`SceneBuilder::add_font`] identified
    /// (D-97), or the handle is [`NO_REF`].
    UnknownFont(FontRef),
    /// [`SceneBuilder::add_font`] gave a font a face other than the one the
    /// scene already records for it (D-97).
    FontConflict {
        /// The handle.
        font: FontRef,
        /// The face the scene already records for it.
        recorded: FontIdentity,
    },
    /// A [`BoxShadow`] with a non-finite value, an inverted box, or a
    /// negative radius or blur (D-99).
    InvalidShadow,
    /// A [`Tiling`] that is not valid ([`Tiling::is_valid`]); a pattern paint
    /// naming a pattern this scene has not finished; or a colour given for a
    /// coloured pattern, or none for an uncoloured one (D-105).
    InvalidPattern,
    /// Something an uncoloured pattern cannot hold, a gradient, an image or
    /// another pattern; or a content tag in any pattern (D-105).
    InPattern,
    /// [`SceneBuilder::pop_pattern`] with no pattern open, or one crossing a
    /// layer; or [`SceneBuilder::finish`] with a pattern still open.
    UnbalancedPattern,
    /// Patterns painted with patterns, or defined inside each other, past
    /// [`MAX_PATTERN_DEPTH`].
    PatternDepthExceeded {
        /// The limit that was hit.
        max: u32,
    },
    /// A [`TextRun`] with a stroke its mode does not use, or without the one
    /// it needs (D-106).
    InvalidTextStroke,
    /// [`SceneBuilder::push_text_clip`] with no run to clip to (D-106).
    NoTextClip,
    /// [`SceneBuilder::push_mask`] with no layer to mask: none open, a tag or
    /// pattern open inside it, or a mask itself (D-109).
    NoMaskedLayer,
    /// Something drawn or opened in a layer after its mask, which comes last
    /// (D-109).
    AfterMask,
    /// A content tag in a mask, whose content is never shown (D-109).
    InMask,
    /// [`SceneBuilder::set_blend_space`] changed the space after something
    /// was drawn (D-100).
    BlendSpaceTooLate,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFiniteCoordinate => write!(f, "coordinate is not finite"),
            Self::UnbalancedLayer => write!(f, "layer push and pop are unbalanced"),
            Self::LayerDepthExceeded { max } => write!(f, "layer nesting exceeds {max}"),
            Self::UnbalancedTag => write!(f, "content tags and layers do not nest"),
            Self::EmptyTag => write!(f, "content tag has neither a role nor an ID"),
            Self::TagDepthExceeded { max } => write!(f, "content tag nesting exceeds {max}"),
            Self::PathTooLarge { limit } => write!(f, "path exceeds the limit of {limit} elements"),
            Self::InvalidGlyphRun => write!(f, "glyph run is empty or malformed"),
            Self::InvalidSourceText => {
                write!(f, "source text clusters do not match the run or the text")
            }
            Self::InvalidColor => write!(f, "print colour or spot is out of range"),
            Self::UnknownFont(font) => {
                write!(f, "font {font:?} was not added to the scene")
            }
            Self::FontConflict { font, .. } => {
                write!(f, "font {font:?} was already added as another face")
            }
            Self::InvalidPattern => write!(f, "tiling pattern or its paint is invalid"),
            Self::InPattern => write!(f, "content a tiling pattern cannot hold"),
            Self::UnbalancedPattern => write!(f, "patterns and layers do not nest"),
            Self::PatternDepthExceeded { max } => {
                write!(f, "pattern nesting exceeds {max}")
            }
            Self::InvalidTextStroke => {
                write!(f, "a glyph run is stroked exactly when its mode strokes")
            }
            Self::NoTextClip => write!(f, "no text was drawn in a clipping mode"),
            Self::NoMaskedLayer => write!(f, "a mask needs a layer directly around it"),
            Self::AfterMask => write!(f, "a layer's mask is not the last thing in it"),
            Self::InMask => write!(f, "content a mask cannot hold"),
            Self::BlendSpaceTooLate => {
                write!(f, "the blend space was changed after something was drawn")
            }
            Self::InvalidShadow => write!(
                f,
                "box shadow has a non-finite value, an inverted box, or a negative radius or blur"
            ),
        }
    }
}

impl core::error::Error for EncodeError {}

/// Encodes draw commands into a [`Scene`].
///
/// ```
/// use otf_2d_engine_color::Color;
/// use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
/// use otf_2d_engine_scene::{FillRule, Paint, Scene, SceneBuilder};
///
/// let mut scene = Scene::new();
/// let mut builder = SceneBuilder::new(&mut scene);
/// let square = PathBuilder::new().rect(Rect::new(0.0, 0.0, 16.0, 16.0)).build();
/// builder.fill(
///     FillRule::NonZero,
///     Affine::IDENTITY,
///     &Paint::solid(Color::from_srgb8(0, 0, 0, 255)),
///     &square,
/// )?;
/// builder.finish()?;
/// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
/// ```
pub struct SceneBuilder<'a> {
    scene: &'a mut Scene,
    /// Indices of the layers currently open, innermost last. A fixed array
    /// rather than a `Vec`: the builder must not allocate (I-9), and
    /// [`MAX_LAYER_DEPTH`] makes the bound structural.
    open_layers: [u32; MAX_LAYER_DEPTH as usize],
    depth: usize,
    /// Content tags currently open, innermost last, each with the layer
    /// depth it was opened at — which is how crossing is detected.
    open_tags: [OpenTag; MAX_TAG_DEPTH as usize],
    tag_depth: usize,
    /// Patterns being defined, innermost last.
    open_patterns: [OpenPattern; MAX_PATTERN_DEPTH as usize],
    pattern_depth: usize,
    /// The innermost open node, or [`NO_REF`].
    current_node: u32,
    /// How many of the open layers are masks.
    masks: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct OpenPattern {
    index: u32,
    /// Layers and tags open where it began.
    layers: usize,
    tags: usize,
    /// The deepest pattern its content is painted with.
    uses: u32,
    uncolored: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct OpenTag {
    index: u32,
    layers: usize,
}

impl fmt::Debug for SceneBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneBuilder")
            .field("depth", &self.depth)
            .field("tag_depth", &self.tag_depth)
            .field("current_node", &self.current_node)
            .finish_non_exhaustive()
    }
}

impl<'a> SceneBuilder<'a> {
    /// Starts encoding into `scene`, appending to whatever is already there.
    pub fn new(scene: &'a mut Scene) -> SceneBuilder<'a> {
        SceneBuilder {
            scene,
            open_layers: [NO_REF; MAX_LAYER_DEPTH as usize],
            depth: 0,
            open_tags: [OpenTag::default(); MAX_TAG_DEPTH as usize],
            tag_depth: 0,
            open_patterns: [OpenPattern::default(); MAX_PATTERN_DEPTH as usize],
            pattern_depth: 0,
            current_node: NO_REF,
            masks: 0,
        }
    }

    /// Declares where the scene's colours mix (D-100): linear light, the
    /// default and the engine's model, or gamma-encoded sRGB, as CSS,
    /// Canvas 2D and PDF specify. Set once for the whole scene, before
    /// anything is drawn: afterwards it is [`EncodeError::BlendSpaceTooLate`].
    pub fn set_blend_space(&mut self, space: BlendSpace) -> Result<(), EncodeError> {
        if !self.scene.is_empty() && self.scene.blend_space() != space {
            return Err(EncodeError::BlendSpaceTooLate);
        }
        self.scene.set_blend_space(space);
        Ok(())
    }

    /// The scene being built, for inspection mid-encode.
    #[inline]
    pub fn scene(&self) -> &Scene {
        self.scene
    }

    /// How many layers are currently open.
    #[inline]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// How many content tags are currently open.
    #[inline]
    pub fn tag_depth(&self) -> usize {
        self.tag_depth
    }

    /// Closes any layers, tags and patterns still open and reports whether
    /// it had to: [`EncodeError::UnbalancedPattern`] if a pattern was open,
    /// [`EncodeError::UnbalancedLayer`] if a layer was open, otherwise
    /// [`EncodeError::UnbalancedTag`] if a tag was.
    ///
    /// Calling this is optional — dropping the builder does the same closing —
    /// but it is the only way to learn that the consumer's pushes and pops did
    /// not match.
    pub fn finish(mut self) -> Result<(), EncodeError> {
        let (layers, tags, patterns) = self.close_open();
        if patterns {
            return Err(EncodeError::UnbalancedPattern);
        }
        if layers {
            return Err(EncodeError::UnbalancedLayer);
        }
        if tags {
            return Err(EncodeError::UnbalancedTag);
        }
        Ok(())
    }

    /// Closes every open layer, tag and pattern, innermost first, so what is
    /// encoded still nests. Returns whether any of each was open.
    fn close_open(&mut self) -> (bool, bool, bool) {
        let had = (self.depth > 0, self.tag_depth > 0, self.pattern_depth > 0);
        loop {
            if self.innermost_is_pattern() {
                self.pattern_depth -= 1;
                let open = self.open_patterns[self.pattern_depth];
                self.scene.encode_end_pattern(open.index, open.uses);
            } else if self.innermost_is_tag() {
                self.tag_depth -= 1;
                let tag = self.open_tags[self.tag_depth];
                self.scene.encode_end_tag(tag.index);
            } else if self.depth > 0 {
                self.depth -= 1;
                let layer = self.open_layers[self.depth];
                self.scene.encode_pop_layer(layer);
            } else {
                return had;
            }
        }
    }

    /// True when the innermost open scope is a pattern.
    fn innermost_is_pattern(&self) -> bool {
        self.open_pattern()
            .is_some_and(|open| open.layers == self.depth && open.tags == self.tag_depth)
    }

    /// True inside an uncoloured pattern, or one defined in it.
    fn in_stencil(&self) -> bool {
        self.open_patterns[..self.pattern_depth]
            .iter()
            .any(|open| open.uncolored)
    }

    fn open_pattern(&self) -> Option<&OpenPattern> {
        self.open_patterns[..self.pattern_depth].last()
    }

    /// True when the innermost open scope is a tag rather than a layer.
    fn innermost_is_tag(&self) -> bool {
        self.tag_depth > 0 && self.open_tags[self.tag_depth - 1].layers == self.depth
    }

    /// The flags of the innermost open layer; none without one.
    #[inline]
    fn layer_flags(&self) -> u32 {
        self.depth
            .checked_sub(1)
            .and_then(|top| self.scene.layers().get(self.open_layers[top] as usize))
            .map_or(0, |layer| layer.flags)
    }

    /// Refuses content for a layer whose mask is already there.
    #[inline]
    fn check_unmasked(&self) -> Result<(), EncodeError> {
        if self.layer_flags() & LAYER_MASKED != 0 {
            return Err(EncodeError::AfterMask);
        }
        Ok(())
    }

    // ------------------------------------------------------------ interning

    /// Interns a run of gradient stops.
    ///
    /// Gradients name their stops by handle rather than carrying a slice,
    /// because the IR holds no pointers (Doc 02 §4, I-2). Stops must therefore
    /// be interned before the paint that uses them.
    pub fn intern_stops(&mut self, stops: &[ColorStop]) -> Result<StopsRef, EncodeError> {
        for stop in stops {
            if !stop.offset.is_finite() {
                return Err(EncodeError::NonFiniteCoordinate);
            }
            self.check_color(stop.color)?;
        }
        check_room(self.scene.stops().len(), stops.len())?;
        Ok(self.scene.encode_stops(stops))
    }

    /// Interns the transform an image paint places its image with.
    ///
    /// [`Paint::Image`] names it by handle, like gradient stops, because the
    /// IR holds no pointers (I-2). It maps image space — texel `(i, j)`
    /// covers `[i, i+1) × [j, j+1)` — into the space of the path being
    /// filled or stroked, before the draw's own transform (D-85).
    /// [`TransformRef::NONE`] is the identity.
    pub fn intern_transform(&mut self, transform: Affine) -> Result<TransformRef, EncodeError> {
        check_transform(transform)?;
        check_room(self.scene.transforms().len(), 1)?;
        Ok(self.scene.encode_transform(transform))
    }

    /// Interns variable-font axis coordinates for a glyph run (D-90).
    ///
    /// One value per axis, in the order the font's `fvar` table lists its
    /// axes, in the axis's own user-space units — `wght` 700, `wdth` 87.5 —
    /// not normalised to `-1..=1`, and with no tags: the font says which axis
    /// each position is. Axes past the end of `coords` take their defaults,
    /// so an empty slice is the default instance. The scene knows no fonts
    /// and cannot check the count; a consumer that resolves the font — the
    /// PDF writer, the CPU text renderer — refuses a run with more values
    /// than the font has axes. Non-finite values are
    /// [`EncodeError::NonFiniteCoordinate`].
    pub fn intern_variations(&mut self, coords: &[f32]) -> Result<VariationsRef, EncodeError> {
        if coords.iter().any(|c| !c.is_finite()) {
            return Err(EncodeError::NonFiniteCoordinate);
        }
        check_room(self.scene.variations().len(), coords.len())?;
        Ok(self.scene.encode_variations(coords))
    }

    /// Interns a spot colour's name — a separation such as `"PANTONE 185 C"`
    /// — for use in [`PaintColor::Spot`]. The same name gives the same
    /// handle. An empty name is [`EncodeError::InvalidColor`].
    pub fn spot(&mut self, name: &str) -> Result<SpotRef, EncodeError> {
        if name.is_empty() {
            return Err(EncodeError::InvalidColor);
        }
        check_room(self.scene.text_data().len(), name.len())?;
        Ok(self.scene.encode_spot(name))
    }

    // ------------------------------------------------------------ drawing

    /// Fills `path` with `paint`.
    pub fn fill(
        &mut self,
        rule: FillRule,
        transform: Affine,
        paint: &Paint,
        path: &Path,
    ) -> Result<(), EncodeError> {
        self.fill_with(rule, transform, paint, path, &DrawOptions::default())
    }

    /// [`SceneBuilder::fill`] with per-draw options, such as overprint
    /// (D-76).
    pub fn fill_with(
        &mut self,
        rule: FillRule,
        transform: Affine,
        paint: &Paint,
        path: &Path,
        options: &DrawOptions,
    ) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        check_transform(transform)?;
        self.check_paint(paint)?;
        self.check_path(path)?;

        let transform = self.scene.encode_transform(transform);
        let paint = self.scene.encode_paint(paint);
        let path = self.scene.encode_path(path);
        self.scene.encode_fill(rule, transform, paint, path);
        self.scene.mark_overprint(options.overprint);
        Ok(())
    }

    /// Strokes `path` with `paint`.
    ///
    /// A non-positive width is accepted and draws nothing: it is a legitimate
    /// way to switch a stroke off from data, unlike a non-finite width, which
    /// is always a bug.
    pub fn stroke(
        &mut self,
        style: &StrokeStyle,
        transform: Affine,
        paint: &Paint,
        path: &Path,
    ) -> Result<(), EncodeError> {
        self.stroke_with(style, transform, paint, path, &DrawOptions::default())
    }

    /// [`SceneBuilder::stroke`] with per-draw options (D-76).
    pub fn stroke_with(
        &mut self,
        style: &StrokeStyle,
        transform: Affine,
        paint: &Paint,
        path: &Path,
        options: &DrawOptions,
    ) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        check_transform(transform)?;
        self.check_paint(paint)?;
        check_stroke(style)?;
        self.check_path(path)?;
        if let Some(dash) = &style.dash {
            check_room(self.scene.dash_data().len(), dash.pattern.len())?;
        }

        let style = self.scene.encode_stroke(style);
        let transform = self.scene.encode_transform(transform);
        let paint = self.scene.encode_paint(paint);
        let path = self.scene.encode_path(path);
        self.scene.encode_stroke_draw(style, transform, paint, path);
        self.scene.mark_overprint(options.overprint);
        Ok(())
    }

    /// Records which face `font` stands for (D-97): the fingerprint of its
    /// file and its index in the file, as `otf_fonts_core::Font` gives them.
    ///
    /// Call it once for each font before drawing with it; a glyph run that
    /// names a font not added is refused with [`EncodeError::UnknownFont`].
    /// Adding the same face again does nothing, and another face for the
    /// same handle is [`EncodeError::FontConflict`]. Renderers compare the
    /// font they are lent with what is recorded here and refuse a mismatch.
    ///
    /// ```
    /// use otf_2d_engine_scene::{FontIdentity, FontRef, Scene, SceneBuilder};
    ///
    /// let mut scene = Scene::new();
    /// let mut builder = SceneBuilder::new(&mut scene);
    /// // With a font from otf-fonts-core:
    /// // FontIdentity::new(font.fingerprint(), font.index())
    /// builder.add_font(FontRef::new(0), FontIdentity::new(0x1234, 0))?;
    /// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
    /// ```
    pub fn add_font(&mut self, font: FontRef, identity: FontIdentity) -> Result<(), EncodeError> {
        if font.get().is_none() {
            return Err(EncodeError::UnknownFont(font));
        }
        self.scene
            .encode_font(font, identity)
            .map_err(|recorded| EncodeError::FontConflict { font, recorded })
    }

    /// Draws a shaped glyph run.
    ///
    /// 2D-Engine takes glyph indices and positions, never strings: shaping is
    /// the consumer's job (Doc 02 §6). `text` is what the run was shaped
    /// from, carried for vector writers and never drawn (D-63).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glyphs(
        &mut self,
        font: FontRef,
        size: f32,
        transform: Affine,
        paint: &Paint,
        glyphs: &[Glyph],
        options: GlyphOptions,
        text: Option<SourceText<'_>>,
    ) -> Result<(), EncodeError> {
        self.draw_glyphs_with(
            font,
            size,
            transform,
            paint,
            glyphs,
            options,
            text,
            &DrawOptions::default(),
        )
    }

    /// [`SceneBuilder::draw_glyphs`] with per-draw options (D-76).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glyphs_with(
        &mut self,
        font: FontRef,
        size: f32,
        transform: Affine,
        paint: &Paint,
        glyphs: &[Glyph],
        options: GlyphOptions,
        text: Option<SourceText<'_>>,
        draw: &DrawOptions,
    ) -> Result<(), EncodeError> {
        self.draw_text_run(&TextRun {
            font,
            size,
            transform,
            paint,
            glyphs,
            options,
            text,
            letter_spacing: None,
            draw: *draw,
            mode: TextRenderMode::Fill,
            stroke: None,
        })
    }

    /// Draws a glyph run in any of PDF's text rendering modes (D-106):
    /// filled, stroked, both, or not at all, and added to the text clip or
    /// not.
    ///
    /// [`EncodeError::InvalidTextStroke`] unless a stroke is given exactly
    /// when the mode strokes, and [`EncodeError::InvalidGlyphRun`] for a
    /// letter spacing that is not finite.
    pub fn draw_text_run(&mut self, run: &TextRun<'_>) -> Result<(), EncodeError> {
        let TextRun {
            font,
            size,
            transform,
            paint,
            glyphs,
            options,
            text,
            letter_spacing,
            draw,
            mode,
            stroke,
        } = *run;
        if self.scene.font_identity(font).is_none() {
            return Err(EncodeError::UnknownFont(font));
        }
        self.check_unmasked()?;
        check_transform(transform)?;
        self.check_paint(paint)?;
        check_glyph_run(size, glyphs, &options)?;
        if letter_spacing.is_some_and(|spacing| !spacing.is_finite()) {
            return Err(EncodeError::InvalidGlyphRun);
        }
        if mode.strokes() != stroke.is_some() {
            return Err(EncodeError::InvalidTextStroke);
        }
        if let Some((style, paint)) = stroke {
            check_stroke(style)?;
            self.check_paint(paint)?;
        }
        if self.scene.glyphs().len().saturating_add(glyphs.len()) > u32::MAX as usize {
            return Err(EncodeError::InvalidGlyphRun);
        }
        if let Some(source) = text {
            if !source_text_is_valid(source.text, source.clusters, glyphs.len()) {
                return Err(EncodeError::InvalidSourceText);
            }
            check_room(self.scene.text_data().len(), source.text.len())?;
            check_room(self.scene.cluster_data().len(), source.clusters.len())?;
        }

        let transform = self.scene.encode_transform(transform);
        let paint = self.scene.encode_paint(paint);
        let run = self
            .scene
            .encode_glyph_run(font, size, glyphs, &options, text);
        self.scene.set_run_letter_spacing(run, letter_spacing);
        self.scene.set_run_mode(run, mode, stroke);
        self.scene.encode_glyphs(run, transform, paint);
        self.scene.mark_overprint(draw.overprint);
        Ok(())
    }

    /// Draws a box shadow in `color` (D-99): one shadow of a CSS
    /// `box-shadow` list, under `transform`. A box with several shadows
    /// draws each as its own item, the last in CSS's list first.
    ///
    /// [`EncodeError::InvalidShadow`] for a value no shadow can have; a
    /// zero-size box is allowed.
    pub fn box_shadow(
        &mut self,
        shadow: &BoxShadow,
        transform: Affine,
        color: PaintColor,
    ) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        check_transform(transform)?;
        if !shadow.is_valid() {
            return Err(EncodeError::InvalidShadow);
        }
        let paint = Paint::Solid(color);
        self.check_paint(&paint)?;
        let transform = self.scene.encode_transform(transform);
        let paint = self.scene.encode_paint(&paint);
        self.scene.encode_shadow(shadow, transform, paint);
        Ok(())
    }

    /// Draws an image from the caller's registry.
    pub fn draw_image(
        &mut self,
        image: ImageRef,
        transform: Affine,
        sampling: Sampling,
        alpha: f32,
    ) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        check_transform(transform)?;
        if !alpha.is_finite() {
            return Err(EncodeError::NonFiniteCoordinate);
        }
        if self.in_stencil() {
            return Err(EncodeError::InPattern);
        }
        let transform = self.scene.encode_transform(transform);
        self.scene.encode_image(image, transform, sampling, alpha);
        Ok(())
    }

    // ------------------------------------------------------------ layers

    /// Opens a layer. Everything drawn until the matching
    /// [`SceneBuilder::pop_layer`] is composited as a group.
    pub fn push_layer(
        &mut self,
        blend: BlendMode,
        alpha: f32,
        transform: Affine,
        clip: Option<&Path>,
    ) -> Result<(), EncodeError> {
        self.push_layer_with(
            &LayerOptions {
                blend,
                alpha,
                ..LayerOptions::default()
            },
            transform,
            clip,
        )
    }

    /// Opens a layer with every option one has: [`SceneBuilder::push_layer`]
    /// with an isolated or a knockout group.
    pub fn push_layer_with(
        &mut self,
        options: &LayerOptions,
        transform: Affine,
        clip: Option<&Path>,
    ) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        if self.depth >= MAX_LAYER_DEPTH as usize {
            return Err(EncodeError::LayerDepthExceeded {
                max: MAX_LAYER_DEPTH,
            });
        }
        check_transform(transform)?;
        if !options.alpha.is_finite() {
            return Err(EncodeError::NonFiniteCoordinate);
        }
        if let Some(path) = clip {
            self.check_path(path)?;
        }

        let transform_ref = self.scene.encode_transform(transform);
        let clip_ref = match clip {
            Some(path) => self.scene.encode_path(path),
            None => crate::handles::PathRef::NONE,
        };
        let layer = self
            .scene
            .encode_push_layer_with(options, transform_ref, clip_ref);
        self.open_layers[self.depth] = layer;
        self.depth += 1;
        Ok(())
    }

    /// Opens a layer clipped to text (D-106): to the union of the glyphs of
    /// every run drawn in a clipping mode since this layer was opened, or
    /// since its last text clip. Everything until the matching
    /// [`SceneBuilder::pop_layer`] shows only through them. It is what PDF's
    /// `ET` does with text shown in modes 4 to 7, with an explicit end.
    ///
    /// Runs in layers already closed do not count; runs in the enclosing
    /// ones wait for their own clip. [`EncodeError::NoTextClip`] with no such
    /// run.
    pub fn push_text_clip(&mut self) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        if self.depth >= MAX_LAYER_DEPTH as usize {
            return Err(EncodeError::LayerDepthExceeded {
                max: MAX_LAYER_DEPTH,
            });
        }
        let layer = self
            .scene
            .encode_push_text_clip()
            .ok_or(EncodeError::NoTextClip)?;
        self.open_layers[self.depth] = layer;
        self.depth += 1;
        Ok(())
    }

    /// The same, for a layer that casts `shadows` (D-110): CSS's
    /// `drop-shadow()`, and `text-shadow` around a glyph run.
    ///
    /// Each shadow is cast by the layer's finished alpha, its clip and mask
    /// applied, and lies beneath the content; the first is on top, as in
    /// `text-shadow`. It shows past the layer's own `clip`, and not past the
    /// layers around it. The layer's opacity and blend mode then apply to
    /// content and shadows as one. The layer is always isolated. For CSS's
    /// `drop-shadow(a) drop-shadow(b)`, where `b` is cast by `a` too, nest
    /// two layers.
    ///
    /// Offsets and blurs are in the space of `transform`. With no shadows
    /// this is [`SceneBuilder::push_layer_with`].
    /// [`EncodeError::InvalidShadow`] for a length no shadow can have.
    ///
    /// ```
    /// use otf_2d_engine_color::Color;
    /// use otf_2d_engine_geom::{Affine, PathBuilder, Point, Vec2};
    /// use otf_2d_engine_scene::{
    ///     DropShadow, FillRule, LayerOptions, Paint, Scene, SceneBuilder,
    /// };
    ///
    /// let mut scene = Scene::new();
    /// let mut sb = SceneBuilder::new(&mut scene);
    /// let shadow = DropShadow {
    ///     offset: Vec2::new(0.0, 4.0),
    ///     sigma: 3.0,
    ///     ..DropShadow::new(Color::from_srgb8(0, 0, 0, 96))
    /// };
    /// sb.push_layer_with_shadows(&LayerOptions::default(), &[shadow], Affine::IDENTITY, None)?;
    /// let dot = PathBuilder::new().circle(Point::new(32.0, 32.0), 20.0).build();
    /// sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x3366ccff), &dot)?;
    /// sb.pop_layer()?;
    /// sb.finish()?;
    /// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
    /// ```
    pub fn push_layer_with_shadows(
        &mut self,
        options: &LayerOptions,
        shadows: &[DropShadow],
        transform: Affine,
        clip: Option<&Path>,
    ) -> Result<(), EncodeError> {
        for shadow in shadows {
            if !shadow.is_valid() {
                return Err(EncodeError::InvalidShadow);
            }
            self.check_color(shadow.color)?;
        }
        self.push_layer_with(options, transform, clip)?;
        let layer = self.open_layers[self.depth - 1];
        for shadow in shadows {
            self.scene.encode_drop_shadow(layer, shadow);
        }
        Ok(())
    }

    /// Opens a soft mask for the layer directly around it (D-109): PDF's
    /// `SMask`, SVG's `<mask>`. What is drawn until the matching
    /// [`SceneBuilder::pop_layer`] is never shown; its alpha, or how light
    /// it is over black, says how much of the layer shows at each pixel, and
    /// nothing shows where it draws nothing.
    ///
    /// It is the last thing in its layer, drawn in the scene's space like
    /// the rest of it: afterwards the layer can only be closed. The mask is
    /// an isolated group, so blends in it see only the mask. The layer's
    /// shadows are cast by what the mask lets through.
    ///
    /// ```
    /// use otf_2d_engine_color::BlendMode;
    /// use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
    /// use otf_2d_engine_scene::{FillRule, MaskKind, Paint, Scene, SceneBuilder};
    ///
    /// let mut scene = Scene::new();
    /// let mut sb = SceneBuilder::new(&mut scene);
    /// let square = PathBuilder::new().rect(Rect::new(0.0, 0.0, 64.0, 64.0)).build();
    /// let dot = PathBuilder::new().circle(Point::new(32.0, 32.0), 20.0).build();
    /// sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, None)?;
    /// sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x3366ccff), &square)?;
    /// sb.push_mask(MaskKind::Alpha)?;
    /// sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x00000080), &dot)?;
    /// sb.pop_layer()?; // the mask
    /// sb.pop_layer()?; // the layer it masks
    /// sb.finish()?;
    /// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
    /// ```
    pub fn push_mask(&mut self, kind: MaskKind) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        let open = self.open_pattern().map_or(0, |open| open.layers);
        if self.depth == open
            || self.innermost_is_tag()
            || MaskKind::from_flags(self.layer_flags()).is_some()
        {
            return Err(EncodeError::NoMaskedLayer);
        }
        if self.depth >= MAX_LAYER_DEPTH as usize {
            return Err(EncodeError::LayerDepthExceeded {
                max: MAX_LAYER_DEPTH,
            });
        }
        let layer = self
            .scene
            .encode_push_mask(kind, self.open_layers[self.depth - 1]);
        self.open_layers[self.depth] = layer;
        self.depth += 1;
        self.masks += 1;
        Ok(())
    }

    /// Closes the innermost open layer.
    ///
    /// [`EncodeError::UnbalancedTag`] if a tag opened inside it is still
    /// open: tags and layers nest strictly (D-65).
    pub fn pop_layer(&mut self) -> Result<(), EncodeError> {
        // A layer opened outside the pattern being defined is not its to
        // close.
        if self.depth == self.open_pattern().map_or(0, |open| open.layers) {
            return Err(EncodeError::UnbalancedLayer);
        }
        if self.innermost_is_tag() {
            return Err(EncodeError::UnbalancedTag);
        }
        if MaskKind::from_flags(self.layer_flags()).is_some() {
            self.masks -= 1;
        }
        self.depth -= 1;
        self.scene.encode_pop_layer(self.open_layers[self.depth]);
        Ok(())
    }

    // ------------------------------------------------------------ tags

    /// Marks the draws until the matching [`SceneBuilder::pop_tag`] with a
    /// role and/or ID, for vector writers (D-65). Tags nest strictly with
    /// layers and with each other, and are never drawn (D-66).
    pub fn push_tag(&mut self, tag: &ContentTag<'_>) -> Result<(), EncodeError> {
        if !tag.is_named() {
            return Err(EncodeError::EmptyTag);
        }
        if self.pattern_depth > 0 {
            return Err(EncodeError::InPattern);
        }
        if self.masks > 0 {
            return Err(EncodeError::InMask);
        }
        self.check_unmasked()?;
        if self.tag_depth >= MAX_TAG_DEPTH as usize {
            return Err(EncodeError::TagDepthExceeded { max: MAX_TAG_DEPTH });
        }
        let len = [tag.role, tag.id, tag.alt, tag.lang]
            .iter()
            .fold(0usize, |sum, s| sum.saturating_add(s.map_or(0, str::len)));
        check_room(self.scene.text_data().len(), len)?;

        let index = self.scene.encode_begin_tag(tag);
        self.open_tags[self.tag_depth] = OpenTag {
            index,
            layers: self.depth,
        };
        self.tag_depth += 1;
        Ok(())
    }

    /// Closes the innermost open tag.
    ///
    /// [`EncodeError::UnbalancedTag`] with no tag open, or if a layer opened
    /// inside the tag is still open.
    pub fn pop_tag(&mut self) -> Result<(), EncodeError> {
        if self.pattern_depth > 0 || !self.innermost_is_tag() {
            return Err(EncodeError::UnbalancedTag);
        }
        self.tag_depth -= 1;
        self.scene
            .encode_end_tag(self.open_tags[self.tag_depth].index);
        Ok(())
    }

    // ------------------------------------------------------------ patterns

    /// Begins defining a tiling pattern (D-105): everything drawn until the
    /// matching [`SceneBuilder::pop_pattern`] is its content, in pattern
    /// space, and is drawn only where [`Paint::Pattern`] paints with it.
    ///
    /// Patterns may be defined anywhere, inside layers and other patterns
    /// too; layers opened inside one close inside it. Content tags cannot
    /// be used in one: its content stands in many places at once.
    ///
    /// ```
    /// use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
    /// use otf_2d_engine_scene::{FillRule, Paint, Scene, SceneBuilder, Tiling, TransformRef};
    ///
    /// let mut scene = Scene::new();
    /// let mut sb = SceneBuilder::new(&mut scene);
    /// sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0)))?;
    /// let dot = PathBuilder::new().circle(Point::new(4.0, 4.0), 2.0).build();
    /// sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x336699ff), &dot)?;
    /// let dots = Paint::Pattern {
    ///     pattern: sb.pop_pattern()?,
    ///     transform: TransformRef::NONE,
    ///     color: None,
    /// };
    /// let page = PathBuilder::new().rect(Rect::new(0.0, 0.0, 200.0, 100.0)).build();
    /// sb.fill(FillRule::NonZero, Affine::IDENTITY, &dots, &page)?;
    /// sb.finish()?;
    /// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
    /// ```
    pub fn push_pattern(&mut self, tiling: &Tiling) -> Result<(), EncodeError> {
        self.check_unmasked()?;
        if !tiling.is_valid() {
            return Err(EncodeError::InvalidPattern);
        }
        if self.pattern_depth >= MAX_PATTERN_DEPTH as usize {
            return Err(EncodeError::PatternDepthExceeded {
                max: MAX_PATTERN_DEPTH,
            });
        }
        let index = self.scene.encode_begin_pattern(tiling);
        self.open_patterns[self.pattern_depth] = OpenPattern {
            index,
            layers: self.depth,
            tags: self.tag_depth,
            uses: 0,
            uncolored: tiling.uncolored,
        };
        self.pattern_depth += 1;
        Ok(())
    }

    /// Finishes the innermost pattern being defined, for
    /// [`Paint::Pattern`] to name from here on.
    ///
    /// [`EncodeError::UnbalancedPattern`] with none, or if a layer opened
    /// inside it is still open.
    pub fn pop_pattern(&mut self) -> Result<PatternRef, EncodeError> {
        if !self.innermost_is_pattern() {
            return Err(EncodeError::UnbalancedPattern);
        }
        self.pattern_depth -= 1;
        let open = self.open_patterns[self.pattern_depth];
        self.scene.encode_end_pattern(open.index, open.uses);
        Ok(PatternRef::new(open.index))
    }

    /// Checks a pattern paint, and counts its depth against the pattern
    /// being defined.
    fn check_pattern(
        &mut self,
        pattern: PatternRef,
        color: Option<PaintColor>,
    ) -> Result<(), EncodeError> {
        let finished = pattern
            .get()
            .and_then(|i| self.scene.patterns().get(i))
            .filter(|desc| desc.end_tag != NO_REF)
            .copied();
        let (Some(desc), Some(tiling)) = (finished, self.scene.pattern(pattern)) else {
            return Err(EncodeError::InvalidPattern);
        };
        if tiling.uncolored != color.is_some() {
            return Err(EncodeError::InvalidPattern);
        }
        if let Some(color) = color {
            self.check_color(color)?;
        }
        if let Some(open) = self.open_patterns[..self.pattern_depth].last_mut() {
            if desc.depth >= MAX_PATTERN_DEPTH {
                return Err(EncodeError::PatternDepthExceeded {
                    max: MAX_PATTERN_DEPTH,
                });
            }
            open.uses = open.uses.max(desc.depth);
        }
        Ok(())
    }

    // ------------------------------------------------------------ nodes

    /// Opens a reusable subtree with a caller-supplied stable identity
    /// (Doc 03 §3).
    ///
    /// The returned scope *is* the builder for the length of the subtree — it
    /// derefs to one — and closes the node when it drops. That is what makes
    /// an unbalanced node unrepresentable rather than merely discouraged.
    ///
    /// ```
    /// # use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
    /// # use otf_2d_engine_color::Color;
    /// # use otf_2d_engine_scene::{FillRule, NodeId, Paint, Scene, SceneBuilder};
    /// # let mut scene = Scene::new();
    /// # let mut sb = SceneBuilder::new(&mut scene);
    /// # let path = PathBuilder::new().rect(Rect::new(0.0, 0.0, 1.0, 1.0)).build();
    /// if !sb.reuse_node(NodeId(7), Affine::IDENTITY) {
    ///     let mut panel = sb.push_node(NodeId(7));
    ///     panel.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0xff0000ff), &path)?;
    /// }
    /// # Ok::<(), otf_2d_engine_scene::EncodeError>(())
    /// ```
    pub fn push_node(&mut self, id: NodeId) -> NodeScope<'_, 'a> {
        let parent = self.current_node;
        let node = self.scene.encode_push_node(id, parent);
        self.current_node = node;
        NodeScope {
            builder: self,
            node,
            parent,
        }
    }

    /// Reuses a previously encoded subtree instead of re-encoding it.
    ///
    /// Always false until the node cache lands in M6 (Doc 03 §3, §9): the IR
    /// carries the identities and extents from T1.3, but nothing stores the
    /// encoded bytes to copy back yet. Consumers can write the cache-aware
    /// shape now and get the win when the cache arrives.
    pub fn reuse_node(&mut self, _id: NodeId, _transform: Affine) -> bool {
        false
    }

    // ------------------------------------------------------------ checks

    fn check_paint(&mut self, paint: &Paint) -> Result<(), EncodeError> {
        let stencil = self.in_stencil();
        if stencil && !matches!(paint, Paint::Solid(_)) {
            return Err(EncodeError::InPattern);
        }
        let finite = match *paint {
            Paint::Solid(color) => return self.check_color(color),
            Paint::LinearGradient { start, end, .. } => start.is_finite() && end.is_finite(),
            Paint::RadialGradient {
                center,
                radius,
                focal,
                ..
            } => center.is_finite() && radius.is_finite() && focal.is_none_or(|f| f.is_finite()),
            Paint::ConicGradient {
                center,
                start_angle,
                turns,
                ..
            } => [center.x, center.y, start_angle, turns.0, turns.1]
                .iter()
                .all(|v| v.is_finite()),
            Paint::Image { .. } => true,
            Paint::Pattern { pattern, color, .. } => return self.check_pattern(pattern, color),
        };
        if finite {
            Ok(())
        } else {
            Err(EncodeError::NonFiniteCoordinate)
        }
    }

    /// RGB must be finite, as everywhere; CMYK and tints must be in `0..=1`,
    /// and a spot must name one this scene interned.
    fn check_color(&self, color: PaintColor) -> Result<(), EncodeError> {
        let check_process = |process: ProcessColor| match process {
            ProcessColor::Rgb(rgb) if color_is_finite(rgb) => Ok(()),
            ProcessColor::Rgb(_) => Err(EncodeError::NonFiniteCoordinate),
            ProcessColor::Cmyk(cmyk) if cmyk.is_valid() => Ok(()),
            ProcessColor::Cmyk(_) => Err(EncodeError::InvalidColor),
        };
        match color {
            PaintColor::Process(process) => check_process(process),
            PaintColor::Spot {
                spot,
                tint,
                alternate,
            } => {
                let known = spot.get().is_some_and(|i| i < self.scene.spots().len());
                if !known || !(0.0..=1.0).contains(&tint) {
                    return Err(EncodeError::InvalidColor);
                }
                check_process(alternate)
            }
        }
    }

    fn check_path(&self, path: &Path) -> Result<(), EncodeError> {
        if !path.is_finite() {
            return Err(EncodeError::NonFiniteCoordinate);
        }
        let points = path.points().len();
        if points > MAX_PATH_POINTS {
            return Err(EncodeError::PathTooLarge {
                limit: MAX_PATH_POINTS,
            });
        }
        check_room(self.scene.path_data().len(), points * 2)?;
        check_room(self.scene.path_verbs().len(), path.verbs().len())
    }
}

impl Drop for SceneBuilder<'_> {
    /// Closes anything left open, so a `Scene` is balanced even if the
    /// consumer unwound past its `pop_layer` calls. An unbalanced layer stack
    /// reaching stage 6 would be a panic or a leaked scratch buffer; neither
    /// is acceptable under I-8.
    fn drop(&mut self) {
        self.close_open();
    }
}

/// True when the arena can take `extra` more elements without exceeding the
/// `u32` range every handle is expressed in.
fn check_room(current: usize, extra: usize) -> Result<(), EncodeError> {
    let limit = u32::MAX as usize;
    if current.saturating_add(extra) > limit {
        return Err(EncodeError::PathTooLarge {
            limit: limit - current.min(limit),
        });
    }
    Ok(())
}

fn check_transform(affine: Affine) -> Result<(), EncodeError> {
    if affine.is_finite() {
        Ok(())
    } else {
        Err(EncodeError::NonFiniteCoordinate)
    }
}

fn color_is_finite(color: Color) -> bool {
    color.r.is_finite() && color.g.is_finite() && color.b.is_finite() && color.a.is_finite()
}

fn check_stroke(style: &StrokeStyle) -> Result<(), EncodeError> {
    let joins = match style.join {
        Join::Miter { limit } => limit.is_finite(),
        Join::Round | Join::Bevel => true,
    };
    let dashes = match &style.dash {
        Some(Dash { pattern, offset }) => {
            offset.is_finite() && pattern.iter().all(|d| d.is_finite())
        }
        None => true,
    };
    if style.width.is_finite() && joins && dashes {
        Ok(())
    } else {
        Err(EncodeError::NonFiniteCoordinate)
    }
}

fn check_glyph_run(size: f32, glyphs: &[Glyph], options: &GlyphOptions) -> Result<(), EncodeError> {
    if glyphs.is_empty() || glyphs.len() > MAX_GLYPHS_PER_RUN {
        return Err(EncodeError::InvalidGlyphRun);
    }
    if !size.is_finite() || size <= 0.0 {
        return Err(EncodeError::InvalidGlyphRun);
    }
    if !options.synthetic_bold.is_finite() || !options.synthetic_skew.is_finite() {
        return Err(EncodeError::InvalidGlyphRun);
    }
    if glyphs.iter().any(|g| !g.x.is_finite() || !g.y.is_finite()) {
        return Err(EncodeError::InvalidGlyphRun);
    }
    Ok(())
}

/// True when `clusters` can describe a run of `glyphs` glyphs over `text`:
/// none at all, or one per glyph, each the start of a character in the text.
pub(crate) fn source_text_is_valid(text: &str, clusters: &[u32], glyphs: usize) -> bool {
    if !clusters.is_empty() && clusters.len() != glyphs {
        return false;
    }
    clusters.iter().all(|&offset| {
        let offset = offset as usize;
        // Strictly inside: an offset at the end names no character.
        offset < text.len() && text.is_char_boundary(offset)
    })
}

/// An open node. Derefs to the builder that created it, and closes the node
/// when dropped (Doc 03 §3).
#[must_use = "a node closes when its scope drops; dropping it immediately encodes an empty node"]
pub struct NodeScope<'b, 'a> {
    builder: &'b mut SceneBuilder<'a>,
    node: u32,
    parent: u32,
}

impl NodeScope<'_, '_> {
    /// This node's index in the arena.
    #[inline]
    pub fn node(&self) -> u32 {
        self.node
    }
}

impl<'a> Deref for NodeScope<'_, 'a> {
    type Target = SceneBuilder<'a>;

    fn deref(&self) -> &SceneBuilder<'a> {
        self.builder
    }
}

impl<'a> DerefMut for NodeScope<'_, 'a> {
    fn deref_mut(&mut self) -> &mut SceneBuilder<'a> {
        self.builder
    }
}

impl Drop for NodeScope<'_, '_> {
    /// Records the node's extent. The content hash stays
    /// [`NodeHash::UNSET`] until M6: writing a hash the node cache does not
    /// yet define would be a value nothing validates, and a wrong hash in a
    /// cache is a correctness bug rather than a slow path.
    fn drop(&mut self) {
        self.builder
            .scene
            .encode_pop_node(self.node, NodeHash::UNSET);
        self.builder.current_node = self.parent;
    }
}
