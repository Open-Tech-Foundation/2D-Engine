//! The drawing as plain data (Doc 05 §3).
//!
//! Every type here is `Clone + PartialEq + Send + Sync` and holds no handle to
//! a live object (Doc 05 D1). Every step carries all of its own style; groups
//! are the only nesting (D2).

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, Point};
use otf_2d_engine_scene::{Cap, Dash, Extend, ImageRef, Join, OverprintMode, Sampling};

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
/// Text boxes (DA.4) join this list in a later phase, which is why it is
/// non-exhaustive.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
    /// Only source-over until blend modes arrive (DA.3).
    pub blend: BlendMode,
    /// Applied to the shape and to its paint: a gradient turns with the
    /// shape it fills.
    pub transform: Affine,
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
