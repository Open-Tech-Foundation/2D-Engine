//! Immutable scene IR and encoder for 2D-Engine.
//!
//! See [Doc 02 §2 and §5](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/02-scene-ir-and-api.md). The scene is a set of parallel
//! arena buffers referenced by `u32` handles; it has no interior mutability and
//! is `Send + Sync` (invariants I-1 and I-2 in
//! [the rules](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/00-rules.md)).
//!
//! # Supported processors
//!
//! x86-64-v3 (with AVX2) and any 64-bit ARM. Nothing checks for it when a
//! program runs; on x86, build with `-C target-cpu=x86-64-v3`.
#![forbid(unsafe_code)]

extern crate alloc;

mod builder;
mod codec;
mod handles;
mod hash;
mod records;
mod resolve;
mod scene;
mod serialize;
mod style;
mod unit;
mod vector;

pub use builder::{
    EncodeError, MAX_GLYPHS_PER_RUN, MAX_LAYER_DEPTH, MAX_PATH_POINTS, MAX_PATTERN_DEPTH,
    MAX_TAG_DEPTH, NodeScope, SceneBuilder,
};
pub use handles::{
    FontRef, GlyphRunRef, ImageRef, LayerRef, NO_REF, NodeHash, NodeId, PaintRef, PathRef,
    PatternRef, ShadowRef, SpotRef, StopsRef, StrokeRef, TransformRef, VariationsRef,
};
/// Where a scene's colours mix (D-100), from `otf-2d-engine-color`.
pub use otf_2d_engine_color::BlendSpace;
pub use records::{
    ALTERNATE_CMYK, ALTERNATE_RGB, ClipRunDesc, ColorStopRec, ContentTagDesc, DrawKind, DrawTag,
    DropShadowDesc, FLAG_EVEN_ODD, FLAG_OVERPRINT, FLAG_OVERPRINT_NONZERO, FontDesc, GlyphRec,
    GlyphRunDesc, JOIN_BEVEL, JOIN_MITER, JOIN_ROUND, LAYER_ISOLATED, LAYER_KNOCKOUT,
    LAYER_MASK_ALPHA, LAYER_MASK_LUMINOSITY, LAYER_MASKED, LayerDesc, NodeDesc,
    PAINT_FLAG_HAS_FOCAL, PATTERN_UNCOLORED, PRINT_CMYK, PRINT_SPOT, PaintDesc, PaintKind,
    PathDesc, PatternDesc, PrintColorDesc, RunRec, SHADOW_INSET, ShadowDesc, ShapeKind, StrokeDesc,
    TransformRec,
};
pub use resolve::{
    ClipMask, ResolveParams, ResolveStats, ResolvedClip, ResolvedDraw, ResolvedKind, ResolvedLayer,
    ResolvedScene, ResolvedTag, Resolver,
};
pub use scene::{Scene, SceneMemory, color_from_record, color_space_from_u32};
pub use serialize::SceneDecodeError;
pub use style::{
    BoxShadow, Cap, ColorStop, ContentTag, Dash, DashPattern, DeviceShadow, DrawOptions,
    DropShadow, Extend, FillRule, FontIdentity, Glyph, GlyphOptions, Hinting, Join, LayerOptions,
    MAX_PATTERN_OVERLAP, MaskKind, OverprintMode, Paint, PaintColor, Sampling, SourceText,
    StrokeStyle, TextRenderMode, TextRun, Tiling,
};
pub use unit::SceneUnit;
pub use vector::{
    ClipElement, ClipView, DrawItem, GlyphRunView, Items, LayerIndex, LayerShadows, PathView,
    Stops, StrokeView, TextClip, UnitRequired, VectorBackend, VectorParams,
};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
