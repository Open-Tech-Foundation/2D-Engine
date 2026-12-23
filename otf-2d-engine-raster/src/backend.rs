//! The seam between stage 2 and a raster backend (Doc 02 §7, D-81).
//!
//! [`Renderer`] owns stage 2 and hands each frame's [`ResolvedScene`] to a
//! [`RasterBackend`], which runs whatever stages it implements and writes
//! pixels. The parameters, statistics and errors are the backend-neutral
//! types every raster backend shares.

use alloc::boxed::Box;
use core::fmt;

use otf_2d_engine_color::{CmykConversion, CmykTableError, Color};
use otf_2d_engine_geom::{Affine, Rect};
use otf_2d_engine_scene::{
    FontIdentity, FontRef, ImageRef, PatternRef, ResolveParams, ResolvedScene, Resolver, Scene,
};

use crate::{
    DEFAULT_TOLERANCE, FontRegistry, GlyphError, ImageError, ImageSource, PixelFormat, Simd,
    ThreadPool, TileGeometry,
};

/// Which precision the fine stage works in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Pipeline {
    /// Pick per render (D-87): [`Pipeline::F32`] when the target is
    /// [`PixelFormat::Rgba32FPremul`] or any colour the scene draws with — a
    /// paint, a gradient stop, the base colour, a CMYK table's output — is
    /// Display P3 or Rec.2020; otherwise [`Pipeline::U8`]. Translucency and
    /// layers alone stay on `U8`. [`RenderStats::pipeline`] says which ran.
    #[default]
    Auto,
    /// 8-bit sRGB storage, linear-light blending. Needs an 8-bit target.
    U8,
    /// `f32` linear light from paint to pixel, extended sRGB, unclamped
    /// (D-87). Into an [`PixelFormat::Rgba32FPremul`] target directly; into
    /// an 8-bit one through a float working buffer encoded at the end.
    F32,
}

/// What a scene is drawn onto (D-107).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Backdrop {
    /// The target is cleared to [`RenderParams::base_color`] first.
    #[default]
    BaseColor,
    /// The pixels the target already holds, as drawing on a Canvas keeps
    /// them. Blend modes and knockout groups see them; an isolated group
    /// still starts transparent.
    ///
    /// They are read as the target's format says a render leaves them, so a
    /// scene can be drawn onto an earlier render. An 8-bit target holds
    /// premultiplied sRGB for a scene that blends in sRGB, and the sRGB
    /// encoding of premultiplied linear light for a linear-light scene; the
    /// two agree on opaque pixels. A float target holds linear light for
    /// either, and is converted to blend in sRGB.
    ///
    /// A pixel nothing is drawn on keeps its exact bytes, as do the pixels
    /// outside [`RenderParams::damage`] and those of a window that lie past
    /// the surface.
    Target,
}

/// How a scene is rendered onto a target.
#[derive(Clone, Copy)]
pub struct RenderParams<'a> {
    pub width: u32,
    pub height: u32,
    /// What the surface is cleared to before drawing. Not used with
    /// [`Backdrop::Target`].
    pub base_color: Color,
    /// Whether the target is cleared or drawn onto as it is.
    pub backdrop: Backdrop,
    /// `None` renders the whole surface. `Some` is an incremental redraw.
    pub damage: Option<Rect>,
    /// Caller-supplied. `None` is single-threaded — the engine spawns nothing.
    pub threads: Option<&'a dyn ThreadPool>,
    pub pipeline: Pipeline,
    /// Doc 01 P5: disables every cache, for reference output.
    pub bypass_caches: bool,
    /// Scene-to-device transform: DPI scaling, canvas placement.
    pub transform: Affine,
    /// Which stage 6 kernel to use. `Simd::detect()` by default.
    pub simd: Simd,
    /// Tile geometry (Q-01), a parameter rather than a constant.
    pub tile: TileGeometry,
    /// Flattening error in device pixels.
    pub tolerance: f64,
    /// How CMYK colours become RGB (D-67). `None` is the naive formula into
    /// sRGB; `otf-pdf` passes a table built from an output-intent profile.
    /// Checked before anything is drawn.
    pub cmyk: Option<&'a CmykConversion<'a>>,
    /// The pixels behind the scene's [`ImageRef`]s (D-84, D-85). `None` for
    /// a scene that draws no image. Every image the scene uses is checked
    /// before anything is drawn.
    pub images: Option<&'a dyn ImageSource>,
    /// The fonts behind the scene's [`FontRef`]s (D-91). `None` for a scene
    /// that draws no text. Every font a glyph run uses is checked before
    /// anything is drawn.
    pub fonts: Option<&'a dyn FontRegistry>,
}

impl fmt::Debug for RenderParams<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderParams")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("backdrop", &self.backdrop)
            .field("pipeline", &self.pipeline)
            .field("threaded", &self.threads.is_some())
            .field("simd", &self.simd)
            .field("tile", &self.tile)
            .field("images", &self.images.is_some())
            .field("fonts", &self.fonts.is_some())
            .finish_non_exhaustive()
    }
}

