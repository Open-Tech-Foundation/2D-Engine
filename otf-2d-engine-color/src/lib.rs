//! Colour spaces, conversion and blend math for 2D-Engine.
//!
//! See [Doc 01 §7](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/01-architecture.md). The internal model is linear-light,
//! premultiplied `f32`, and `u8` sRGB is a fast path at the edges — never the
//! model. Colour space is data carried on each colour, so there is no global
//! colour context to get out of sync.
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]

extern crate alloc;

mod blend;
mod color;
mod print;
mod space;
mod srgb;

pub use blend::{BlendMode, BlendSpace, apply_coverage, blend_premul, src_over, src_over_premul};
pub use color::Color;
pub use print::{Cmyk, CmykConversion, CmykTableError, ProcessColor};
pub use space::{ColorSpace, apply3, invert3};
pub use srgb::{
    SRGB8_TO_LINEAR, alpha8_to_f32, f32_to_alpha8, linear_to_srgb, linear_to_srgb8, srgb_to_linear,
    srgb8_to_linear,
};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
