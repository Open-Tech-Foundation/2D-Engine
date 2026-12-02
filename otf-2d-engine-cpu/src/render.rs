//! The CPU backend: stages 2 through 6, assembled (Doc 01 §6).

use alloc::vec::Vec;
use core::fmt;

use otf_2d_engine_color::{Color, ColorSpace};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_raster::{
    Binner, DEFAULT_TOLERANCE, DashSpec, FineStats, FineTables, Flattener, GradientGeometry,
    GradientPaint, GradientStop, Segment, Simd, SolidPaint, Striper, StrokeSpec, SurfaceSize,
    TargetMut, ThreadPool, TileGeometry, clip_segments, render_gradient, render_solid_paint,
};
use otf_2d_engine_scene::{
    Cap, Extend, FillRule, JOIN_BEVEL, JOIN_ROUND, Join, PAINT_FLAG_HAS_FOCAL, PaintDesc,
    PaintKind, ResolveParams, ResolvedKind, Resolver, Scene, StrokeDesc, color_from_record,
};

/// Which precision the fine stage works in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Pipeline {
    /// Pick per render. Today that always means [`Pipeline::U8`]; the choice
    /// becomes real when the `f32` pipeline lands in T3.8.
    #[default]
    Auto,
    /// 8-bit sRGB storage, linear-light blending.
    U8,
    /// 32-bit float, for wide gamut and heavy compositing. T3.8.
    F32,
}

/// How a scene is rendered onto a target.
#[derive(Clone, Copy)]
pub struct RenderParams<'a> {
    pub width: u32,
    pub height: u32,
    /// What the surface is cleared to before drawing.
    pub base_color: Color,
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
}

impl fmt::Debug for RenderParams<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderParams")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pipeline", &self.pipeline)
            .field("threaded", &self.threads.is_some())
            .field("simd", &self.simd)
            .field("tile", &self.tile)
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
            damage: None,
            threads: None,
            pipeline: Pipeline::Auto,
            bypass_caches: false,
            transform: Affine::IDENTITY,
            simd: Simd::detect(),
            tile: TileGeometry::DEFAULT,
            tolerance: DEFAULT_TOLERANCE,
        }
    }
}

/// Why a render could not be produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenderError {
    /// The target is not the size the parameters describe.
    TargetSize {
        expected: (u32, u32),
        found: (u32, u32),
    },
    /// A pipeline this build does not implement yet.
    UnsupportedPipeline(Pipeline),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetSize { expected, found } => write!(
                f,
                "target is {}×{}, parameters say {}×{}",
                found.0, found.1, expected.0, expected.1
            ),
            Self::UnsupportedPipeline(pipeline) => {
                write!(f, "{pipeline:?} is not implemented in this build")
            }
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
}

/// The CPU backend, with every stage's workspace held for reuse.
///
/// One per rendering thread, kept alive across frames: that is what makes a
/// steady-state frame allocation-free (I-9).
#[derive(Debug, Default)]
pub struct CpuRenderer {
    resolver: Resolver,
    flattener: Flattener,
    clipped: Vec<Segment>,
    binner: Binner,
    striper: Striper,
    tables: FineTables,
    /// The current gradient's stops, prepared. Reused across draws, so a
    /// gradient costs no allocation once it has grown (I-9).
    stops: Vec<GradientStop>,
}

impl CpuRenderer {
    pub fn new() -> CpuRenderer {
        CpuRenderer {
            tables: FineTables::new(),
            ..CpuRenderer::default()
        }
    }

    /// The transfer-function tables, for encoding colours the same way the
    /// renderer does.
    pub fn tables(&self) -> &FineTables {
        &self.tables
    }

