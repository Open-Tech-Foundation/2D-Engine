//! The CPU backend: stages 3 through 6 behind [`RasterBackend`], with
//! stage 2 run by [`Renderer`] (Doc 01 §6, D-81).

use alloc::vec::Vec;

use otf_2d_engine_color::{CmykConversion, Color, ColorSpace};
use otf_2d_engine_geom::{PathVerb, Point, Rect};
use otf_2d_engine_raster::{
    Binner, Capabilities, CoverageMask, DashSpec, FineStats, FineTables, Flattener,
    GradientGeometry, GradientPaint, GradientStop, ImageEdge, ImagePaint, ImageSource, Pipeline,
    RasterBackend, RenderError, RenderParams, RenderStats, Renderer, Segment, Simd, SolidPaint,
    Striper, StrokeSpec, SurfaceSize, TargetMut, clip_segments, render_gradient, render_image,
    render_solid_masked, render_solid_paint,
};
use otf_2d_engine_scene::{
    Cap, Extend, FillRule, ImageRef, JOIN_BEVEL, JOIN_ROUND, Join, NO_REF, PAINT_FLAG_HAS_FOCAL,
    PaintDesc, PaintKind, PathRef, ResolvedKind, ResolvedScene, Sampling, Scene, StrokeDesc,
    TransformRef, color_from_record,
};

/// The CPU renderer: stage 2 and the CPU backend.
pub type CpuRenderer = Renderer<CpuBackend>;

/// The CPU backend, with the workspace of stages 3 to 6 held for reuse.
///
/// Usually driven through [`CpuRenderer`], which adds stage 2. One per
/// rendering thread, kept alive across frames: that is what makes a
/// steady-state frame allocation-free (I-9).
#[derive(Debug)]
pub struct CpuBackend {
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

impl Default for CpuBackend {
    fn default() -> CpuBackend {
        CpuBackend::new()
    }
}

impl CpuBackend {
    /// A backend with its transfer tables built and every workspace empty.
    pub fn new() -> CpuBackend {
        CpuBackend {
            flattener: Flattener::default(),
            clipped: Vec::new(),
            binner: Binner::default(),
            striper: Striper::default(),
            tables: FineTables::new(),
            stops: Vec::new(),
            mask: alloc::boxed::Box::default(),
            mask_clip: None,
        }
    }

    /// The transfer-function tables, for encoding colours the same way the
    /// renderer does.
    pub fn tables(&self) -> &FineTables {
        &self.tables
    }

    /// Bytes held across frames by the workspaces of stages 3 to 6.
    pub fn memory_usage(&self) -> usize {
        self.flattener.memory_usage()
            + core::mem::size_of_val(&self.clipped[..])
            + self.binner.memory_usage()
            + self.striper.memory_usage()
            + self.stops.capacity() * core::mem::size_of::<GradientStop>()
            + self.mask.memory_usage()
    }
}

impl RasterBackend for CpuBackend {
    type Target<'t> = TargetMut<'t>;
    type Error = RenderError;

