//! Writes a 2D-Engine [`Scene`](otf_2d_engine_scene::Scene) as an SVG 1.1
//! document: the vector counterpart of `otf-pdf-write`.
//!
//! ```
//! use otf_2d_engine_geom::{Affine, PathBuilder, Point, Size};
//! use otf_2d_engine_scene::{FillRule, Paint, Scene, SceneBuilder, SceneUnit};
//! use otf_2d_engine_svg::{SvgOptions, render_svg};
//!
//! let mut scene = Scene::with_unit(SceneUnit::Pixel);
//! let mut sb = SceneBuilder::new(&mut scene);
//! let circle = PathBuilder::new().circle(Point::new(32.0, 32.0), 24.0).build();
//! sb.fill(FillRule::NonZero, Affine::IDENTITY, &Paint::hex(0x2b7fffff), &circle)?;
//! sb.finish()?;
//!
//! let svg = render_svg(&scene, Size::new(64.0, 64.0), &SvgOptions::new())?;
//! assert!(svg.contains("fill=\"#2b7fff\""));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is written
//!
//! Paths with their fill rule, curves kept as curves; strokes as styles,
//! with dashes, caps, joins and miter limits; solid colours; linear and
//! radial gradients with pad, repeat and reflect; clips; layers with
//! opacity; transforms; images as `data:` URIs, their PNG or JPEG bytes
//! passed through; glyph runs as outline paths read from `otf-fonts-core`,
//! so the SVG needs no font; box shadows as their shape blurred by
//! `feGaussianBlur` at CSS's σ, under a clip to outside the box (inside it
//! for an inset shadow); and content tags as groups with an ID, a language
//! and alternate text as a `<title>`.
//!
//! CMYK and spot colours are written as their sRGB values: CMYK by the
//! naive formula, a spot as the alternate its producer supplied.
//!
//! SVG composites in sRGB, so a scene that declares
//! [`BlendSpace::Srgb`](otf_2d_engine_scene::BlendSpace::Srgb) (D-100) is
//! drawn by a viewer as the engine draws it. A linear-light scene, the
//! default, differs in a viewer wherever it is translucent.
//!
//! Anything SVG 1.1 cannot express is an [`SvgError`], never dropped: a
//! blend mode reaching through a group SVG isolates, overprint, an image
//! paint, different start and end caps, a focal point outside its circle, a
//! colour glyph, a tag's structure role (unless
//! [`SvgOptions::omit_tag_roles`] is set).
//!
//! # Output
//!
//! The same scene always gives the same bytes: numbers have one fixed form,
//! and the IDs the writer makes up for gradients and clips are numbered in
//! paint order. Every attribute value and text is escaped. The document
//! holds no script, no event attribute and no external reference: its only
//! links are to its own gradients and clips, and to the `data:` URIs of its
//! images.
//!
//! The scene must have a unit other than `Logical` (D-19): pixels are
//! written as SVG's own unit, points as `pt` and millimetres as `mm`.
//!
//! This crate is a front-end leaf built on the scene's public read
//! interface (Doc 02 §7); nothing in the engine depends on it.
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod error;
mod format;
mod glyphs;
mod sources;
mod write;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

pub use error::{SvgError, Unsupported};
pub use sources::{EncodedImage, EncodedImages, FontSource};
pub use write::{SvgOptions, SvgWriter, render_svg};

/// The font type [`FontSource`] lends, re-exported so a caller needs no
/// separate dependency on `otf-fonts-core`.
pub use otf_fonts_core;
