//! The drawing as plain data (Doc 05 §3).
//!
//! Every type here is `Clone + PartialEq + Send + Sync` and holds no handle to
//! a live object (Doc 05 D1). Every step carries all of its own style; groups
//! are the only nesting (D2).

use std::sync::Arc;

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, Point};
use otf_2d_engine_scene::{
    Cap, Dash, Extend, ImageRef, Join, OverprintMode, Sampling, TextRenderMode,
};
use otf_fonts_core::{Family, Generic};
use otf_fonts_layout::{Align, OverflowWrap, WhiteSpace, WordBreak};

/// A whole drawing: a size, an optional background and the steps, painted in
/// order.
///
/// Units are scene units — pixels, unless the scene says otherwise.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    pub width: f32,
    pub height: f32,
    /// Painted over the whole `width × height` first.
    pub background: Option<Fill>,
    pub steps: Vec<Step>,
}

impl Drawing {
    /// An empty drawing of this size, with no background.
    pub fn new(width: f32, height: f32) -> Drawing {
        Drawing {
            width,
            height,
            background: None,
            steps: Vec::new(),
        }
    }
}

/// One thing to draw.
///
/// Non-exhaustive: later phases join this list.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[expect(
    clippy::large_enum_variant,
    reason = "a box around the text would be every caller's to write, to save a list of steps some memory"
)]
pub enum Step {
    /// A rectangle with its top-left corner at `(x, y)`, optionally rounded.
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: Radius,
        style: Style,
    },
    /// An ellipse centred at `(cx, cy)`.
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        style: Style,
    },
    /// An open polyline through `points`. Stroked only: a line with a fill
    /// is an error.
    Line { points: Vec<Point>, style: Style },
    /// Any outline, filled with the non-zero rule.
    Path { data: PathData, style: Style },
    /// An image from the caller's registry, fitted into the box at
    /// `(x, y)` as CSS `object-fit` fits it, centred.
    Image {
        image: ImageRef,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        fit: Fit,
        /// Rounds the box's corners; the image is clipped to them.
        radius: Radius,
        /// `0..=1`.
        opacity: f32,
        sampling: Sampling,
        /// Alt text belongs here: a figure without it is invisible to a
        /// screen reader.
        tag: Option<Tag>,
    },
    /// A block of text, laid out in its box with font fallback, bidi and
    /// line breaking (DA.4).
    Text(TextBox),
    /// Steps drawn together: moved by one transform, cut by one clip and
    /// faded as one.
    Group {
        steps: Vec<Step>,
        /// Applied to every step inside, and to the clip.
        transform: Affine,
        /// The whole group's opacity, `0..=1`. Overlapping steps inside do
        /// not show through each other.
        opacity: f32,
        blend: BlendMode,
        /// Blend modes inside mix only with what the group itself draws, not
        /// with what is beneath it, as CSS `isolation: isolate` (D-104).
        isolated: bool,
        /// Each step inside replaces the ones before it where it covers
        /// them, instead of painting over them, as a PDF knockout group: a
        /// translucent step shows what is beneath the group, not its
        /// neighbours.
        knockout: bool,
        /// Drop shadows, as CSS `filter: drop-shadow()`, cast by everything
        /// the group shows, after its clip; the first is on top. They fade
        /// and blend with the group, are not cut by its clip, and isolate it.
        shadows: Vec<DropShadow>,
        clip: Option<ClipShape>,
        /// Marks the group for accessibility and vector writers: a PDF
        /// structure element, an SVG element ID (D-65).
        tag: Option<Tag>,
    },
}

/// How an image fills its box, as CSS `object-fit`. The image is centred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Fit {
    /// Stretched to the box exactly. The CSS default.
    #[default]
    Fill,
    /// As large as fits whole inside the box, keeping its shape.
    Contain,
    /// As small as covers the whole box, keeping its shape; the overflow is
    /// clipped.
    Cover,
    /// At its own size; any overflow is clipped.
    None,
}

/// A content tag: what a group is, for tagged PDF (PDF/UA) and SVG. It
/// needs a role or an ID; `alt` and `lang` only qualify one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tag {
    /// A structure role, e.g. `"Figure"`, `"H1"`, `"Artifact"`.
    pub role: Option<String>,
    /// A stable identifier, e.g. an SVG element `id`.
    pub id: Option<String>,
    /// Alternate text, e.g. PDF `/Alt`, SVG `<title>`.
    pub alt: Option<String>,
    /// A BCP 47 language tag, where it differs from the document's.
    pub lang: Option<String>,
}

