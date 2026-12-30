//! Paint, stroke style and glyph types — the value types a consumer passes to
//! the encoder. These are public API (Doc 02 §4, §5, §6); the arena records
//! they encode into are not.

use otf_2d_engine_color::{BlendMode, Cmyk, CmykConversion, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, CornerRadii, Point, Rect, Vec2};

use crate::handles::{
    FontRef, ImageRef, PatternRef, SpotRef, StopsRef, TransformRef, VariationsRef,
};

/// Which points a fill considers inside the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum FillRule {
    /// Non-zero winding. The default, and what most authoring tools mean.
    #[default]
    NonZero = 0,
    /// Even-odd winding.
    EvenOdd = 1,
}

/// What happens outside a gradient's `[0, 1]` parameter range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Extend {
    /// Hold the end stops. The default.
    #[default]
    Pad = 0,
    Repeat = 1,
    Reflect = 2,
}

/// How image pixels are reconstructed between sample points.
///
/// Bicubic and mipmapped sampling are deferred to P5 (Doc 02 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Sampling {
    Nearest = 0,
    #[default]
    Bilinear = 1,
}

/// The colour a solid or a gradient stop paints with (Doc 02 §4).
///
/// RGB, device CMYK, or a named spot colour. CMYK and spots are carried to
/// vector writers as given and converted to RGB only when rasterizing (D-64).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaintColor {
    Process(ProcessColor),
    /// A named separation at a tint. `alternate` is the colour at this tint,
    /// already evaluated by the producer — a PDF tint transform is a function
    /// the engine does not run. It is what the raster path draws.
    Spot {
        spot: SpotRef,
        /// `0..=1`.
        tint: f32,
        alternate: ProcessColor,
    },
}

impl PaintColor {
    /// The colour the raster path draws: RGB as it is, CMYK through `table`
    /// (or the naive formula), a spot as its alternate.
    pub fn to_rgb(self, table: Option<&CmykConversion<'_>>) -> Color {
        self.process().to_rgb(table)
    }

    /// The process colour a rasterizer draws: the colour, or a spot's
    /// alternate.
    pub fn process(self) -> ProcessColor {
        match self {
            PaintColor::Process(process)
            | PaintColor::Spot {
                alternate: process, ..
            } => process,
        }
    }
}

impl From<Color> for PaintColor {
    fn from(color: Color) -> PaintColor {
        PaintColor::Process(ProcessColor::Rgb(color))
    }
}

impl From<Cmyk> for PaintColor {
    fn from(cmyk: Cmyk) -> PaintColor {
        PaintColor::Process(ProcessColor::Cmyk(cmyk))
    }
}

impl From<ProcessColor> for PaintColor {
    fn from(process: ProcessColor) -> PaintColor {
        PaintColor::Process(process)
    }
}

/// One stop in a gradient ramp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStop {
    /// Position along the gradient, normally in `[0, 1]`.
    pub offset: f32,
    /// Any paint colour: a gradient between two CMYK colours reaches a PDF
    /// writer as one.
    pub color: PaintColor,
}

impl ColorStop {
    pub fn new(offset: f32, color: impl Into<PaintColor>) -> Self {
        Self {
            offset,
            color: color.into(),
        }
    }
}

/// What a shape is filled or stroked with.
///
/// Mesh gradients are deferred to P5 (Doc 02 §4). Stops are interned into the scene first, which is why
/// gradients carry a [`StopsRef`] rather than a slice — the IR holds no
/// pointers (I-2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    Solid(PaintColor),
    LinearGradient {
        start: Point,
        end: Point,
        stops: StopsRef,
        extend: Extend,
    },
    RadialGradient {
        center: Point,
        radius: f64,
        /// The focal point for a two-point conical gradient. `None` centres it.
        focal: Option<Point>,
        stops: StopsRef,
        extend: Extend,
    },
    /// Colours swept around a point: CSS's `conic-gradient` (D-118).
    ConicGradient {
        center: Point,
        /// Where the sweep starts and ends, in radians clockwise from
        /// straight up (with y down): CSS's `from <angle>`.
        start_angle: f64,
        /// Where offsets 0 and 1 lie, in turns clockwise from
        /// `start_angle`: `(0.0, 1.0)` is once round. The sweep itself is
        /// always one turn; `extend` says what fills the rest of it. A
        /// `repeating-conic-gradient` whose stops run from 10° to 40° is
        /// `(10.0 / 360.0, 40.0 / 360.0)` with [`Extend::Repeat`].
        turns: (f64, f64),
        stops: StopsRef,
        extend: Extend,
    },
    Image {
        image: ImageRef,
        sampling: Sampling,
        transform: TransformRef,
    },
    /// Repeats a pattern this scene defines (D-105).
    Pattern {
        pattern: PatternRef,
        /// Pattern space into the space of the path being painted, before
        /// the draw's own transform; [`TransformRef::NONE`] is the identity.
        transform: TransformRef,
        /// The colour of an uncoloured pattern; `None` for a coloured one.
        color: Option<PaintColor>,
    },
}