impl RenderParams<'_> {
    /// Whole-surface defaults: transparent base, no damage, no threads.
    pub fn new(width: u32, height: u32) -> RenderParams<'static> {
        RenderParams {
            width,
            height,
            base_color: Color::TRANSPARENT,
            backdrop: Backdrop::BaseColor,
            damage: None,
            threads: None,
            pipeline: Pipeline::Auto,
            bypass_caches: false,
            transform: Affine::IDENTITY,
            simd: Simd::detect(),
            tile: TileGeometry::DEFAULT,
            tolerance: DEFAULT_TOLERANCE,
            cmyk: None,
            images: None,
            fonts: None,
        }
    }
}

/// Why a render could not be produced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenderError {
    /// The target is not the size the parameters describe.
    TargetSize {
        expected: (u32, u32),
        found: (u32, u32),
    },
    /// A pipeline this build does not implement yet.
    UnsupportedPipeline(Pipeline),
    /// The pipeline cannot write the target's format: [`Pipeline::U8`] into
    /// a [`PixelFormat::Rgba32FPremul`] target.
    PipelineTarget {
        pipeline: Pipeline,
        format: PixelFormat,
    },
    /// [`RenderParams::cmyk`] cannot be interpolated.
    InvalidCmykTable(CmykTableError),
    /// The scene draws an image that [`RenderParams::images`] does not have,
    /// or there is no image source at all.
    MissingImage(ImageRef),
    /// The pixels lent for an image cannot be read as described.
    InvalidImage { image: ImageRef, error: ImageError },
    /// One step of a tiling pattern, at the size it is drawn, would take
    /// more memory than [`crate::MAX_PATTERN_CELL_BYTES`] (D-105). `width`
    /// and `height` are its pixels, saturated.
    PatternTooLarge {
        pattern: PatternRef,
        width: u32,
        height: u32,
    },
    /// What casts a shadow into the surface, or into a pattern's cell, would
    /// take more memory than [`crate::MAX_LAYER_BYTES`] allows (D-110): text
    /// or an image under a shadow moved very far. `width` and `height` are
    /// its pixels, saturated.
    LayerTooLarge { width: u32, height: u32 },
    /// The scene draws text in a font [`RenderParams::fonts`] does not have,
    /// or there is no font registry at all.
    MissingFont(FontRef),
    /// A glyph run's font cannot be drawn from at its variation values.
    InvalidFont { font: FontRef, error: GlyphError },
    /// The font lent for a handle is not the face the scene recorded for it
    /// (D-97): fonts lent in another order, or another collection. `expected`
    /// is `None` when the scene records no face for the handle.
    FontMismatch {
        font: FontRef,
        expected: Option<FontIdentity>,
        found: FontIdentity,
    },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PatternTooLarge {
                pattern,
                width,
                height,
            } => write!(
                f,
                "a step of pattern {pattern:?} is {width}×{height} pixels, over the memory limit"
            ),
            Self::LayerTooLarge { width, height } => write!(
                f,
                "what casts a shadow is {width}×{height} pixels, over the memory limit"
            ),
            Self::TargetSize { expected, found } => write!(
                f,
                "target is {}×{}, parameters say {}×{}",
                found.0, found.1, expected.0, expected.1
            ),
            Self::UnsupportedPipeline(pipeline) => {
                write!(f, "{pipeline:?} is not implemented in this build")
            }
            Self::PipelineTarget { pipeline, format } => {
                write!(
                    f,
                    "the {pipeline:?} pipeline cannot write {format:?} pixels"
                )
            }
            Self::InvalidCmykTable(error) => write!(f, "CMYK conversion: {error}"),
            Self::MissingImage(image) => write!(f, "no pixels for image {}", image.index()),
            Self::InvalidImage { image, error } => {
                write!(f, "image {}: {error}", image.index())
            }
            Self::MissingFont(font) => write!(f, "no font for font {}", font.index()),
            Self::InvalidFont { font, error } => write!(f, "font {}: {error}", font.index()),
            Self::FontMismatch { font, expected, .. } => match expected {
                Some(_) => write!(
                    f,
                    "font {} is not the face the scene was built with",
                    font.index()
                ),
                None => write!(f, "the scene records no face for font {}", font.index()),
            },
        }
    }
}

impl core::error::Error for RenderError {}

/// What one render did.
///
/// Not optional telemetry: this is how the caching work in Doc 03 is validated
/// and how performance regressions are caught (Doc 02 §7). It ships in release
/// builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderStats {
    pub draws_resolved: usize,
    pub draws_culled: usize,
    pub draws_skipped: usize,
    pub segments_flattened: usize,
    pub tiles_rasterized: usize,
    pub tiles_from_cache: usize,
    pub alpha_pixels: usize,
    pub solid_pixels: usize,
    pub peak_memory: usize,
    pub simd: Simd,
    /// Clip masks rasterized. A rectangular clip is folded into the geometry
    /// and never builds one, so this counts only path clips — and each once,
    /// however many consecutive draws share it.
    pub clip_masks: usize,
    /// Draws composited through a clip mask.
    pub draws_masked: usize,
    /// Layers drawn into a buffer and composited down: those with group
    /// opacity. A layer at full opacity needs no buffer and is not counted.
    pub layers_composited: usize,
    /// The pipeline that ran: [`Pipeline::U8`] or [`Pipeline::F32`], never
    /// `Auto`.
    pub pipeline: Pipeline,
    /// Glyphs drawn from cached coverage.
    pub glyphs_cached: usize,
    /// Glyphs rasterized this render: cache misses, and every glyph when
    /// caches are bypassed.
    pub glyphs_rasterized: usize,
    /// Glyphs that drew nothing: no outline in the font, or a damaged one.
    pub glyphs_skipped: usize,
}