    /// Renders `scene` onto `target`.
    pub fn render(
        &mut self,
        scene: &Scene,
        target: &mut TargetMut<'_>,
        params: &RenderParams<'_>,
    ) -> Result<RenderStats, RenderError> {
        if target.width() != params.width || target.height() != params.height {
            return Err(RenderError::TargetSize {
                expected: (params.width, params.height),
                found: (target.width(), target.height()),
            });
        }
        match params.pipeline {
            Pipeline::Auto | Pipeline::U8 => {}
            other => return Err(RenderError::UnsupportedPipeline(other)),
        }

        let simd = params.simd.resolve();
        let mut stats = RenderStats {
            simd,
            ..RenderStats::default()
        };

        let surface = SurfaceSize::new(params.width, params.height);
        let bounds = Rect::new(0.0, 0.0, params.width as f64, params.height as f64);
        target.clear(params.base_color, &self.tables);

        let mut resolve = ResolveParams::new(bounds).with_transform(params.transform);
        if let Some(damage) = params.damage {
            resolve = resolve.with_damage(damage);
        }
        let resolved = self.resolver.resolve(scene, &resolve);
        stats.draws_culled = resolved.stats().culled;

        for draw in resolved.draws() {
            let geometry = match draw.kind {
                ResolvedKind::Fill { rule, path } => Some((rule, path, None)),
                // A stroke is a fill of its own outline, and the outline is
                // wound so that non-zero is the only rule that describes it:
                // the two sides of a bend overlap, and even-odd would punch
                // the overlap back out.
                ResolvedKind::Stroke { style, path } => resolved
                    .scene()
                    .strokes()
                    .get(style.index() as usize)
                    .map(|desc| (FillRule::NonZero, path, Some(desc))),
                _ => None,
            };
            let Some((rule, path, stroke)) = geometry else {
                // Glyphs, images and layers arrive in M4. A draw this build
                // cannot honour is counted, never guessed at.
                if !matches!(
                    draw.kind,
                    ResolvedKind::BeginLayer { .. } | ResolvedKind::EndLayer { .. }
                ) {
                    stats.draws_skipped += 1;
                }
                continue;
            };
            let Some(view) = resolved.scene().path(path) else {
                stats.draws_skipped += 1;
                continue;
            };
            let Some(paint) = draw_paint(&resolved, draw, target, &self.tables) else {
                stats.draws_skipped += 1;
                continue;
            };

            // Stage 3.
            self.flattener.reset();
            match stroke {
                None => self.flattener.add_path(
                    view.raw_verbs(),
                    view.raw_points(),
                    draw.transform,
                    params.tolerance,
                ),
                Some(desc) => self.flattener.add_stroke(
                    view.raw_verbs(),
                    view.raw_points(),
                    draw.transform,
                    params.tolerance,
                    &stroke_spec(desc, resolved.scene().stroke_dash(desc)),
                ),
            }

            // The clip is a rectangle, so clipping is exact: fold the geometry
            // into the rect and the antialiasing of its edges falls out of the
            // same coverage the fill already computes. Stage 6 needs no notion
            // of clipping at all.
            let clip = resolved.clip(draw).rect.intersect(bounds);
            if clip.is_empty() {
                continue;
            }
            clip_segments(
                self.flattener.segments(),
                clip.x0 as f32,
                clip.y0 as f32,
                clip.x1 as f32,
                clip.y1 as f32,
                &mut self.clipped,
            );
            stats.segments_flattened += self.clipped.len();
            if self.clipped.is_empty() {
                continue;
            }

            // Stages 4 and 5.
            let bins = self.binner.bin(&self.clipped, params.tile, surface);
            stats.tiles_rasterized += bins.stats().tiles;
            let strips = self.striper.generate(&bins, rule);

            // Stage 6.
            let fine = match paint {
                DrawPaint::Solid(paint) => {
                    render_solid_paint(target, &strips, &paint, &self.tables, simd, params.threads)
                }
                DrawPaint::Gradient {
                    geometry,
                    extend,
                    desc,
                } => {
                    GradientStop::prepare_into(
                        resolved.scene().paint_stops(desc).iter().map(|stop| {
                            (stop.offset, color_from_record(stop.color, stop.color_space))
                        }),
                        &mut self.stops,
                    );
                    match GradientPaint::new(
                        geometry,
                        extend,
                        draw.transform,
                        &self.stops,
                        target.format(),
                    ) {
                        Some(gradient) => render_gradient(
                            target,
                            &strips,
                            &gradient,
                            &self.tables,
                            simd,
                            params.threads,
                        ),
                        // No stops, or a transform with no inverse: nothing to
                        // paint, and the draw covered nothing anyway.
                        None => FineStats::default(),
                    }
                }
            };
            stats.alpha_pixels += fine.pixels_blended;
            stats.solid_pixels += fine.pixels_stored;
            stats.draws_resolved += 1;
        }

        stats.peak_memory = self.memory_usage();
        Ok(stats)
    }