impl Paint {
    /// A solid opaque colour from an `0xRRGGBBAA` literal.
    pub fn hex(rgba: u32) -> Paint {
        Paint::Solid(Color::from_rgba8_hex(rgba).into())
    }

    /// A solid paint of any colour.
    pub fn solid(color: impl Into<PaintColor>) -> Paint {
        Paint::Solid(color.into())
    }

    /// True when this paint covers everything it touches, so anything beneath
    /// it can be skipped. Only solids can answer this without evaluating.
    pub fn is_opaque(&self) -> bool {
        match self {
            Paint::Solid(color) => match color.process() {
                ProcessColor::Rgb(c) => c.is_opaque(),
                ProcessColor::Cmyk(c) => c.a >= 1.0,
            },
            _ => false,
        }
    }
}

/// Marks a stretch of draws with a structure role and/or a stable ID, for
/// vector writers: tagged PDF structure, SVG element IDs (D-65). Never drawn.
///
/// A tag needs a `role` or an `id` that is non-empty; `alt` and `lang`
/// qualify one and are not one on their own. Every field is carried exactly
/// as given — an empty `alt` is how tagged PDF marks a figure decorative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct ContentTag<'t> {
    /// Structure role, e.g. `"P"`, `"H1"`, `"Figure"`, `"Artifact"`. Not
    /// interpreted here.
    pub role: Option<&'t str>,
    /// Stable identifier, e.g. an SVG element `id`.
    pub id: Option<&'t str>,
    /// Alternate text, e.g. PDF `/Alt` on a figure, SVG `<title>` (D-68).
    pub alt: Option<&'t str>,
    /// BCP 47 language tag, e.g. `"ta-IN"`, where it differs from the
    /// document's.
    pub lang: Option<&'t str>,
}

impl<'t> ContentTag<'t> {
    /// A tag with a structure role.
    pub const fn role(role: &'t str) -> ContentTag<'t> {
        ContentTag {
            role: Some(role),
            id: None,
            alt: None,
            lang: None,
        }
    }

    /// A tag with an identifier.
    pub const fn id(id: &'t str) -> ContentTag<'t> {
        ContentTag {
            role: None,
            id: Some(id),
            alt: None,
            lang: None,
        }
    }

    /// The same tag, with an identifier.
    pub const fn with_id(mut self, id: &'t str) -> ContentTag<'t> {
        self.id = Some(id);
        self
    }

    /// The same tag, with alternate text.
    pub const fn with_alt(mut self, alt: &'t str) -> ContentTag<'t> {
        self.alt = Some(alt);
        self
    }

    /// The same tag, with a language.
    pub const fn with_lang(mut self, lang: &'t str) -> ContentTag<'t> {
        self.lang = Some(lang);
        self
    }

    /// True when the tag names something: a non-empty role or ID.
    pub fn is_named(&self) -> bool {
        self.role.is_some_and(|r| !r.is_empty()) || self.id.is_some_and(|i| !i.is_empty())
    }
}

/// How a draw overprints (D-76). Carried to vector writers and ignored when
/// rasterizing; simulating it is Q-11.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverprintMode {
    /// PDF `OPM 0`: every colorant of the paint knocks out what is beneath.
    Standard,
    /// PDF `OPM 1`: a CMYK component of zero leaves what is beneath it.
    Nonzero,
}

/// Per-draw attributes beyond geometry and paint.
///
/// Arguments, not builder state (I-3): each `*_with` draw call takes its own.
/// `#[non_exhaustive]`, so a field can be added without breaking anyone;
/// start from `DrawOptions::default()` or [`DrawOptions::overprint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DrawOptions {
    /// `None` paints normally.
    pub overprint: Option<OverprintMode>,
}

impl DrawOptions {
    /// Options with overprint set.
    pub fn overprint(mode: OverprintMode) -> DrawOptions {
        DrawOptions {
            overprint: Some(mode),
        }
    }
}

/// How a stroke turns a corner.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Join {
    /// Extend the outer edges until they meet, falling back to a bevel when
    /// the resulting spike exceeds `limit` times the stroke width.
    Miter {
        limit: f32,
    },
    #[default]
    Round,
    Bevel,
}

impl Join {
    /// The CSS and SVG default miter limit.
    pub const DEFAULT_MITER: Join = Join::Miter { limit: 4.0 };
}

/// How a stroke ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Cap {
    /// Stop at the endpoint. The default.
    #[default]
    Butt = 0,
    Round = 1,
    /// Extend by half the stroke width.
    Square = 2,
}

/// Dash lengths, held inline up to [`DashPattern::INLINE`] and on the heap
/// beyond.
///
/// Patterns are nearly always two or four lengths, and a front-end such as a
/// Canvas 2D adapter builds one per call, so the common case allocates
/// nothing. Reads as a slice.
#[derive(Clone)]
pub struct DashPattern(Lengths);

#[derive(Clone)]
enum Lengths {
    Inline {
        len: u8,
        values: [f32; DashPattern::INLINE],
    },
    Heap(alloc::vec::Vec<f32>),
}

impl DashPattern {
    /// Lengths held without allocating.
    pub const INLINE: usize = 4;