/// What a raster backend can draw in this build.
///
/// For a caller choosing a backend, and for a vector writer deciding what to
/// rasterize itself (D-62). Fields are added as backends grow; build one with
/// [`Capabilities::NONE`] and set what holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Capabilities {
    /// [`Pipeline::U8`]: 8-bit sRGB storage, linear-light blending.
    pub u8_pipeline: bool,
    /// [`Pipeline::F32`].
    pub f32_pipeline: bool,
    /// Non-rectangular clips, as coverage masks.
    pub path_clips: bool,
    /// Strokes, dashes included.
    pub strokes: bool,
    /// Linear and radial gradients.
    pub gradients: bool,
    /// Layers composited with their blend mode and alpha.
    pub layers: bool,
    /// Glyph runs.
    pub glyphs: bool,
    /// Image draws.
    pub images: bool,
    /// Splits a frame across [`RenderParams::threads`].
    pub threads: bool,
    /// The fastest stage 6 kernel this machine runs.
    pub simd: Simd,
}

impl Capabilities {
    /// Nothing supported, scalar: the starting point for a backend's own.
    pub const NONE: Capabilities = Capabilities {
        u8_pipeline: false,
        f32_pipeline: false,
        path_clips: false,
        strokes: false,
        gradients: false,
        layers: false,
        glyphs: false,
        images: false,
        threads: false,
        simd: Simd::Scalar,
    };
}

/// A backend that turns a resolved scene into pixels.
///
/// Attaches after stage 2 (D-81): the CPU backend bins per draw, so there is
/// no frame-wide `TileBins` to hand over yet. Construction is the backend's
/// own business; rendering is generic.
pub trait RasterBackend {
    /// What it draws into. Borrowed per frame, hence the lifetime.
    type Target<'t>;
    /// Why a frame could not be drawn.
    type Error;

    /// Draws one resolved frame. `resolved` was resolved over `params`'
    /// surface, damage and transform; the backend checks the target against
    /// `params` before drawing anything.
    fn rasterize(
        &mut self,
        resolved: &ResolvedScene<'_>,
        target: &mut Self::Target<'_>,
        params: &RenderParams<'_>,
    ) -> Result<RenderStats, Self::Error>;

    /// What this backend draws.
    fn capabilities(&self) -> Capabilities;

    /// Bytes held across frames.
    fn memory_usage(&self) -> usize;
}

/// Stage 2 and a raster backend, kept alive across frames.
///
/// One per rendering thread: holding every workspace for reuse is what makes
/// a steady-state frame allocation-free (I-9).
#[derive(Debug, Default)]
pub struct Renderer<B> {
    /// Boxed (D-80): inline, stage 2's lists moved the backend's hot
    /// workspaces and cost small fills 3%, measured side by side.
    resolver: Box<Resolver>,
    backend: B,
}

impl<B: RasterBackend + Default> Renderer<B> {
    /// A renderer over the backend's default construction.
    pub fn new() -> Renderer<B> {
        Renderer::with_backend(B::default())
    }
}

impl<B: RasterBackend> Renderer<B> {
    /// A renderer over a backend built by the caller.
    pub fn with_backend(backend: B) -> Renderer<B> {
        Renderer {
            resolver: Box::default(),
            backend,
        }
    }

    /// The backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The backend, mutably.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// The backend, giving up stage 2's workspace.
    pub fn into_backend(self) -> B {
        self.backend
    }

    /// Renders `scene` onto `target`: resolves it over the surface, damage
    /// and transform in `params`, then hands it to the backend.
    pub fn render(
        &mut self,
        scene: &Scene,
        target: &mut B::Target<'_>,
        params: &RenderParams<'_>,
    ) -> Result<RenderStats, B::Error> {
        let bounds = Rect::new(0.0, 0.0, params.width as f64, params.height as f64);
        let mut resolve = ResolveParams::new(bounds).with_transform(params.transform);
        if let Some(damage) = params.damage {
            resolve = resolve.with_damage(damage);
        }
        let resolved = self.resolver.resolve(scene, &resolve);
        let mut stats = self.backend.rasterize(&resolved, target, params)?;
        stats.peak_memory += self.resolver.memory_usage();
        Ok(stats)
    }

    /// Bytes held across frames, stage 2 included.
    pub fn memory_usage(&self) -> usize {
        self.resolver.memory_usage() + self.backend.memory_usage()
    }
}
