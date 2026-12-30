//! A stateless drawing API for 2D-Engine (Doc 05).
//!
//! A drawing is plain data — a size, an optional background and a list of
//! steps — and [`build`] turns it into a [`Scene`](otf_2d_engine_scene::Scene) for the CPU renderer or a
//! vector writer. There is no current colour, transform or path: every step
//! carries its own style, and groups are the only nesting.
//!
//! A drawing composites as Canvas 2D and CSS do, in gamma-encoded sRGB:
//! [`build`] declares `BlendSpace::Srgb` on the scene (D-100).
//!
//! ```
//! use otf_2d_engine_draw::{build, Color, Drawing, Limits, Radius, Resources, Step, Stroke, Style};
//! use otf_2d_engine_scene::Scene;
//!
//! let mut drawing = Drawing::new(320.0, 120.0);
//! drawing.background = Some(Color::WHITE.into());
//! drawing.steps.push(Step::Rect {
//!     x: 20.0,
//!     y: 20.0,
//!     width: 280.0,
//!     height: 80.0,
//!     radius: Radius::All(16.0),
//!     style: Style {
//!         stroke: Some(Stroke::new(Color::BLACK, 2.0)),
//!         ..Style::fill(Color::from_srgb8(15, 23, 42, 255))
//!     },
//! });
//!
//! let mut scene = Scene::new();
//! build(&drawing, &mut scene, &Resources::NONE, &Limits::default())?;
//! # Ok::<(), otf_2d_engine_draw::BuildError>(())
//! ```
//!
//! # Text
//!
//! A [`Step::Text`] box is laid out by `otf-fonts-layout` with the fonts of
//! an `otf-fonts-core` [`Collection`] lent in [`Resources`]: wrapped,
//! aligned, set right to left where the text is, with fallback to other
//! faces for characters its fonts lack. [`measure_text`] sizes a box before
//! it is drawn, and [`parse_font`] reads the CSS `font` shorthand.
//!
//! ```no_run
//! use otf_2d_engine_draw::{
//!     Collection, Color, Drawing, Limits, Resources, Step, TextBox, build, parse_font,
//! };
//! use otf_2d_engine_scene::Scene;
//! use otf_fonts_core::Font;
//!
//! let mut fonts = Collection::new();
//! fonts.add(Font::from_bytes(std::fs::read("NotoSans-Regular.ttf")?.into(), 0)?);
//!
//! let css = parse_font("bold 16px/1.4 'Noto Sans', sans-serif")?;
//! let mut drawing = Drawing::new(320.0, 120.0);
//! drawing.steps.push(Step::Text(TextBox {
//!     width: Some(280.0),
//!     max_lines: Some(3),
//!     ellipsis: true,
//!     line_height: css.line_height,
//!     ..TextBox::new("A paragraph to wrap", 20.0, 20.0, css.font, Color::BLACK)
//! }));
//!
//! let mut scene = Scene::new();
//! build(&drawing, &mut scene, &Resources::fonts(&fonts), &Limits::default())?;
//! // Render with the same collection: `params.fonts = Some(&fonts)`.
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Every field is checked before anything is encoded, and an error names the
//! field at fault — `steps[3].style.opacity: must be between 0 and 1` — so a
//! drawing that came over the network as JSON fails clearly, never with a
//! panic (I-8).
//!
//! This crate is a leaf built on the public `SceneBuilder` API; nothing in
//! the engine depends on it (D-58).
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]

mod build;
mod css;
mod error;
mod font;
mod model;
mod resources;
mod svg;
mod text;

pub use build::{Limits, build, check};
pub use css::{SyntaxError, parse_color};
pub use error::{BuildError, Problem};
pub use font::{CssFont, parse_font};
pub use model::{
    ClipShape, Direction, Drawing, DropShadow, Fill, Fit, FontSpec, FontStyle, Ink, PathData,
    Pattern, Radius, Shadow, Step, Stop, Stroke, Style, Tag, TextBox, TextSpan, VAlign,
};
pub use resources::{ImageSizes, Resources};
pub use svg::parse_path;
pub use text::{TextLine, TextMetrics, measure_text};

pub use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
pub use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Vec2};
pub use otf_2d_engine_scene::{
    Cap, Dash, Extend, ImageRef, Join, OverprintMode, Sampling, TextRenderMode,
};
pub use otf_fonts_core::{Collection, FaceId, Family, Generic};
pub use otf_fonts_layout::{Align, OverflowWrap, WhiteSpace, WordBreak};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