    /// Copies `lengths`.
    pub fn from_slice(lengths: &[f32]) -> DashPattern {
        if lengths.len() <= Self::INLINE {
            let mut values = [0.0; Self::INLINE];
            values[..lengths.len()].copy_from_slice(lengths);
            DashPattern(Lengths::Inline {
                len: lengths.len() as u8,
                values,
            })
        } else {
            DashPattern(Lengths::Heap(lengths.to_vec()))
        }
    }

    /// The lengths.
    pub fn as_slice(&self) -> &[f32] {
        match &self.0 {
            Lengths::Inline { len, values } => &values[..*len as usize],
            Lengths::Heap(values) => values,
        }
    }

    /// Whether the lengths are held on the heap.
    pub fn spilled(&self) -> bool {
        matches!(self.0, Lengths::Heap(_))
    }
}

impl Default for DashPattern {
    fn default() -> DashPattern {
        DashPattern::from_slice(&[])
    }
}

impl core::ops::Deref for DashPattern {
    type Target = [f32];

    fn deref(&self) -> &[f32] {
        self.as_slice()
    }
}

impl From<&[f32]> for DashPattern {
    fn from(lengths: &[f32]) -> DashPattern {
        DashPattern::from_slice(lengths)
    }
}

impl PartialEq for DashPattern {
    fn eq(&self, other: &DashPattern) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl core::fmt::Debug for DashPattern {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

/// A dash pattern.
///
/// Dashing is a path-to-path transform applied in stage 3 before offset
/// expansion, never a rasterizer feature (Doc 01 §4, §8).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dash {
    /// Alternating on and off lengths. An odd-length pattern repeats to even.
    pub pattern: DashPattern,
    /// How far into the pattern the first subpath starts.
    pub offset: f32,
}

impl Dash {
    pub fn new(pattern: &[f32], offset: f32) -> Self {
        Self {
            pattern: DashPattern::from_slice(pattern),
            offset,
        }
    }

    /// True when the pattern cannot dash, so the stroke is drawn solid and
    /// the scene stores no pattern: it is empty, a length is negative, or
    /// nothing has length. SVG and Canvas 2D both stroke such a pattern solid.
    /// Non-finite lengths never get this far — the builder rejects them.
    pub fn is_degenerate(&self) -> bool {
        self.pattern.is_empty()
            || self.pattern.iter().any(|&v| v < 0.0)
            || self.pattern.iter().map(|&v| v as f64).sum::<f64>() <= 0.0
    }
}

/// How a path is stroked.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeStyle {
    pub width: f32,
    pub join: Join,
    pub start_cap: Cap,
    pub end_cap: Cap,
    pub dash: Option<Dash>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: 1.0,
            join: Join::DEFAULT_MITER,
            start_cap: Cap::Butt,
            end_cap: Cap::Butt,
            dash: None,
        }
    }
}

impl StrokeStyle {
    /// A stroke of the given width with the CSS defaults for everything else.
    pub fn new(width: f32) -> Self {
        Self {
            width,
            ..Self::default()
        }
    }

    pub fn with_join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }

    /// Sets both caps.
    pub fn with_caps(mut self, cap: Cap) -> Self {
        self.start_cap = cap;
        self.end_cap = cap;
        self
    }

    pub fn with_dash(mut self, dash: Dash) -> Self {
        self.dash = Some(dash);
        self
    }
}

/// A positioned glyph.
///
/// `id` is an index within the font, not a Unicode codepoint: 2D-Engine takes
/// shaped glyph runs and never strings (Doc 02 §6).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Glyph {
    /// Glyph index within the font — *not* a codepoint.
    pub id: u32,
    /// Position in run-local space.
    pub x: f32,
    pub y: f32,
}

