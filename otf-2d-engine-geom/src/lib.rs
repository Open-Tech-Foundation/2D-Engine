//! Geometry primitives for 2D-Engine.
//!
//! See [Doc 02 §3](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/02-scene-ir-and-api.md). Every type in this crate is public
//! API and therefore a stability commitment: coordinates are `f64` at the
//! surface, and `f32` only appears after transform resolution in stage 2,
//! once coordinates are device-local and bounded.
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]

extern crate alloc;

mod affine;
mod path;
mod point;
mod rect;

pub use affine::Affine;
pub use path::{Path, PathBuilder, PathEl, PathSeg, PathShape, PathVerb, Segments};
pub use point::{Point, Size, Vec2};
pub use rect::{CornerRadii, Rect, RectRadii};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
