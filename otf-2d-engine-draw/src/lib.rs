//! A stateless drawing API for 2D-Engine (Doc 05).
//!
//! A drawing is plain data — a size, an optional background and a list of
//! steps — and [`build`] turns it into a [`Scene`](otf_2d_engine_scene::Scene) for the CPU renderer or a
//! vector writer. There is no current colour, transform or path: every step
//! carries its own style, and groups are the only nesting.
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
//! Every field is checked before anything is encoded, and an error names the
//! field at fault — `steps[3].style.opacity: must be between 0 and 1` — so a
//! drawing that came over the network as JSON fails clearly, never with a
//! panic (I-8).
//!
//! This crate is a leaf built on the public `SceneBuilder` API; nothing in
//! the engine depends on it (D-58).
#![forbid(unsafe_code)]

mod build;
mod css;
mod error;
mod model;
mod resources;
mod svg;

pub use build::{Limits, build, check};
pub use css::{SyntaxError, parse_color};
pub use error::{BuildError, Problem};
pub use model::{
    ClipShape, Drawing, Fill, Fit, Ink, PathData, Radius, Step, Stop, Stroke, Style, Tag,
};
pub use resources::{ImageSizes, Resources};
pub use svg::parse_path;

pub use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
pub use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Vec2};
pub use otf_2d_engine_scene::{Cap, Dash, Extend, ImageRef, Join, OverprintMode, Sampling};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