impl Glyph {
    pub const fn new(id: u32, x: f32, y: f32) -> Self {
        Self { id, x, y }
    }
}

/// The text a glyph run was shaped from (Doc 02 §6, D-63).
///
/// Carried to vector writers so a PDF made from the scene has searchable,
/// copyable text — the glyph ids alone cannot say which characters they
/// show, least of all in scripts where one glyph stands for several
/// characters or several glyphs for one (Tamil, Devanagari, Arabic). The
/// engine never shapes, measures or reads it, and the raster path ignores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceText<'t> {
    pub text: &'t str,
    /// The byte offset into `text` of each glyph's cluster, one per glyph,
    /// as the shaper emits it — `otf-fonts` does. Offsets need not increase:
    /// right-to-left runs list theirs backwards. Empty means the whole run
    /// maps to the whole text, as PDF `ActualText` does.
    pub clusters: &'t [u32],
}

impl<'t> SourceText<'t> {
    /// Text whose run maps to it whole, with no per-glyph clusters.
    pub const fn whole(text: &'t str) -> Self {
        Self {
            text,
            clusters: &[],
        }
    }

    /// Text with one cluster offset per glyph.
    pub const fn with_clusters(text: &'t str, clusters: &'t [u32]) -> Self {
        Self { text, clusters }
    }
}

/// Outline hinting. v1 supports `None` only (D-05): hinting was removed
/// because HiDPI is universal and the interpreter is a large legacy surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
#[non_exhaustive]
pub enum Hinting {
    #[default]
    None = 0,
}

/// What a glyph run does with its glyphs (D-106): PDF's text rendering
/// modes, `Tr` 0 to 7, whose numbers these are.
///
/// A mode that clips adds the run's glyphs, filled, to the text clip that
/// [`SceneBuilder::push_text_clip`](crate::SceneBuilder::push_text_clip)
/// then draws under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum TextRenderMode {
    /// Fills the glyphs.
    #[default]
    Fill = 0,
    /// Strokes their outlines.
    Stroke = 1,
    /// Fills them, then strokes their outlines on top.
    FillStroke = 2,
    /// Draws nothing. The run is still in the scene for vector writers: the
    /// searchable text over a scanned page.
    Invisible = 3,
    /// Fills, and clips.
    FillClip = 4,
    /// Strokes, and clips.
    StrokeClip = 5,
    /// Fills, strokes, and clips.
    FillStrokeClip = 6,
    /// Draws nothing, and clips.
    Clip = 7,
}

impl TextRenderMode {
    /// Every mode, in PDF's order.
    pub const ALL: [TextRenderMode; 8] = [
        TextRenderMode::Fill,
        TextRenderMode::Stroke,
        TextRenderMode::FillStroke,
        TextRenderMode::Invisible,
        TextRenderMode::FillClip,
        TextRenderMode::StrokeClip,
        TextRenderMode::FillStrokeClip,
        TextRenderMode::Clip,
    ];

    /// The mode PDF numbers `value`.
    pub fn from_u32(value: u32) -> Option<TextRenderMode> {
        Self::ALL.get(value as usize).copied()
    }

    /// Whether it fills the glyphs.
    pub const fn fills(self) -> bool {
        matches!(
            self,
            Self::Fill | Self::FillStroke | Self::FillClip | Self::FillStrokeClip
        )
    }

    /// Whether it strokes their outlines.
    pub const fn strokes(self) -> bool {
        matches!(
            self,
            Self::Stroke | Self::FillStroke | Self::StrokeClip | Self::FillStrokeClip
        )
    }

    /// Whether it adds them to the text clip.
    pub const fn clips(self) -> bool {
        self as u8 >= Self::FillClip as u8
    }
}

/// A shaped glyph run with everything one can say of it, for
/// [`SceneBuilder::draw_text_run`](crate::SceneBuilder::draw_text_run).
/// Start from [`TextRun::new`] and set the rest.
#[derive(Debug, Clone, Copy)]
pub struct TextRun<'a> {
    pub font: FontRef,
    /// Em size in the run's space.
    pub size: f32,
    /// The run's space to the scene's.
    pub transform: Affine,
    /// What the glyphs are filled with. A mode that does not fill keeps it
    /// for vector writers and draws nothing with it.
    pub paint: &'a Paint,
    pub glyphs: &'a [Glyph],
    pub options: GlyphOptions,
    /// What the run was shaped from (D-63).
    pub text: Option<SourceText<'a>>,
    /// The letter spacing the glyphs' positions already hold (D-121), in the
    /// run's space: what was added after each cluster beyond its advance and
    /// kerning, as CSS `letter-spacing`, less than zero to tighten. It moves
    /// nothing; a vector writer reads it to tell spacing from kerning.
    /// `Some(0.0)` says there is none, and `None` that it is not known.
    pub letter_spacing: Option<f32>,
    pub draw: DrawOptions,
    pub mode: TextRenderMode,
    /// How the outlines are stroked, in the run's space, and with what:
    /// given exactly when the mode strokes. The stroke follows the glyphs'
    /// own outlines; synthetic bold widens only the fill.
    pub stroke: Option<(&'a StrokeStyle, &'a Paint)>,
}