impl Tag {
    /// A tag with a structure role.
    pub fn role(role: impl Into<String>) -> Tag {
        Tag {
            role: Some(role.into()),
            ..Tag::default()
        }
    }
}

/// How a shape is painted.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    /// `0..=1`; 1 is opaque. Fill and stroke fade together, so where they
    /// overlap the fill does not show through the stroke.
    pub opacity: f32,
    /// How the step's colours mix with what is beneath it, as CSS
    /// `mix-blend-mode` does: the step paints as one, then blends.
    pub blend: BlendMode,
    /// Applied to the shape and to its paint: a gradient turns with the
    /// shape it fills.
    pub transform: Affine,
    /// Box shadows, as CSS `box-shadow` lists them: the first is on top.
    /// Only a [`Step::Rect`] and a [`TextBox`] are boxes; on any other step
    /// a shadow is an error. Outer shadows go under the box's fill and
    /// background, inset ones over it and under the stroke and the text.
    pub shadows: Vec<Shadow>,
    /// How the fill and stroke overprint in print (D-76). Carried to vector
    /// writers; rendering ignores it.
    pub overprint: Option<OverprintMode>,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            fill: None,
            stroke: None,
            opacity: 1.0,
            blend: BlendMode::SrcOver,
            transform: Affine::IDENTITY,
            shadows: Vec::new(),
            overprint: None,
        }
    }
}

impl Style {
    /// Filled with `fill`, nothing else.
    pub fn fill(fill: impl Into<Fill>) -> Style {
        Style {
            fill: Some(fill.into()),
            ..Style::default()
        }
    }

    /// Stroked with `stroke`, nothing else.
    pub fn stroke(stroke: Stroke) -> Style {
        Style {
            stroke: Some(stroke),
            ..Style::default()
        }
    }
}

/// One shadow of a CSS `box-shadow` list, with CSS's meanings.
///
/// It is cast by the box itself — a rect with its corner radii, or a text
/// box's outer rectangle — whether or not the box is filled. An outer
/// shadow shows only outside the box, an inset one only inside it. A stroke
/// does not widen the box.
#[derive(Debug, Clone, PartialEq)]
pub struct Shadow {
    /// How far right the shadow is moved; negative is left.
    pub offset_x: f32,
    /// How far down the shadow is moved; negative is up.
    pub offset_y: f32,
    /// CSS's blur radius, twice the Gaussian's standard deviation. Zero is
    /// a sharp edge; negative is an error.
    pub blur: f32,
    /// How far the shadow grows on every side before it is blurred;
    /// negative shrinks it.
    pub spread: f32,
    pub color: Ink,
    /// Cast inside the box instead of outside it.
    pub inset: bool,
}

impl Shadow {
    /// An outer shadow with no spread: CSS `offset_x offset_y blur color`.
    pub fn new(offset_x: f32, offset_y: f32, blur: f32, color: impl Into<Ink>) -> Shadow {
        Shadow {
            offset_x,
            offset_y,
            blur,
            spread: 0.0,
            color: color.into(),
            inset: false,
        }
    }
}

/// A shadow in the shape of what casts it, a group or text, beneath it.
///
/// Drawn whole: it shows through where the caster is translucent, as CSS
/// `filter: drop-shadow()` and `text-shadow` do. [`Shadow`] is the box's
/// kind, with spread and inset.
#[derive(Debug, Clone, PartialEq)]
pub struct DropShadow {
    /// How far right the shadow is moved; negative is left.
    pub offset_x: f32,
    /// How far down the shadow is moved; negative is up.
    pub offset_y: f32,
    /// The blur radius, twice the Gaussian's standard deviation, as for
    /// [`Shadow`], CSS `text-shadow` and Canvas `shadowBlur`. (CSS
    /// `drop-shadow()` gives the deviation itself: double it.) Zero is a
    /// sharp edge; negative is an error.
    pub blur: f32,
    pub color: Ink,
}

impl DropShadow {
    /// CSS `offset_x offset_y blur color`.
    pub fn new(offset_x: f32, offset_y: f32, blur: f32, color: impl Into<Ink>) -> DropShadow {
        DropShadow {
            offset_x,
            offset_y,
            blur,
            color: color.into(),
        }
    }
}

