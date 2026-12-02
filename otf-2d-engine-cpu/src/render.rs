//! The CPU backend: stages 2 through 6, assembled (Doc 01 §6).

use alloc::vec::Vec;
use core::fmt;

use otf_2d_engine_color::{CmykConversion, CmykTableError, Color, ColorSpace};
use otf_2d_engine_geom::{Affine, Point, Rect};
use otf_2d_engine_raster::{
    Binner, CoverageMask, DEFAULT_TOLERANCE, DashSpec, FineStats, FineTables, Flattener,
    GradientGeometry, GradientPaint, GradientStop, Segment, Simd, SolidPaint, Striper, StrokeSpec,
    SurfaceSize, TargetMut, ThreadPool, TileGeometry, clip_segments, render_gradient,
    render_solid_masked, render_solid_paint,
};
use otf_2d_engine_scene::{
    Cap, Extend, FillRule, JOIN_BEVEL, JOIN_ROUND, Join, NO_REF, PAINT_FLAG_HAS_FOCAL, PaintDesc,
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
    /// How CMYK colours become RGB (D-67). `None` is the naive formula into
    /// sRGB; `otf-pdf` passes a table built from an output-intent profile.
    /// Checked before anything is drawn.
    pub cmyk: Option<&'a CmykConversion<'a>>,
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
            cmyk: None,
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
    /// [`RenderParams::cmyk`] cannot be interpolated.
    InvalidCmykTable(CmykTableError),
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
            Self::InvalidCmykTable(error) => write!(f, "CMYK conversion: {error}"),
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
}

