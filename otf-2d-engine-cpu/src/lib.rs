//! CPU raster backend for 2D-Engine.
//!
//! Assembles the stages in `otf-2d-engine-raster` behind the `RasterBackend`
//! seam described in `docs/01-architecture.md` §6.
#![forbid(unsafe_code)]

extern crate alloc;

mod color_glyph;
mod pixmap;
mod render;
mod text;

pub use otf_2d_engine_cache::{CacheBudgets, CacheStats};
pub use otf_2d_engine_raster::{
    Capabilities, Pipeline, RasterBackend, RenderError, RenderParams, RenderStats, Renderer,
};
pub use otf_2d_engine_raster::{
    FineTables, FontRegistry, GlyphError, ImageError, ImageSource, ImageView, PixelFormat, Simd,
    TargetError, TargetMut, ThreadPool, otf_fonts_core,
};
pub use pixmap::Pixmap;
pub use render::{CpuBackend, CpuRenderer};

// The root README's example runs as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct ReadmeDoctests;