impl<'a> TextRun<'a> {
    /// `glyphs` filled with `paint`.
    pub fn new(font: FontRef, size: f32, paint: &'a Paint, glyphs: &'a [Glyph]) -> TextRun<'a> {
        TextRun {
            font,
            size,
            transform: Affine::IDENTITY,
            paint,
            glyphs,
            options: GlyphOptions::default(),
            text: None,
            letter_spacing: None,
            draw: DrawOptions::default(),
            mode: TextRenderMode::Fill,
            stroke: None,
        }
    }
}

/// Options affecting how a glyph's outline is extracted.
///
/// These change the outline, not the shaping — shaping is the consumer's job
/// (Doc 02 §6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphOptions {
    pub hinting: Hinting,
    /// Emboldening in em units. Zero for none.
    pub synthetic_bold: f32,
    /// Horizontal shear tangent, for synthetic italic. Zero for none.
    pub synthetic_skew: f32,
    /// Variable-font axis coordinates, interned into the scene: one value
    /// per axis in `fvar` order, in user-space units (D-90, see
    /// [`SceneBuilder::intern_variations`](crate::SceneBuilder::intern_variations)).
    pub variations: VariationsRef,
}

/// Which face a [`crate::FontRef`] stands for, as the scene records it
/// (D-97): the fingerprint of the font file and the face's index in it, as
/// `otf_fonts_core::Font::fingerprint` and `Font::index` give them.
///
/// The CPU renderer and the SVG writer compare it with the font they are
/// lent for that handle and refuse a mismatch, so fonts lent in another
/// order, or another collection, fail instead of drawing the wrong glyphs.
/// It catches mistakes; it is not a security or integrity measure, since
/// the fingerprint is not cryptographic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontIdentity {
    /// `Font::fingerprint` of the face's file.
    pub fingerprint: u64,
    /// The face's index within its file.
    pub index: u32,
}

impl FontIdentity {
    /// The identity of face `index` of a file with `fingerprint`.
    #[inline]
    pub const fn new(fingerprint: u64, index: u32) -> Self {
        Self { fingerprint, index }
    }
}

impl GlyphOptions {
    /// The emboldening for a bold the font lacks, in em: what a front-end
    /// asks for when it synthesises bold (D-94). The renderer draws any
    /// amount; this is the one the engine's front-ends use.
    pub const SYNTHETIC_BOLD: f32 = 0.02;

    /// The shear tangent for an italic the font lacks, about 11.3°: what a
    /// front-end asks for when it synthesises italic or oblique (D-94).
    pub const SYNTHETIC_SKEW: f32 = 0.2;
}

impl Default for GlyphOptions {
    fn default() -> Self {
        Self {
            hinting: Hinting::None,
            synthetic_bold: 0.0,
            synthetic_skew: 0.0,
            variations: VariationsRef::NONE,
        }
    }
}

/// A CSS box shadow (D-99): `box-shadow`, one shadow of the list.
///
/// The shadow of a box with rounded corners: the box is moved by `offset`,
/// grown by `spread`, blurred by a Gaussian of standard deviation
/// `blur / 2` (CSS's blur radius), and painted in the draw's colour. An
/// outer shadow shows only outside the box and an inset one only inside
/// it, as CSS specifies. Several shadows on one box are drawn as separate
/// items, the last one in CSS's list first.
///
/// Every length is in the item's local space, which its transform maps to
/// the device.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    /// The box: its border box for an outer shadow, its padding box for an
    /// inset one. May be empty (a zero-size box still casts a spread
    /// shadow); may not be inverted.
    pub rect: Rect,
    /// The box's corner radii, across and down (D-119), clamped as CSS
    /// clamps them when they overlap. Not negative.
    pub radii: CornerRadii,
    /// How far the shadow is moved.
    pub offset: Vec2,
    /// CSS's blur radius: the Gaussian's standard deviation is half of it.
    /// Not negative.
    pub blur: f64,
    /// How far the shadow's shape grows (or, negative, shrinks) before it
    /// is blurred.
    pub spread: f64,
    /// An inset shadow, cast inside the box, rather than an outer one.
    pub inset: bool,
}