/// A paint.
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    Color(Ink),
    /// A linear gradient from `from` to `to`, in the shape's own space.
    Linear {
        from: Point,
        to: Point,
        stops: Vec<Stop>,
        extend: Extend,
    },
    /// A radial gradient around `center`, in the shape's own space.
    Radial {
        center: Point,
        radius: f32,
        stops: Vec<Stop>,
        extend: Extend,
    },
    /// Colours swept clockwise around `center`, in the shape's own space:
    /// CSS's `conic-gradient`.
    Conic {
        center: Point,
        /// Where the sweep starts and ends, in radians clockwise from
        /// straight up: CSS's `from <angle>`.
        start_angle: f32,
        /// Where offsets 0 and 1 lie, in turns from `start_angle`:
        /// `(0.0, 1.0)` is once round. For CSS's `repeating-conic-gradient`,
        /// the first and last stops' angles over 360°, with
        /// [`Extend::Repeat`].
        turns: (f32, f32),
        stops: Vec<Stop>,
        extend: Extend,
    },
    /// A drawing of its own, repeated across the shape (Canvas's
    /// `createPattern`, SVG's `<pattern>`, PDF's tiling patterns). Fills
    /// that share one `Arc` share it in the scene too.
    Pattern {
        pattern: Arc<Pattern>,
        /// The pattern's space into the shape's.
        transform: Affine,
        /// The colour of an [`uncolored`](Pattern::uncolored) pattern, and
        /// only of one.
        color: Option<Ink>,
    },
}

/// What a [`Fill::Pattern`] repeats: a tile, and the distance between
/// tiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    /// The tile's box, in the pattern's own space; steps are cut to it.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// From one tile to the next. Smaller than the box, tiles overlap, at
    /// most eight times over; larger, there are gaps.
    pub x_step: f32,
    pub y_step: f32,
    /// The steps are a stencil, coloured by each fill that uses it: only
    /// their opacity counts. They may then hold no gradient, pattern or
    /// image.
    pub uncolored: bool,
    /// What a tile shows. No step may carry a tag: the tile stands in many
    /// places at once.
    pub steps: Vec<Step>,
}

impl Pattern {
    /// Tiles of `width` × `height` from the origin, edge to edge, in the
    /// steps' own colours.
    pub fn new(width: f32, height: f32, steps: Vec<Step>) -> Pattern {
        Pattern {
            x: 0.0,
            y: 0.0,
            width,
            height,
            x_step: width,
            y_step: height,
            uncolored: false,
            steps,
        }
    }
}

impl From<Pattern> for Fill {
    fn from(pattern: Pattern) -> Fill {
        Fill::Pattern {
            pattern: Arc::new(pattern),
            transform: Affine::IDENTITY,
            color: None,
        }
    }
}

impl From<Ink> for Fill {
    fn from(color: Ink) -> Fill {
        Fill::Color(color)
    }
}

impl From<Color> for Fill {
    fn from(color: Color) -> Fill {
        Fill::Color(Ink::Rgb(color))
    }
}

impl From<Cmyk> for Fill {
    fn from(color: Cmyk) -> Fill {
        Fill::Color(Ink::Cmyk(color))
    }
}

/// A colour as print needs it: RGB, device CMYK, or a named spot colour.
///
/// CMYK and spots reach vector writers as given — a PDF gets `DeviceCMYK` or
/// a `Separation` — and are converted to RGB only when rendering to pixels
/// (D-64).
#[derive(Debug, Clone, PartialEq)]
pub enum Ink {
    Rgb(Color),
    Cmyk(Cmyk),
    /// A named separation at a tint. `alternate` is the colour at this tint,
    /// which is what a renderer draws.
    Spot {
        name: String,
        /// `0..=1`.
        tint: f32,
        alternate: ProcessColor,
    },
}

impl From<Color> for Ink {
    fn from(color: Color) -> Ink {
        Ink::Rgb(color)
    }
}

impl From<Cmyk> for Ink {
    fn from(color: Cmyk) -> Ink {
        Ink::Cmyk(color)
    }
}

/// A gradient stop. Offsets are in `0..=1` and never decrease along the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub offset: f32,
    pub color: Ink,
}

impl Stop {
    pub fn new(offset: f32, color: impl Into<Ink>) -> Stop {
        Stop {
            offset,
            color: color.into(),
        }
    }
}

/// An outline drawn along a shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub fill: Fill,
    /// Zero draws nothing; negative is an error.
    pub width: f32,
    pub join: Join,
    pub cap: Cap,
    pub dash: Option<Dash>,
}