/// The CPU backend, with every stage's workspace held for reuse.
///
/// One per rendering thread, kept alive across frames: that is what makes a
/// steady-state frame allocation-free (I-9).
#[derive(Debug, Default)]
pub struct CpuRenderer {
    /// Boxed like the mask (D-75, D-80): stage 2 runs once per frame, and
    /// inline, the tag lists TV.8 added to it moved the hot workspaces and
    /// cost small fills 3%, measured side by side.
    resolver: alloc::boxed::Box<Resolver>,
    flattener: Flattener,
    clipped: Vec<Segment>,
    binner: Binner,
    striper: Striper,
    tables: FineTables,
    /// The current gradient's stops, prepared. Reused across draws, so a
    /// gradient costs no allocation once it has grown (I-9).
    stops: Vec<GradientStop>,
    /// The clip mask of the current non-rectangular clip, reused across
    /// draws and frames. Boxed for the reason the stroker is (D-70, D-75):
    /// inline, its 64 bytes moved the hot workspaces and cost unclipped
    /// fills 7%, measured side by side.
    mask: alloc::boxed::Box<CoverageMask>,
    /// Which resolved clip `mask` holds this frame, so consecutive draws
    /// under one clip rasterize it once.
    mask_clip: Option<u32>,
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
        if let Some(table) = params.cmyk {
            table.validate().map_err(RenderError::InvalidCmykTable)?;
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
        self.mask_clip = None;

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
            let Some(paint) = draw_paint(&resolved, draw, target, &self.tables, params.cmyk) else {
                stats.draws_skipped += 1;
                continue;
            };

            // The clip's rectangular part — the target, the damage region and
            // every rect clip, plus the bounds of any path clips.
            let resolved_clip = resolved.clip(draw);
            let clip = resolved_clip.rect.intersect(bounds);
            if clip.is_empty() {
                continue;
            }

            // A path clip becomes a coverage mask over that rectangle, built
            // before the draw's own geometry because it borrows the same
            // stage 3–5 workspaces.
            let masked = !resolved_clip.is_rectangular();
            // Without a mask the rect clips exactly. With one, the draw is
            // cut to the rect clips alone, and to the mask's bounds only on
            // whole pixels, where a cut changes no coverage; the mask carries
            // the path's edge (see `ResolvedClip::exact`).
            let cut = if masked {
                resolved_clip
                    .exact
                    .intersect(bounds)
                    .intersect(pixel_bounds(clip))
            } else {
                clip
            };
            if cut.is_empty() {
                continue;
            }
            if masked && self.mask_clip != Some(draw.clip) {
                build_mask(
                    MaskWorkspace {
                        mask: &mut self.mask,
                        flattener: &mut self.flattener,
                        clipped: &mut self.clipped,
                        binner: &mut self.binner,
                        striper: &mut self.striper,
                    },
                    &resolved,
                    &resolved_clip,
                    pixel_bounds(clip),
                    params,
                    surface,
                );
                self.mask_clip = Some(draw.clip);
                stats.clip_masks += 1;
            }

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

            // The rectangle clips exactly: fold the geometry into it and the
            // antialiasing of its edges falls out of the same coverage the
            // fill already computes. Stage 6 hears of a clip only when it has
            // a mask.
            clip_segments(
                self.flattener.segments(),
                cut.x0 as f32,
                cut.y0 as f32,
                cut.x1 as f32,
                cut.y1 as f32,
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
            let mask = masked.then_some(&*self.mask);
            if masked {
                stats.draws_masked += 1;
            }
            let fine = match paint {
                DrawPaint::Solid(paint) => match mask {
                    None => render_solid_paint(
                        target,
                        &strips,
                        &paint,
                        &self.tables,
                        simd,
                        params.threads,
                    ),
                    Some(mask) => render_solid_masked(
                        target,
                        &strips,
                        &paint,
                        mask,
                        &self.tables,
                        simd,
                        params.threads,
                    ),
                },
                DrawPaint::Gradient {
                    geometry,
                    extend,
                    desc,
                } => {
                    GradientStop::prepare_into(
                        resolved.scene().paint_stops(desc).iter().map(|stop| {
                            let color = if stop.print_color == NO_REF {
                                color_from_record(stop.color, stop.color_space)
                            } else {
                                print_to_rgb(resolved.scene().stop_color(stop), params.cmyk)
                            };
                            (stop.offset, color)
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
                            mask,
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
            + self.mask.memory_usage()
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

/// The whole pixels `rect` touches. `rect` is non-empty and inside the
/// target.
fn pixel_bounds(rect: Rect) -> Rect {
    Rect::new(
        rect.x0.floor(),
        rect.y0.floor(),
        rect.x1.ceil(),
        rect.y1.ceil(),
    )
}

/// The stage 3–5 workspaces a clip mask is rasterized with, borrowed apart
/// from the resolver whose output it reads.
struct MaskWorkspace<'a> {
    mask: &'a mut CoverageMask,
    flattener: &'a mut Flattener,
    clipped: &'a mut Vec<Segment>,
    binner: &'a mut Binner,
    striper: &'a mut Striper,
}

/// Rasterizes the path clips of `resolved_clip` into `work.mask`, over
/// the pixels of `rect`, which lies on whole pixels.
///
/// Each path is filled non-zero (D-73) under its own transform by stages
/// 3–5 and multiplied in: nested clips intersect. Cutting a path to `rect`
/// changes no coverage inside it, because `rect` is pixel-aligned; the rect
/// clips' own fractional edges are applied once, to the draw.
fn build_mask(
    work: MaskWorkspace<'_>,
    resolved: &otf_2d_engine_scene::ResolvedScene<'_>,
    resolved_clip: &otf_2d_engine_scene::ResolvedClip,
    rect: Rect,
    params: &RenderParams<'_>,
    surface: SurfaceSize,
) {
    // `rect` is whole pixels inside the target, so the casts are exact.
    let x0 = rect.x0 as u32;
    let y0 = rect.y0 as u32;
    let x1 = (rect.x1 as u32).min(surface.width);
    let y1 = (rect.y1 as u32).min(surface.height);
    work.mask
        .reset(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0));

    for clip_mask in resolved.clip_masks(resolved_clip) {
        let Some(view) = resolved.scene().path(clip_mask.path) else {
            continue;
        };
        work.flattener.reset();
        work.flattener.add_path(
            view.raw_verbs(),
            view.raw_points(),
            clip_mask.transform,
            params.tolerance,
        );
        clip_segments(
            work.flattener.segments(),
            rect.x0 as f32,
            rect.y0 as f32,
            rect.x1 as f32,
            rect.y1 as f32,
            work.clipped,
        );
        let bins = work.binner.bin(work.clipped, params.tile, surface);
        let strips = work.striper.generate(&bins, FillRule::NonZero);
        work.mask.intersect(&strips);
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
/// A CMYK or spot colour as RGB: CMYK through `cmyk` (or the naive formula),
/// a spot as its alternate (D-64). Kept out of line so the RGB path, which
/// nearly every draw takes, compiles as it did before print colours.
#[cold]
#[inline(never)]
fn print_to_rgb(
    color: otf_2d_engine_scene::PaintColor,
    cmyk: Option<&CmykConversion<'_>>,
) -> Color {
    color.to_rgb(cmyk)
}

fn draw_paint<'a>(
    resolved: &otf_2d_engine_scene::ResolvedScene<'a>,
    draw: &otf_2d_engine_scene::ResolvedDraw,
    target: &TargetMut<'_>,
    tables: &FineTables,
    cmyk: Option<&CmykConversion<'_>>,
) -> Option<DrawPaint<'a>> {
    let desc = draw
        .paint
        .get()
        .and_then(|index| resolved.scene().paints().get(index))?;
    let [g0, g1, g2, g3, g4, _] = desc.geometry;
    match PaintKind::from_u32(desc.kind)? {
        PaintKind::Solid => {
            let color = if desc.print_color == NO_REF {
                color_from_record(desc.color, desc.color_space)
            } else {
                print_to_rgb(resolved.scene().paint_color(desc)?, cmyk)
            };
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