    fn rasterize(
        &mut self,
        resolved: &ResolvedScene<'_>,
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
        check_images(resolved.scene(), params.images)?;

        let simd = params.simd.resolve();
        let mut stats = RenderStats {
            simd,
            ..RenderStats::default()
        };

        let surface = SurfaceSize::new(params.width, params.height);
        let bounds = Rect::new(0.0, 0.0, params.width as f64, params.height as f64);
        target.clear(params.base_color, &self.tables);

        stats.draws_culled = resolved.stats().culled;
        self.mask_clip = None;

        for draw in resolved.draws() {
            let geometry = match draw.kind {
                ResolvedKind::Fill { rule, path } => Some((rule, Outline::Path(path), None)),
                // A stroke is a fill of its own outline, and the outline is
                // wound so that non-zero is the only rule that describes it:
                // the two sides of a bend overlap, and even-odd would punch
                // the overlap back out.
                ResolvedKind::Stroke { style, path } => resolved
                    .scene()
                    .strokes()
                    .get(style.index() as usize)
                    .map(|desc| (FillRule::NonZero, Outline::Path(path), Some(desc))),
                // An image draw fills the image's own rectangle, so its edge
                // is antialiased by the same coverage as any other shape.
                ResolvedKind::Image { image, .. } => {
                    Some((FillRule::NonZero, Outline::Image(image), None))
                }
                _ => None,
            };
            let Some((rule, outline, stroke)) = geometry else {
                // Glyphs arrive in M4 and layers in T3.7. A draw this build
                // cannot honour is counted, never guessed at.
                if !matches!(
                    draw.kind,
                    ResolvedKind::BeginLayer { .. } | ResolvedKind::EndLayer { .. }
                ) {
                    stats.draws_skipped += 1;
                }
                continue;
            };
            // The image rectangle's corners, when the outline is one.
            let corners: [f64; 8];
            let (verbs, points) = match outline {
                Outline::Path(path) => match resolved.scene().path(path) {
                    Some(view) => (view.raw_verbs(), view.raw_points()),
                    None => {
                        stats.draws_skipped += 1;
                        continue;
                    }
                },
                Outline::Image(image) => match image_size(params.images, image) {
                    Some((width, height)) => {
                        corners = [0.0, 0.0, width, 0.0, width, height, 0.0, height];
                        (&RECT_VERBS[..], &corners[..])
                    }
                    None => {
                        stats.draws_skipped += 1;
                        continue;
                    }
                },
            };
            let Some(paint) = draw_paint(resolved, draw, target, &self.tables, params.cmyk) else {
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
                    resolved,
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
                None => self
                    .flattener
                    .add_path(verbs, points, draw.transform, params.tolerance),
                Some(desc) => self.flattener.add_stroke(
                    verbs,
                    points,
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
                DrawPaint::Image {
                    image,
                    sampling,
                    transform,
                } => {
                    // An image draw is placed by the draw's own transform and
                    // shows its edge texels out to its antialiased rim; an
                    // image paint is placed inside the path's space and shows
                    // nothing beyond the image (D-85).
                    let (transform, alpha, edge) = match draw.kind {
                        ResolvedKind::Image { alpha, .. } => {
                            (draw.transform, alpha, ImageEdge::Clamp)
                        }
                        _ => (
                            resolved.scene().transform(transform).then(draw.transform),
                            1.0,
                            ImageEdge::Transparent,
                        ),
                    };
                    let paint = params
                        .images
                        .and_then(|images| images.image(image))
                        .and_then(|view| {
                            ImagePaint::new(view, transform, sampling, alpha, edge, target.format())
                        });
                    match paint {
                        Some(paint) => render_image(
                            target,
                            &strips,
                            &paint,
                            mask,
                            &self.tables,
                            simd,
                            params.threads,
                        ),
                        // Faded to nothing, or placed by a transform with no
                        // inverse: there is nothing to paint.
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

    fn capabilities(&self) -> Capabilities {
        let mut capabilities = Capabilities::NONE;
        capabilities.u8_pipeline = true;
        capabilities.path_clips = true;
        capabilities.strokes = true;
        capabilities.gradients = true;
        capabilities.images = true;
        capabilities.threads = true;
        capabilities.simd = Simd::detect().resolve();
        capabilities
    }

    fn memory_usage(&self) -> usize {
        CpuBackend::memory_usage(self)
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

/// What a draw's coverage is the fill of.
#[derive(Clone, Copy)]
enum Outline {
    /// A path from the scene.
    Path(PathRef),
    /// The rectangle `[0, w] × [0, h]` of an image from the caller.
    Image(ImageRef),
}

/// The verbs of a closed four-sided outline.
const RECT_VERBS: [u8; 5] = [
    PathVerb::MoveTo as u8,
    PathVerb::LineTo as u8,
    PathVerb::LineTo as u8,
    PathVerb::LineTo as u8,
    PathVerb::ClosePath as u8,
];

/// An image's size in image-space units, which are its texels.
fn image_size(images: Option<&dyn ImageSource>, image: ImageRef) -> Option<(f64, f64)> {
    let view = images?.image(image)?;
    Some((view.width as f64, view.height as f64))
}

/// Checks every image the scene uses before anything is drawn (I-8, D-85):
/// a render that cannot read one of them fails whole rather than drawing
/// around it. Read from the scene's paints rather than the resolved draws,
/// so whether a render fails never depends on what the damage culled.
fn check_images(scene: &Scene, images: Option<&dyn ImageSource>) -> Result<(), RenderError> {
    for desc in scene.paints() {
        if desc.kind != PaintKind::Image.to_u32() {
            continue;
        }
        let image = ImageRef::new(desc.image);
        let view = images
            .and_then(|images| images.image(image))
            .ok_or(RenderError::MissingImage(image))?;
        view.check()
            .map_err(|error| RenderError::InvalidImage { image, error })?;
    }
    Ok(())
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
    /// The view is looked up at stage 6, from the caller's source.
    Image {
        image: ImageRef,
        sampling: Sampling,
        /// Image space to path space, for an image paint.
        transform: TransformRef,
    },
}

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

/// The paint a draw uses, or `None` when it has none.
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
        PaintKind::Image => Some(DrawPaint::Image {
            image: ImageRef::new(desc.image),
            sampling: if desc.mode == Sampling::Nearest as u32 {
                Sampling::Nearest
            } else {
                Sampling::Bilinear
            },
            transform: TransformRef::new(desc.transform),
        }),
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