impl Stroke {
    /// A solid stroke with SVG's defaults: miter joins (limit 4) and butt
    /// caps.
    pub fn new(fill: impl Into<Fill>, width: f32) -> Stroke {
        Stroke {
            fill: fill.into(),
            width,
            join: Join::DEFAULT_MITER,
            cap: Cap::default(),
            dash: None,
        }
    }
}

/// A rectangle's corner radii. Radii larger than the rectangle allows are
/// scaled down as CSS `border-radius` is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Radius {
    #[default]
    None,
    All(f32),
    Each {
        tl: f32,
        tr: f32,
        br: f32,
        bl: f32,
    },
}

/// An outline given as data: a built path, or SVG path data as a string.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PathData {
    Path(Path),
    /// SVG path data, `"M0 0 L10 10 Z"` (Doc 05 DQ-1). Checked when the
    /// drawing is; a syntax error names its byte offset.
    Svg(String),
}

impl From<&str> for PathData {
    fn from(data: &str) -> PathData {
        PathData::Svg(data.into())
    }
}

impl From<Path> for PathData {
    fn from(path: Path) -> PathData {
        PathData::Path(path)
    }
}

/// The shape a group is clipped to, in the group's own space.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipShape {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: Radius,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
    },
    Path(PathData),
}

/// A block of text: wrapped to a width, cut to a number of lines, aligned
/// in its box (Doc 05 §3, DA.4).
///
/// The box's top-left corner is at `(x, y)`. `width` and `height` are its
/// outer size, `padding` included, as CSS `box-sizing: border-box`; without
/// them the box is as large as its text. Text that overflows a fixed height
/// still shows.
///
/// A box holds one paragraph style and any number of text styles: its own
/// [`text`](Self::text), then its [`spans`](Self::spans), run on as one text.
/// It is laid out by one call into `otf-fonts-layout`, so lines break, words
/// kern and right-to-left text orders across spans. Fonts come from the
/// collection in [`Resources`](crate::Resources), with other faces of it for
/// characters they lack.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    /// The text in the box's own style. Hard line breaks (`\n`) start new
    /// paragraphs.
    pub text: String,
    /// More text after it, each piece in a style of its own. The box's text
    /// is all of it together, and byte ranges in
    /// [`TextMetrics`](crate::TextMetrics) count from its start.
    pub spans: Vec<TextSpan>,
    /// The text's language, a BCP 47 tag (`"tr"`, `"sr-Latn"`), for the
    /// spans that give none. It picks the font's forms for the language and
    /// the rules lines break by. It is not said to a reader of the document;
    /// [`Tag::lang`] is.
    pub language: Option<String>,
    pub x: f32,
    pub y: f32,
    /// The box's width, padding included. Lines wrap at it, unless
    /// [`white_space`](Self::white_space) says not to; `None` sets each
    /// paragraph on one line.
    pub width: Option<f32>,
    /// The box's height, padding included, for [`valign`](Self::valign).
    /// `None` fits the text.
    pub height: Option<f32>,
    /// Families, size, weight, style and stretch.
    pub font: FontSpec,
    /// How lines sit across the box.
    pub align: Align,
    /// How the text sits down the box, when it has a height.
    pub valign: VAlign,
    /// A multiple of the font size (CSS unitless `line-height`). `None`:
    /// the fonts' own spacing (`normal`).
    pub line_height: Option<f32>,
    /// The most lines to show; text after them is cut.
    pub max_lines: Option<u32>,
    /// End the last line [`max_lines`](Self::max_lines) keeps with `…` when
    /// text was cut, and cut a line that is too wide and may not wrap the
    /// same way. A one-line label that ends in `…` when too long is a
    /// width with `max_lines: Some(1)`.
    pub ellipsis: bool,
    /// Whether lines wrap, and what becomes of the spaces at their end (CSS
    /// `white-space`). Spaces are never collapsed and `\n` always ends a
    /// line: the text is set as it is given.
    pub white_space: WhiteSpace,
    /// Where lines may break between letters (CSS `word-break`).
    pub word_break: WordBreak,
    /// Whether a word wider than the box may break inside (CSS
    /// `overflow-wrap`).
    pub overflow_wrap: OverflowWrap,
    /// Space added after each word separator, in scene units (CSS
    /// `word-spacing`). May be negative.
    pub word_spacing: f32,
    /// The paragraph direction.
    pub direction: Direction,
    /// Painted over the whole box, under the text.
    pub background: Option<Fill>,
    /// Space between the box's edges and the text, on every side.
    pub padding: f32,
    /// The text's fill and stroke (outlined text), opacity, blend and
    /// transform, and the box's shadows. The transform applies to the box,
    /// background included.
    pub style: Style,
    /// Shadows of the glyphs themselves, as CSS `text-shadow`: over the
    /// box's background, under all of its text, the first on top.
    /// [`Style::shadows`] are the box's.
    pub text_shadows: Vec<DropShadow>,
    /// What is done with the glyphs (D-106). `None` paints them with what
    /// [`style`](Self::style) has: its fill, its stroke, or the stroke over
    /// the fill. A mode names it outright, and a paint it does not use is
    /// left out: [`Invisible`](TextRenderMode::Invisible) text draws nothing
    /// and is still there for a vector writer to make searchable.
    ///
    /// A mode that clips shows every later step of the same list, to the end
    /// of its group, only through the text. The box's opacity and blend do
    /// not touch the clip, and an empty text clips nothing.
    pub mode: Option<TextRenderMode>,
    /// Marks the text for accessibility and vector writers, as on a group.
    pub tag: Option<Tag>,
}