impl BoxShadow {
    /// The smallest blur a renderer draws, as a standard deviation in device
    /// pixels: about a box filter one pixel wide, so a blur too small to see
    /// is as soft as an antialiased edge. A shadow with no blur at all is not
    /// blurred ([`BoxShadow::is_sharp`]).
    pub const MIN_DEVICE_SIGMA: f64 = 0.29;

    /// An outer shadow of `rect` with `radii`, not moved, blurred or spread.
    /// `radii` may be a [`RectRadii`](otf_2d_engine_geom::RectRadii), or one
    /// number, where the corners are circular.
    pub fn new(rect: Rect, radii: impl Into<CornerRadii>) -> BoxShadow {
        BoxShadow {
            rect,
            radii: radii.into(),
            offset: Vec2::new(0.0, 0.0),
            blur: 0.0,
            spread: 0.0,
            inset: false,
        }
    }

    /// Whether every value is one a shadow can have: all finite, the box
    /// not inverted, the radii and the blur not negative.
    pub fn is_valid(&self) -> bool {
        let r = self.rect;
        [
            r.x0,
            r.y0,
            r.x1,
            r.y1,
            self.offset.x,
            self.offset.y,
            self.spread,
        ]
        .iter()
        .all(|v| v.is_finite())
            && r.x1 >= r.x0
            && r.y1 >= r.y0
            && self
                .radii
                .to_array()
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
            && self.blur.is_finite()
            && self.blur >= 0.0
    }

    /// The Gaussian's standard deviation: half the blur radius.
    #[inline]
    pub fn sigma(&self) -> f64 {
        self.blur * 0.5
    }

    /// Whether the shadow is not blurred: it is then drawn as the path it is,
    /// with the edges any path has, so one on whole pixels is hard (D-120).
    #[inline]
    pub fn is_sharp(&self) -> bool {
        self.blur == 0.0
    }

    /// The standard deviation a renderer blurs with under `transform`, in
    /// local units: zero for a shadow that [is not
    /// blurred](BoxShadow::is_sharp), and otherwise [`BoxShadow::sigma`], but
    /// never under [`BoxShadow::MIN_DEVICE_SIGMA`] device pixels, measured at
    /// the transform's mean scale. `None` when the transform has no inverse.
    pub fn render_sigma(&self, transform: Affine) -> Option<f64> {
        let scale = transform.determinant().abs().sqrt();
        (scale.is_finite() && scale > 0.0).then(|| {
            if self.is_sharp() {
                0.0
            } else {
                self.sigma().max(Self::MIN_DEVICE_SIGMA / scale)
            }
        })
    }

    /// The box, with its radii clamped as CSS clamps overlapping corners.
    pub fn box_shape(&self) -> (Rect, CornerRadii) {
        (self.rect, self.radii.clamped_to(self.rect))
    }

    /// The shape that is blurred, before blurring: for an outer shadow the
    /// box moved and spread, for an inset one the hole the shadow falls
    /// around. `None` when spreading leaves nothing.
    ///
    /// Corners follow CSS: a radius grows by the spread, but where it is
    /// smaller than the spread it grows by less — the spread times
    /// `1 + (r/spread - 1)³` — so a square corner stays square; and it
    /// shrinks by the spread, to no less than zero. An elliptical corner's
    /// two radii each do so on their own.
    pub fn shadow_shape(&self) -> Option<(Rect, CornerRadii)> {
        let (rect, radii) = self.box_shape();
        // How far the shape grows: the spread for an outer shadow, its
        // opposite for the hole of an inset one.
        let grow = if self.inset {
            -self.spread
        } else {
            self.spread
        };
        let shape = Rect::new(
            rect.x0 - grow + self.offset.x,
            rect.y0 - grow + self.offset.y,
            rect.x1 + grow + self.offset.x,
            rect.y1 + grow + self.offset.y,
        );
        if shape.x1 < shape.x0 || shape.y1 < shape.y0 {
            return None;
        }
        let corner = |r: f64| {
            if grow >= 0.0 {
                let ratio = if grow > 0.0 { r / grow } else { 1.0 };
                let factor = if ratio < 1.0 {
                    1.0 + (ratio - 1.0).powi(3)
                } else {
                    1.0
                };
                if r > 0.0 { r + grow * factor } else { 0.0 }
            } else {
                (r + grow).max(0.0)
            }
        };
        let radii = radii.map(|r| Vec2::new(corner(r.x), corner(r.y)));
        Some((shape, radii.clamped_to(shape)))
    }