    /// Bytes held across frames by the stage workspaces.
    pub fn memory_usage(&self) -> usize {
        self.resolver.memory_usage()
            + self.flattener.memory_usage()
            + core::mem::size_of_val(&self.clipped[..])
            + self.binner.memory_usage()
            + self.striper.memory_usage()
            + self.stops.capacity() * core::mem::size_of::<GradientStop>()
    }
}

/// The stroke style, as stage 3 asks for it.
///
/// The scene stores the discriminants flat, so this is where they become the
/// types again; an unknown one is a round join, which is the shape that is
/// never wrong for any corner.
fn stroke_spec<'a>(desc: &StrokeDesc, dash: &'a [f32]) -> StrokeSpec<'a> {
    StrokeSpec {
        width: desc.width as f64,
        join: match desc.join {
            JOIN_BEVEL => Join::Bevel,
            JOIN_ROUND => Join::Round,
            _ => Join::Miter {
                limit: desc.miter_limit,
            },
        },
        start_cap: cap_from(desc.start_cap),
        end_cap: cap_from(desc.end_cap),
        // The scene stores no pattern for a solid stroke, so an empty one is
        // the only way to say so.
        dash: (!dash.is_empty()).then_some(DashSpec {
            pattern: dash,
            offset: desc.dash_offset as f64,
        }),
    }
}

fn cap_from(discriminant: u32) -> Cap {
    match discriminant {
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Butt,
    }
}

/// A draw's paint, as stage 6 takes it.
enum DrawPaint<'a> {
    Solid(SolidPaint),
    /// Stops are prepared at stage 6, into the renderer's reused buffer.
    Gradient {
        geometry: GradientGeometry,
        extend: Extend,
        desc: &'a PaintDesc,
    },
}

/// The paint a draw uses, or `None` when it is one this build does not
/// implement yet — images are T3.6 — or has no paint at all.
fn draw_paint<'a>(
    resolved: &otf_2d_engine_scene::ResolvedScene<'a>,
    draw: &otf_2d_engine_scene::ResolvedDraw,
    target: &TargetMut<'_>,
    tables: &FineTables,
) -> Option<DrawPaint<'a>> {
    let desc = draw
        .paint
        .get()
        .and_then(|index| resolved.scene().paints().get(index))?;
    let [g0, g1, g2, g3, g4, _] = desc.geometry;
    match PaintKind::from_u32(desc.kind)? {
        PaintKind::Solid => {
            let color = color_from_record(desc.color, desc.color_space);
            Some(DrawPaint::Solid(SolidPaint::new(
                color.convert_to(ColorSpace::Srgb),
                target.format(),
                tables,
            )))
        }
        PaintKind::LinearGradient => Some(DrawPaint::Gradient {
            geometry: GradientGeometry::Linear {
                start: Point::new(g0, g1),
                end: Point::new(g2, g3),
            },
            extend: extend_from(desc.mode),
            desc,
        }),
        PaintKind::RadialGradient => {
            let center = Point::new(g0, g1);
            let focal = if desc.flags & PAINT_FLAG_HAS_FOCAL != 0 {
                Point::new(g3, g4)
            } else {
                center
            };
            Some(DrawPaint::Gradient {
                geometry: GradientGeometry::Radial {
                    center,
                    radius: g2,
                    focal,
                },
                extend: extend_from(desc.mode),
                desc,
            })
        }
        PaintKind::Image => None,
    }
}

/// The extend mode a paint record stores; an unknown one is `Pad`, which
/// holds the end stops and so is never wildly wrong.
fn extend_from(mode: u32) -> Extend {
    match mode {
        1 => Extend::Repeat,
        2 => Extend::Reflect,
        _ => Extend::Pad,
    }
}
