//! CPU raster backend for 2D-Engine.
//!
//! Assembles the stages in `otf-2d-engine-raster` behind the `RasterBackend`
//! seam described in [Doc 01 §6](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/01-architecture.md).
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]

extern crate alloc;

mod color_glyph;
mod extent;
mod pixmap;
mod render;
mod text;

pub use otf_2d_engine_cache::{CacheBudgets, CacheStats};
pub use otf_2d_engine_raster::{
    Backdrop, Capabilities, Pipeline, RasterBackend, RenderError, RenderParams, RenderStats,
    Renderer,
};
pub use otf_2d_engine_raster::{
    FineTables, FontRegistry, GlyphError, ImageError, ImageSource, ImageView, PixelFormat,
    TargetError, TargetMut, ThreadPool, otf_fonts_core,
};
pub use pixmap::Pixmap;
pub use render::{CpuBackend, CpuRenderer};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
