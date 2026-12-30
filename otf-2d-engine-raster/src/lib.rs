//! Rasterization stages 3–6 for 2D-Engine: flatten, bin, strips, fine raster.
//!
//! See [Doc 01 §4](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/01-architecture.md). This crate never depends on
//! `otf-2d-engine-cache`: caching wraps rasterization, it is not woven through
//! it ([Doc 02 §1](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/02-scene-ir-and-api.md)).
// `deny` rather than `forbid`: the AVX2 kernel in `fine::avx2` cannot be
// written without intrinsics, and `forbid` cannot be lifted per module. Every
// other module in this crate is still held to it.
#![deny(unsafe_code)]

extern crate alloc;

mod backend;
mod binning;
mod euler;
mod fine;
mod flatten;
mod glyph;
mod image;
mod mask;
mod math;
mod pixels;
mod segment;
mod shadow;
mod strips;
mod stroke;
mod threads;

pub use backend::{
    Backdrop, Capabilities, Pipeline, RasterBackend, RenderError, RenderParams, RenderStats,
    Renderer,
};
pub use binning::{BinStats, Binner, SurfaceSize, TileBins, TileEntry, TileGeometry};
pub use fine::{
    EffectWork, FineStats, FineTables, FloatSolid, GradientGeometry, GradientPaint, GradientStop,
    GroupComposite, ImageEdge, ImagePaint, LINEAR_LEVELS, LINEAR_SCALE, LINEAR_SHIFT,
    MAX_LAYER_BYTES, MAX_PATTERN_CELL_BYTES, MaskPixels, PatternCell, PatternPaint, ShadowCast,
    ShadowPaint, Simd, SolidPaint, cast_shadows, clip_layer, composite_group, composite_layer,
    composite_layer_f32, decode_f32_in, decode_premul, encode_f32, encode_f32_in, encode_f32_onto,
    float_pixel_at, mask_layer, render_gradient, render_gradient_f32, render_image,
    render_image_f32, render_pattern, render_pattern_f32, render_shadow, render_shadow_f32,
    render_solid, render_solid_f32, render_solid_masked, render_solid_paint,
};
pub use flatten::{DEFAULT_TOLERANCE, Flattener, clip_segment, clip_segments};
pub use glyph::{FontRegistry, GlyphError, GlyphOutlines, OutlineSink, RawPath};
pub use image::{ImageError, ImageSource, ImageView};
pub use mask::CoverageMask;
/// The font crate the renderer reads outlines through; lend fonts as its
/// [`Font`](otf_fonts_core::Font).
pub use otf_fonts_core;
pub use pixels::{PixelFormat, TargetError, TargetMut, encode_color, float_pixel};
pub use segment::Segment;
pub use shadow::{ShadowMask, ShadowOutline, ShadowShape, ShadowTables, shadow_mask};
pub use strips::{Strip, StripKind, StripStats, Striper, Strips, Winding};
pub use stroke::{DashSpec, MAX_DASH_VERTICES, StrokeSpec};
pub use threads::{ChunkTask, SerialPool, ThreadPool};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