impl TextBox {
    /// `text` at `(x, y)` in `font`, filled with `fill`, on one line per
    /// paragraph: no width, no height, start-aligned, top, normal line
    /// height, no padding, no background. Given a width it wraps between
    /// words, and inside a word that is wider than the box.
    pub fn new(
        text: impl Into<String>,
        x: f32,
        y: f32,
        font: FontSpec,
        fill: impl Into<Fill>,
    ) -> TextBox {
        TextBox {
            text: text.into(),
            spans: Vec::new(),
            language: None,
            x,
            y,
            width: None,
            height: None,
            font,
            align: Align::Start,
            valign: VAlign::Top,
            line_height: None,
            max_lines: None,
            ellipsis: false,
            white_space: WhiteSpace::Normal,
            word_break: WordBreak::Normal,
            overflow_wrap: OverflowWrap::Anywhere,
            word_spacing: 0.0,
            direction: Direction::Auto,
            background: None,
            padding: 0.0,
            style: Style::fill(fill),
            text_shadows: Vec::new(),
            mode: None,
            tag: None,
        }
    }
}

/// A piece of a [`TextBox`]'s text in a style of its own. What it leaves
/// `None` is the box's.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextSpan {
    pub text: String,
    pub font: Option<FontSpec>,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    /// The piece's language, a BCP 47 tag.
    pub language: Option<String>,
    /// As CSS on an element around the piece: inside it this says whether
    /// lines wrap, and before and after it the box's does.
    pub white_space: Option<WhiteSpace>,
    pub word_break: Option<WordBreak>,
    pub overflow_wrap: Option<OverflowWrap>,
    pub word_spacing: Option<f32>,
}

impl TextSpan {
    /// `text` in the box's style, for a struct literal to change:
    /// `TextSpan { fill: Some(red.into()), ..TextSpan::new("late") }`.
    pub fn new(text: impl Into<String>) -> TextSpan {
        TextSpan {
            text: text.into(),
            ..TextSpan::default()
        }
    }
}

/// The font a text box asks for: what CSS `font` says, as data.
#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    /// Families in order of preference, as CSS `font-family`.
    pub families: Vec<Family>,
    /// The size, in scene units. Must be more than 0.
    pub size: f32,
    /// Weight on the CSS scale, `1..=1000`: 400 regular, 700 bold.
    pub weight: f32,
    /// Upright, italic or oblique.
    pub style: FontStyle,
    /// Width in percent of normal, `50..=200`: 75 condensed, 125 expanded.
    pub stretch: f32,
}

impl FontSpec {
    /// One named family at `size`, regular weight, upright, normal width.
    pub fn new(family: &str, size: f32) -> FontSpec {
        FontSpec {
            families: vec![Family::Named(family.to_owned())],
            size,
            weight: 400.0,
            style: FontStyle::Normal,
            stretch: 100.0,
        }
    }

    /// One generic family (`sans-serif`, `serif`, …) at `size`.
    pub fn generic(generic: Generic, size: f32) -> FontSpec {
        FontSpec {
            families: vec![Family::Generic(generic)],
            ..FontSpec::new("", size)
        }
    }
}

pub use otf_fonts_core::Style as FontStyle;

/// How text sits down a box that has a height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// A text box's paragraph direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    /// From the first strong character of each paragraph (Unicode bidi
    /// rules P2–P3), left to right if there is none.
    #[default]
    Auto,
    /// Left to right.
    Ltr,
    /// Right to left: Hebrew, Arabic. `Align::Start` is then the right edge.
    Rtl,
}