    /// Where the shadow, blurred with `sigma`, can be seen, in local space:
    /// the box for an inset shadow; for an outer one the shadow's shape
    /// grown by four standard deviations, where the Gaussian's tail has
    /// fallen below a hundredth of an 8-bit step, and the box with it.
    pub fn extent(&self, sigma: f64) -> Rect {
        if self.inset {
            return self.rect;
        }
        match self.shadow_shape() {
            Some((shape, _)) => {
                let reach = 4.0 * sigma.max(0.0);
                let grown = Rect::new(
                    shape.x0 - reach,
                    shape.y0 - reach,
                    shape.x1 + reach,
                    shape.y1 + reach,
                );
                Rect::new(
                    grown.x0.min(self.rect.x0),
                    grown.y0.min(self.rect.y0),
                    grown.x1.max(self.rect.x1),
                    grown.y1.max(self.rect.y1),
                )
            }
            None => self.rect,
        }
    }
}

/// A tiling pattern's geometry (D-105): a box of content, repeated at a
/// step across the plane. PDF's tiling patterns and SVG's `<pattern>`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tiling {
    /// The tile box, in pattern space; content outside it is cut. One larger
    /// than the step overlaps its neighbours, tiles further right and down
    /// on top; a smaller one leaves gaps.
    pub rect: otf_2d_engine_geom::Rect,
    /// The distance from one tile to the next. Greater than zero.
    pub x_step: f64,
    pub y_step: f64,
    /// The content is a stencil: it takes the colour of each paint that uses
    /// the pattern, its own colours giving only their alpha. It may then
    /// hold solid paints alone.
    pub uncolored: bool,
}

/// How many times larger than its step a pattern's tile box may be, each
/// way: every step it reaches over is drawn once more.
pub const MAX_PATTERN_OVERLAP: f64 = 8.0;

impl Tiling {
    /// A coloured pattern whose tiles meet edge to edge.
    pub fn new(rect: otf_2d_engine_geom::Rect) -> Tiling {
        Tiling {
            rect,
            x_step: rect.width(),
            y_step: rect.height(),
            uncolored: false,
        }
    }

    /// Finite, a box and steps greater than zero, and no more overlap than
    /// [`MAX_PATTERN_OVERLAP`].
    pub fn is_valid(&self) -> bool {
        let along = |length: f64, step: f64| {
            length.is_finite()
                && step.is_finite()
                && length > 0.0
                && step > 0.0
                && length <= step * MAX_PATTERN_OVERLAP
        };
        self.rect.is_finite()
            && along(self.rect.width(), self.x_step)
            && along(self.rect.height(), self.y_step)
    }

    /// How many tiles reach over any one step, across and down: 1 unless
    /// tiles overlap.
    pub fn overlap(&self) -> (u32, u32) {
        let along = |length: f64, step: f64| {
            let mut count = 1u32;
            while f64::from(count) * step < length && f64::from(count) < MAX_PATTERN_OVERLAP {
                count += 1;
            }
            count
        };
        (
            along(self.rect.width(), self.x_step),
            along(self.rect.height(), self.y_step),
        )
    }
}

/// How a layer composites as a group: PDF's transparency groups (D-104).
///
/// ```
/// use otf_2d_engine_color::BlendMode;
/// use otf_2d_engine_scene::LayerOptions;
///
/// let options = LayerOptions {
///     blend: BlendMode::Multiply,
///     isolated: true,
///     ..LayerOptions::default()
/// };
/// assert_eq!(options.alpha, 1.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerOptions {
    /// How the group's colour mixes with what is beneath it.
    pub blend: BlendMode,
    /// The group's constant opacity.
    pub alpha: f32,
    /// Blends inside see only the group's own content, as if it began on
    /// nothing: PDF's `I`, CSS `isolation: isolate`. Otherwise they see
    /// what is beneath the group too.
    pub isolated: bool,
    /// Each element inside — a draw, or a layer as a whole — replaces the
    /// earlier ones where it lies instead of painting over them, and
    /// composites with what was there before the group began: PDF's `K`.
    /// How much it replaces is its shape: the coverage of its outline and
    /// clip, whatever its colour's alpha. A shadow's blur and a colour
    /// glyph's alpha count as shape.
    pub knockout: bool,
}

impl Default for LayerOptions {
    /// Source-over at full opacity, neither isolated nor knockout.
    fn default() -> LayerOptions {
        LayerOptions {
            blend: BlendMode::SrcOver,
            alpha: 1.0,
            isolated: false,
            knockout: false,
        }
    }
}

impl LayerOptions {
    /// The flags a [`LayerDesc`](crate::LayerDesc) stores.
    pub(crate) fn flags(&self) -> u32 {
        let mut flags = 0;
        if self.isolated {
            flags |= crate::records::LAYER_ISOLATED;
        }
        if self.knockout {
            flags |= crate::records::LAYER_KNOCKOUT;
        }
        flags
    }
}

/// What of a mask's content lets the masked layer through (D-109): PDF's
/// soft-mask subtypes, CSS's `mask-type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaskKind {
    /// Its alpha.
    Alpha,
    /// How light it is over black: the Rec. 709 luminance of its colour,
    /// premultiplied, in the scene's blend space. What the content does not
    /// cover hides.
    Luminosity,
}

impl MaskKind {
    pub(crate) fn flag(self) -> u32 {
        match self {
            MaskKind::Alpha => crate::records::LAYER_MASK_ALPHA,
            MaskKind::Luminosity => crate::records::LAYER_MASK_LUMINOSITY,
        }
    }

    /// The kind a layer's flags say it is, if it is a mask.
    pub(crate) fn from_flags(flags: u32) -> Option<MaskKind> {
        [MaskKind::Alpha, MaskKind::Luminosity]
            .into_iter()
            .find(|kind| flags & kind.flag() != 0)
    }
}

/// One shadow cast by whatever a layer shows (D-110): CSS's `drop-shadow()`
/// and `text-shadow`, SVG's `feDropShadow`.
///
/// The layer's finished alpha, moved by `offset`, blurred by a Gaussian and
/// painted in `color`, beneath the layer's content. Lengths are in the
/// layer's space, which its transform maps to the device. Under a transform
/// that both turns and stretches, the blur keeps to the device's axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DropShadow {
    /// How far the shadow is moved.
    pub offset: Vec2,
    /// The Gaussian's **standard deviation**, not negative. It is the third
    /// length of CSS's `drop-shadow()`, and half the blur radius of
    /// `text-shadow` and `box-shadow`.
    pub sigma: f64,
    /// The shadow's colour; its alpha scales the shadow's.
    pub color: PaintColor,
}

impl DropShadow {
    /// The widest blur a renderer draws, as a standard deviation in device
    /// pixels: the limit browsers have.
    pub const MAX_DEVICE_SIGMA: f64 = 532.0;

    /// A shadow in `color`, neither moved nor blurred.
    pub fn new(color: impl Into<PaintColor>) -> DropShadow {
        DropShadow {
            offset: Vec2::ZERO,
            sigma: 0.0,
            color: color.into(),
        }
    }

    /// Whether every length is one a shadow can have: finite, and the blur
    /// not negative.
    pub fn is_valid(&self) -> bool {
        self.offset.x.is_finite()
            && self.offset.y.is_finite()
            && self.sigma.is_finite()
            && self.sigma >= 0.0
    }

    /// The shadow as `transform` places it on the device.
    pub fn on_device(&self, transform: Affine) -> DeviceShadow {
        DeviceShadow::new(self.offset, self.sigma, transform)
    }
}

/// A [`DropShadow`]'s lengths in device pixels, along the device's axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceShadow {
    /// How far it is moved.
    pub offset: Vec2,
    /// The standard deviation of its blur across, then down; at most
    /// [`DropShadow::MAX_DEVICE_SIGMA`].
    pub sigma: Vec2,
}

impl DeviceShadow {
    pub(crate) fn new(offset: Vec2, sigma: f64, transform: Affine) -> DeviceShadow {
        let [a, b, c, d, _, _] = transform.as_coefficients();
        let sigma = |x: f64, y: f64| (sigma * x.hypot(y)).min(DropShadow::MAX_DEVICE_SIGMA);
        DeviceShadow {
            offset: transform.transform_vec2(offset),
            sigma: Vec2::new(sigma(a, c), sigma(b, d)),
        }
    }

    /// How far past the shape it is cast by, moved, the shadow can reach:
    /// whole pixels, across and down.
    pub fn reach(&self) -> Vec2 {
        Vec2::new(
            (self.sigma.x * 3.0).ceil() + 2.0,
            (self.sigma.y * 3.0).ceil() + 2.0,
        )
    }

    /// Where the shadow of something inside `rect` can show.
    pub fn of(&self, rect: Rect) -> Rect {
        let r = self.reach();
        let rect = rect.translate(self.offset);
        Rect::new(rect.x0 - r.x, rect.y0 - r.y, rect.x1 + r.x, rect.y1 + r.y)
    }

    /// What casts the part of the shadow that shows inside `rect`.
    pub fn casting_into(&self, rect: Rect) -> Rect {
        let back = DeviceShadow {
            offset: Vec2::new(-self.offset.x, -self.offset.y),
            ..*self
        };
        back.of(rect)
    }
}
