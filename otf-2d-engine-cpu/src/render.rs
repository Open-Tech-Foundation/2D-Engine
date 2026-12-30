//! The CPU backend: stages 3 through 6 behind [`RasterBackend`], with
//! stage 2 run by [`Renderer`] (Doc 01 §6, D-81).

use alloc::vec::Vec;

use otf_2d_engine_cache::{CacheBudgets, CacheStats};
use otf_2d_engine_color::{
    BlendMode, BlendSpace, CmykConversion, Color, ColorSpace, linear_to_srgb8, src_over_premul,
};
use otf_2d_engine_geom::{Affine, PathVerb, Point, Rect, Vec2};
use otf_2d_engine_raster::otf_fonts_core::Rgba;
use otf_2d_engine_raster::{
    Backdrop, Binner, Capabilities, CoverageMask, DashSpec, EffectWork, FineStats, FineTables,
    Flattener, FloatSolid, GradientGeometry, GradientPaint, GradientStop, GroupComposite,
    ImageEdge, ImagePaint, ImageSource, MAX_LAYER_BYTES, MaskPixels, PatternCell, PatternPaint,
    Pipeline, PixelFormat, RasterBackend, RenderError, RenderParams, RenderStats, Renderer,
    Segment, ShadowCast, ShadowPaint, ShadowTables, Simd, SolidPaint, Striper, Strips, StrokeSpec,
    SurfaceSize, TargetMut, cast_shadows, clip_layer, clip_segments, composite_group,
    composite_layer, composite_layer_f32, decode_f32_in, decode_premul, encode_f32_in,
    encode_f32_onto, mask_layer, render_gradient, render_gradient_f32, render_image,
    render_image_f32, render_pattern, render_pattern_f32, render_shadow, render_shadow_f32,
    render_solid_f32, render_solid_masked, render_solid_paint,
};
use otf_2d_engine_scene::{
    BoxShadow, Cap, DrawKind, Extend, FillRule, ImageRef, JOIN_BEVEL, JOIN_ROUND, Join, MaskKind,
    NO_REF, PAINT_FLAG_HAS_FOCAL, PaintDesc, PaintKind, PaintRef, PathRef, PatternRef,
    ResolveParams, ResolvedDraw, ResolvedKind, ResolvedLayer, ResolvedScene, Resolver, Sampling,
    Scene, StrokeDesc, TextRenderMode, TransformRef, color_from_record, color_space_from_u32,
};

use crate::text::{Raster, Text};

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
    /// The tables for the scene being drawn, and the other space's, kept
    /// so a change of space between frames swaps rather than rebuilds them
    /// (D-100).
    tables: FineTables,
    other_tables: alloc::boxed::Box<FineTables>,
    /// The current gradient's stops, prepared. Reused across draws, so a
    /// gradient costs no allocation once it has grown (I-9).
    stops: Vec<GradientStop>,
    /// The current shadow's tabulated factors (D-99), reused like `stops`.
    /// Boxed, like the mask below, to keep the hot fields where they were.
    shadows: alloc::boxed::Box<ShadowTables>,
    /// The clip mask of the current non-rectangular clip, reused across
    /// draws and frames. Boxed for the reason the stroker is (D-70, D-75):
    /// inline, its 64 bytes moved the hot workspaces and cost unclipped
    /// fills 7%, measured side by side.
    mask: alloc::boxed::Box<CoverageMask>,
    /// Which resolved clip `mask` holds this frame, so consecutive draws
    /// under one clip rasterize it once.
    mask_clip: Option<u32>,
    /// Draws give their shape, not their colour: every paint is opaque
    /// (D-104). Set only inside `draw_shape`.
    shape: bool,
    /// Buffers for layers with group opacity (T3.7). Boxed for the reason
    /// `mask` is: it keeps the hot workspaces where they were.
    layers: alloc::boxed::Box<LayerStack>,
    /// The glyph cache and its workspaces (T4.2). Boxed for the reason
    /// `mask` is.
    text: alloc::boxed::Box<Text>,
    /// Draws the cells of tiling patterns (D-105); made by the first scene
    /// that uses one.
    pattern: Option<alloc::boxed::Box<PatternWorker>>,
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
            other_tables: alloc::boxed::Box::new(FineTables::for_space(BlendSpace::Srgb)),
            stops: Vec::new(),
            shadows: alloc::boxed::Box::default(),
            mask: alloc::boxed::Box::default(),
            mask_clip: None,
            shape: false,
            layers: alloc::boxed::Box::default(),
            text: alloc::boxed::Box::default(),
            pattern: None,
        }
    }

    /// What the caches have done since this backend was made (Doc 03 §6).
    pub fn cache_stats(&self) -> CacheStats {
        self.text.stats()
    }

    /// Drops every cached glyph and resolved font. The next render
    /// rasterizes what it draws again.
    pub fn clear_caches(&mut self) {
        self.text.clear_cache();
    }

    /// Sets how much the caches may hold (Doc 03 §6), dropping what they
    /// hold now. The glyph coverage and colour glyph budgets are in use so
    /// far.
    pub fn set_cache_budgets(&mut self, budgets: CacheBudgets) {
        self.text
            .set_budget(budgets.glyph_coverage_bytes, budgets.glyph_color_bytes);
    }

    /// A glyph atlas of `side`² pages within `bytes`, so a test can fill one
    /// with a handful of glyphs. Not part of the stable API.
    #[doc(hidden)]
    pub fn set_glyph_atlas_pages(&mut self, bytes: usize, side: u32) {
        self.text.set_pages(bytes, side);
    }

    /// A colour glyph atlas of `side`² RGBA pages within `bytes`, so a test
    /// can fill one quickly. Not part of the stable API.
    #[doc(hidden)]
    pub fn set_color_atlas_pages(&mut self, bytes: usize, side: u32) {
        self.text.set_color_pages(bytes, side);
    }

    /// The transfer-function tables, for encoding colours the same way the
    /// renderer does: those of the last scene's blend space.
    pub fn tables(&self) -> &FineTables {
        &self.tables
    }

    /// Makes [`CpuBackend::tables`] the tables for `space`.
    fn use_space(&mut self, space: BlendSpace) {
        if self.tables.space() != space {
            core::mem::swap(&mut self.tables, &mut *self.other_tables);
        }
    }

    /// Bytes held across frames by the workspaces of stages 3 to 6.
    pub fn memory_usage(&self) -> usize {
        self.flattener.memory_usage()
            + core::mem::size_of_val(&self.clipped[..])
            + self.binner.memory_usage()
            + self.striper.memory_usage()
            + self.stops.capacity() * core::mem::size_of::<GradientStop>()
            + self.mask.memory_usage()
            + self.layers.memory_usage()
            + self.text.memory_usage()
            + self
                .pattern
                .as_ref()
                .map_or(0, |pattern| pattern.memory_usage())
    }
}

impl CpuBackend {
    /// Draws every resolved draw into `target`, layers and all. The target's format picks the pipeline's stage 6: float for
    /// [`PixelFormat::Rgba32FPremul`], bytes otherwise.
    fn draw_all(
        &mut self,
        resolved: &ResolvedScene<'_>,
        target: &mut TargetMut<'_>,
        params: &RenderParams<'_>,
        simd: Simd,
        stats: &mut RenderStats,
    ) {
        self.mask_clip = None;

        let mut layers = core::mem::take(&mut *self.layers);
        layers.open.clear();
        let surface = Frame {
            x: 0,
            y: 0,
            width: params.width,
            height: params.height,
        };
        // A window onto a larger surface (D-98): the surface pixels the
        // target shows, since nothing past the surface is ever drawn. Draws
        // that cannot reach them are skipped, and layers are buffered only
        // where they meet them; everything else is the whole render's
        // arithmetic.
        let window = target.origin().map(|(x, y)| {
            Rect::new(
                x as f64,
                y as f64,
                x as f64 + target.width() as f64,
                y as f64 + target.height() as f64,
            )
            .intersect(surface.rect())
        });
        let draws = resolved.draws();
        let mut index = 0;
        while let Some(draw) = draws.get(index) {
            index += 1;
            match draw.kind {
                ResolvedKind::BeginLayer { layer } => {
                    let Some(desc) = resolved.layers().get(layer as usize) else {
                        continue;
                    };
                    // The draw after this layer's `EndLayer`.
                    let past = (desc.first_draw as usize)
                        .saturating_add(desc.draw_len as usize)
                        .max(index);
                    if let Some(mask) = desc.mask {
                        // Drawn over the layer it masks, the innermost open
                        // one, and multiplied into it when it closes.
                        if !layers.open_mask(layer, desc, mask) {
                            index = past;
                        }
                        self.mask_clip = None;
                        continue;
                    }
                    let alpha = desc.alpha;
                    // One element of a knockout group (D-104): it needs a
                    // buffer whatever it is, and takes the place of what
                    // was drawn before it even when it does not show.
                    let element = layers.open.last().is_some_and(|open| open.knockout);
                    if (alpha.is_nan() || alpha <= 0.0) && !element {
                        // Faded to nothing: nothing inside can show.
                        index = past;
                        continue;
                    }
                    let grouped = element
                        || desc.knockout
                        || desc.masked
                        || desc.drop_shadows_len > 0
                        || (desc.isolated && desc.mixes);
                    if alpha >= 1.0 && desc.blend == BlendMode::SrcOver && !grouped {
                        // Source-over at full opacity composites exactly as
                        // its draws would on their own: no buffer (D-86).
                        continue;
                    }
                    if desc.drop_shadows_len > 0 {
                        let around = match layers.open.last() {
                            Some(open) => (open.frame, open.buffer.rect()),
                            None => (surface, window.unwrap_or(surface.rect())),
                        };
                        let group = Group::of(desc);
                        let format = target.format();
                        if !layers.open_casting(resolved, draw, desc, around, group, format) {
                            index = past;
                        }
                        self.mask_clip = None;
                        continue;
                    }
                    let within = layers
                        .open
                        .last()
                        .map_or(surface.rect(), |open| open.frame.rect());
                    let region = desc.bounds.intersect(within);
                    if region.is_empty() {
                        index = past;
                        continue;
                    }
                    let region = pixel_bounds(region);
                    // The part of the layer the target will show.
                    let shown = match layers.open.last() {
                        Some(open) => open.buffer.rect(),
                        None => window.unwrap_or(region),
                    };
                    let buffer = region.intersect(shown);
                    if buffer.is_empty() {
                        index = past;
                        continue;
                    }
                    layers.open_layer(
                        layer,
                        Frame::of(region),
                        Frame::of(buffer),
                        Group::of(desc),
                        target.format(),
                    );
                    self.mask_clip = None;
                }
                ResolvedKind::EndLayer { layer } => {
                    if layers.open.last().is_some_and(|open| open.layer == layer) {
                        if layers.open.last().is_some_and(|open| open.mask.is_some()) {
                            layers.close_mask(&self.tables);
                            self.mask_clip = None;
                            continue;
                        }
                        let casts = layers.open.last().is_some_and(|open| open.shown.is_some());
                        if casts {
                            self.cast_layer_shadows(resolved, &mut layers, params, stats);
                        }
                        let outer = layers.open.len().checked_sub(2);
                        if outer.is_some_and(|outer| layers.open[outer].knockout) {
                            let inside = resolved.layers().get(layer as usize).and_then(|desc| {
                                // One that casts shadows is part of its own
                                // shape: they widen it.
                                let own = usize::from(!casts);
                                draws.get(desc.first_draw as usize + own..index - own)
                            });
                            self.draw_shape(
                                resolved,
                                inside.unwrap_or(&[]),
                                &mut layers,
                                params,
                                simd,
                            );
                        }
                        stats.alpha_pixels += layers.close_layer(target, &self.tables, simd);
                        stats.layers_composited += 1;
                        self.mask_clip = None;
                    }
                }
                _ => {
                    if let Some(window) = window {
                        let shown = layers.open.last().map_or(window, |open| open.buffer.rect());
                        // A draw's bounds are its shape's, and the flattened
                        // shape strays from it by up to the tolerance: a round
                        // cap's chords can reach past its circle. And coverage
                        // is summed along each scanline from the left, so the
                        // rounding of a shape's edges can leave a trace of
                        // coverage anywhere to its right. A draw is skipped
                        // only when it misses the window's rows, or lies
                        // wholly right of the window.
                        let margin = params.tolerance.max(0.0) + 1.0;
                        let bounds = draw.bounds.inflate(margin);
                        // Written so NaN bounds compare false: never skipped.
                        if shown.is_empty()
                            || bounds.y1 <= shown.y0
                            || bounds.y0 >= shown.y1
                            || bounds.x0 >= shown.x1
                        {
                            stats.draws_culled += 1;
                            continue;
                        }
                    }
                    match layers.open.last().copied() {
                        None => {
                            self.render_draw(resolved, draw, target, surface, params, simd, stats)
                        }
                        Some(open) if open.knockout => {
                            // A draw is an element of its own (D-104).
                            let margin = params.tolerance.max(0.0) + 1.0;
                            let bounds = draw.bounds.inflate(margin);
                            let buffer = pixel_bounds(open.buffer.rect().intersect(bounds));
                            if buffer.is_empty() {
                                stats.draws_culled += 1;
                                continue;
                            }
                            layers.open_layer(
                                u32::MAX,
                                open.frame,
                                Frame::of(buffer),
                                Group::PLAIN,
                                open.format,
                            );
                            let element = layers.open[layers.open.len() - 1];
                            self.render_draw(
                                resolved,
                                draw,
                                &mut element.target(&mut layers.buffers),
                                element.frame,
                                params,
                                simd,
                                stats,
                            );
                            let only = core::slice::from_ref(draw);
                            self.draw_shape(resolved, only, &mut layers, params, simd);
                            stats.alpha_pixels += layers.close_layer(target, &self.tables, simd);
                        }
                        Some(open) => {
                            let mut buffer = open.target(&mut layers.buffers);
                            self.render_draw(
                                resolved,
                                draw,
                                &mut buffer,
                                open.frame,
                                params,
                                simd,
                                stats,
                            );
                        }
                    }
                }
            }
        }
        *self.layers = layers;
    }

    /// Draws the shape of `draws` — how much of each pixel they lie on,
    /// whatever their opacity — into the buffer above the innermost open
    /// layer's, for [`LayerStack::close_layer`] to knock out by (D-104).
    /// The union of what each covers: every paint opaque, layers and their
    /// opacities ignored.
    fn draw_shape(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draws: &[ResolvedDraw],
        layers: &mut LayerStack,
        params: &RenderParams<'_>,
        simd: Simd,
    ) {
        let Some(element) = layers.open.last().copied() else {
            return;
        };
        // Above the element's own buffer, where `close_layer` looks for it.
        layers.open_layer(
            u32::MAX,
            element.frame,
            element.buffer,
            Group::PLAIN,
            element.format,
        );
        // Not draws of the scene: they are not counted again.
        let mut stats = RenderStats::default();
        self.shape = true;
        // A mask built for a layer inside is not in this frame's pixels.
        self.mask_clip = None;
        let mut index = 0;
        while let Some(draw) = draws.get(index) {
            index += 1;
            let Some(open) = layers.open.last().copied() else {
                break;
            };
            match draw.kind {
                ResolvedKind::BeginLayer { layer } => {
                    let Some(desc) = resolved.layers().get(layer as usize) else {
                        continue;
                    };
                    // A mask is opacity, not shape (D-109). A shadow is as
                    // much of a shape as it is dense (D-110).
                    let around = (open.frame, open.buffer.rect());
                    let (group, format) = (Group::PLAIN, open.format);
                    if desc.mask.is_some()
                        || desc.drop_shadows_len > 0
                            && !layers.open_casting(resolved, draw, desc, around, group, format)
                    {
                        index += (desc.draw_len as usize).saturating_sub(1);
                    }
                }
                ResolvedKind::EndLayer { layer } => {
                    if open.layer == layer && open.shown.is_some() {
                        self.cast_layer_shadows(resolved, layers, params, &mut stats);
                        layers.close_plain(&self.tables, simd);
                    }
                }
                _ => {
                    self.render_draw(
                        resolved,
                        draw,
                        &mut open.target(&mut layers.buffers),
                        open.frame,
                        params,
                        simd,
                        &mut stats,
                    );
                }
            }
        }
        layers.open.pop();
        self.shape = false;
    }

    /// Turns the innermost open layer, its content finished, into what it
    /// shows (D-110): the content over its shadows, under the clip around
    /// it, which its content was not under.
    ///
    /// Out of line for the reason [`LayerStack::open_mask`] is.
    #[inline(never)]
    fn cast_layer_shadows(
        &mut self,
        resolved: &ResolvedScene<'_>,
        layers: &mut LayerStack,
        params: &RenderParams<'_>,
        stats: &mut RenderStats,
    ) {
        // A mask held for the content is not in this frame's pixels.
        self.mask_clip = None;
        let Some(open) = layers.open.last_mut() else {
            return;
        };
        let (Some((frame, buffer)), Some(desc)) = (
            open.shown.take(),
            resolved.layers().get(open.layer as usize),
        ) else {
            return;
        };
        let content = open.buffer;
        let len = open.len();
        open.frame = frame;
        open.buffer = buffer;
        let open = *open;

        let scene = resolved.scene();
        let begin = &resolved.draws()[desc.first_draw as usize];
        layers.casts.clear();
        for shadow in desc.shadows(scene) {
            let color = if self.shape {
                Color::WHITE
            } else {
                let paint = &ResolvedDraw {
                    paint: PaintRef::new(shadow.paint),
                    ..*begin
                };
                match draw_paint(resolved, paint, params.cmyk) {
                    Some(DrawPaint::Solid(color)) => color,
                    _ => continue,
                }
            };
            layers.casts.push(ShadowCast {
                shape: shadow.on_device(begin.transform),
                color: self.tables.space().premul(color),
            });
        }
        layers.shown.clear();
        layers.shown.resize(open.len(), 0);
        cast_shadows(
            &mut layers.shown,
            buffer.width,
            &MaskPixels {
                pixels: &layers.buffers[open.slot][..len],
                x: content.x - buffer.x,
                y: content.y - buffer.y,
                width: content.width,
                height: content.height,
            },
            open.format,
            &layers.casts,
            &self.tables,
            &mut layers.effects,
        );

        let shift = Vec2::new(-(frame.x as f64), -(frame.y as f64));
        let bounds = Rect::new(0.0, 0.0, frame.width as f64, frame.height as f64);
        let mut clip = resolved.clips()[desc.outer_clip as usize];
        clip.rect = clip.rect.translate(shift);
        clip.exact = clip.exact.translate(shift);
        let masked = !clip.is_rectangular();
        if masked {
            build_mask(
                MaskWorkspace {
                    mask: &mut self.mask,
                    flattener: &mut self.flattener,
                    clipped: &mut self.clipped,
                    binner: &mut self.binner,
                    striper: &mut self.striper,
                    text: &mut self.text,
                },
                resolved,
                &clip,
                pixel_bounds(clip.rect.intersect(bounds)),
                Affine::translate(shift),
                params,
                SurfaceSize::new(frame.width, frame.height),
                stats,
            );
            stats.clip_masks += 1;
        }
        clip_layer(
            &mut layers.shown,
            buffer.width,
            ((buffer.x - frame.x) as u32, (buffer.y - frame.y) as u32),
            open.format,
            clip.exact,
            masked.then_some(&*self.mask),
            &self.tables,
        );
        // Copied, not swapped: buffers that trade places each grow to the
        // largest any of them needs, a frame at a time (I-9).
        let pixels = &mut layers.buffers[open.slot];
        pixels.clear();
        pixels.extend_from_slice(&layers.shown);
    }

    /// Stages 3 to 6 for one draw, rasterized in `frame`'s pixels — the
    /// surface's, or a layer's region of it — into `target`, which shows
    /// all of the frame or, through its origin, part of it.
    ///
    /// Everything in device space — the draw's transform, its clip rects
    /// and masks — is moved by the frame's `-origin` once, here, so the
    /// stages below work in the frame's own pixels and know nothing of
    /// layers. They never hear of the target's origin either: only stage 6
    /// does, so a window costs no arithmetic of its own (D-98).
    /// The draw's clip: the rectangle its geometry is cut to, and whether a
    /// path clip's mask (built here, or kept from the draw before) also
    /// applies. `None` when the clip leaves nothing to draw.
    #[allow(clippy::too_many_arguments)]
    fn prepare_clip(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draw: &ResolvedDraw,
        offset: Vec2,
        shift: Affine,
        bounds: Rect,
        params: &RenderParams<'_>,
        surface: SurfaceSize,
        stats: &mut RenderStats,
    ) -> Option<(Rect, bool)> {
        // The clip's rectangular part — the target, the damage region and
        // every rect clip, plus the bounds of any path clips.
        let mut resolved_clip = resolved.clip(draw);
        resolved_clip.rect = resolved_clip.rect.translate(offset);
        resolved_clip.exact = resolved_clip.exact.translate(offset);
        let clip = resolved_clip.rect.intersect(bounds);
        if clip.is_empty() {
            return None;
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
            return None;
        }
        if masked && self.mask_clip != Some(draw.clip) {
            build_mask(
                MaskWorkspace {
                    mask: &mut self.mask,
                    flattener: &mut self.flattener,
                    clipped: &mut self.clipped,
                    binner: &mut self.binner,
                    striper: &mut self.striper,
                    text: &mut self.text,
                },
                resolved,
                &resolved_clip,
                pixel_bounds(clip),
                shift,
                params,
                surface,
                stats,
            );
            self.mask_clip = Some(draw.clip);
            stats.clip_masks += 1;
        }
        Some((cut, masked))
    }

    /// A glyph run: its glyphs' cached coverage, laid into one buffer and
    /// painted through the same stage 6 as a fill (T4.2, D-92).
    #[allow(clippy::too_many_arguments)]
    fn render_glyphs(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draw: &ResolvedDraw,
        run: Option<usize>,
        target: &mut TargetMut<'_>,
        (surface, bounds): (SurfaceSize, Rect),
        (offset, shift, draw_transform): (Vec2, Affine, Affine),
        params: &RenderParams<'_>,
        simd: Simd,
        stats: &mut RenderStats,
    ) {
        let scene = resolved.scene();
        let desc = run.and_then(|run| Some((run, scene.glyph_runs().get(run)?)));
        let Some((run, desc)) = desc else {
            stats.draws_skipped += 1;
            return;
        };
        let mode = TextRenderMode::from_u32(desc.mode).unwrap_or_default();
        if !mode.fills() && !mode.strokes() {
            // Only a vector writer, or a text clip, has a use for it.
            return;
        }
        let Some(clip) = self.prepare_clip(
            resolved, draw, offset, shift, bounds, params, surface, stats,
        ) else {
            return;
        };
        if mode.fills() {
            self.fill_glyphs(
                resolved,
                draw,
                run,
                clip,
                target,
                surface,
                draw_transform,
                params,
                simd,
                stats,
            );
        }
        let stroke = scene.strokes().get(desc.stroke as usize);
        if let (true, Some(stroke)) = (mode.strokes(), stroke) {
            // The outlines, stroked like any path, over the fill.
            let draw = &ResolvedDraw {
                paint: PaintRef::new(desc.stroke_paint),
                ..*draw
            };
            let Some(paint) = draw_paint(resolved, draw, params.cmyk) else {
                stats.draws_skipped += 1;
                return;
            };
            let paint = if self.shape {
                DrawPaint::Solid(Color::WHITE)
            } else {
                paint
            };
            if !self.text.outline_run(scene, run, draw_transform, stats) {
                return;
            }
            self.flattener.reset();
            self.flattener.add_stroke(
                &self.text.stroke_path.verbs,
                &self.text.stroke_path.points,
                draw_transform,
                params.tolerance,
                &stroke_spec(stroke, scene.stroke_dash(stroke)),
            );
            self.finish_outline(
                resolved,
                draw,
                paint,
                FillRule::NonZero,
                clip,
                target,
                surface,
                draw_transform,
                params,
                simd,
                stats,
            );
        }
    }

    /// The fill of a glyph run whose clip is ready.
    #[allow(clippy::too_many_arguments)]
    fn fill_glyphs(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draw: &ResolvedDraw,
        run: usize,
        (cut, masked): (Rect, bool),
        target: &mut TargetMut<'_>,
        surface: SurfaceSize,
        draw_transform: Affine,
        params: &RenderParams<'_>,
        simd: Simd,
        stats: &mut RenderStats,
    ) {
        let scene = resolved.scene();
        let Some(paint) = draw_paint(resolved, draw, params.cmyk) else {
            stats.draws_skipped += 1;
            return;
        };
        if let DrawPaint::Pattern {
            pattern, transform, ..
        } = paint
            && !self.shape
            && !self.draw_cell(
                scene,
                pattern,
                scene.transform(transform).then(draw_transform),
                target.format(),
                params,
                simd,
            )
        {
            return;
        }
        let mut raster = Raster {
            flattener: &mut self.flattener,
            clipped: &mut self.clipped,
            binner: &mut self.binner,
            striper: &mut self.striper,
        };
        // A colour glyph's foreground entries take a solid run's colour,
        // opaque, and its alpha fades the whole glyph; any other paint gives
        // opaque black (D-95).
        let (foreground, alpha) = match paint {
            DrawPaint::Solid(color) => {
                let [r, g, b, a] = color.convert_to(ColorSpace::Srgb).to_straight();
                let byte =
                    |v: f32| linear_to_srgb8(if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) });
                let a = if a.is_nan() { 0.0 } else { a.clamp(0.0, 1.0) };
                (
                    Rgba {
                        r: byte(r),
                        g: byte(g),
                        b: byte(b),
                        a: 255,
                    },
                    a,
                )
            }
            _ => (
                Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 255,
                },
                1.0,
            ),
        };
        let (paint, alpha) = if self.shape {
            (DrawPaint::Solid(Color::WHITE), 1.0)
        } else {
            (paint, alpha)
        };
        let coverage = self.text.coverage(
            scene,
            run,
            draw_transform,
            cut,
            foreground,
            params,
            &mut raster,
            stats,
        );
        let mask = masked.then_some(&*self.mask);
        if masked {
            stats.draws_masked += 1;
        }
        if let Some(coverage) = coverage {
            let (bytes, striper) = self.text.run_and_striper();
            let strips = striper.from_bitmap(
                bytes,
                coverage.x,
                coverage.y,
                coverage.width,
                coverage.height,
                params.tile,
                surface,
            );
            let fine = paint_strips(
                target,
                &strips,
                paint,
                mask,
                &self.tables,
                &mut self.stops,
                &mut self.shadows,
                self.pattern.as_deref(),
                resolved,
                draw,
                draw_transform,
                params,
                simd,
            );
            stats.alpha_pixels += fine.pixels_blended;
            stats.solid_pixels += fine.pixels_stored;
        }
        // Colour glyphs: each its own RGBA, placed at whole pixels, so
        // nearest sampling copies it texel for pixel (T4.4).
        let float = target.format().is_float();
        for index in 0..self.text.color_glyph_count() {
            let Some((strips, view, (x, y))) = self.text.color_glyph(index, surface, params.tile)
            else {
                continue;
            };
            let Some(image) = ImagePaint::new(
                view,
                Affine::translate(Vec2::new(x as f64, y as f64)),
                Sampling::Nearest,
                alpha,
                ImageEdge::Transparent,
                target.format(),
            ) else {
                continue;
            };
            let image = image.with_space(self.tables.space());
            let fine = if float {
                render_image_f32(target, &strips, &image, mask, simd, params.threads)
            } else {
                render_image(
                    target,
                    &strips,
                    &image,
                    mask,
                    &self.tables,
                    simd,
                    params.threads,
                )
            };
            stats.alpha_pixels += fine.pixels_blended;
            stats.solid_pixels += fine.pixels_stored;
        }
        stats.draws_resolved += 1;
    }

    #[allow(clippy::too_many_arguments)]
    fn render_draw(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draw: &ResolvedDraw,
        target: &mut TargetMut<'_>,
        frame: Frame,
        params: &RenderParams<'_>,
        simd: Simd,
        stats: &mut RenderStats,
    ) {
        let offset = Vec2::new(-(frame.x as f64), -(frame.y as f64));
        let shift = Affine::translate(offset);
        let draw_transform = draw.transform.then(shift);
        let transform = draw_transform;
        let surface = SurfaceSize::new(frame.width, frame.height);
        let bounds = Rect::new(0.0, 0.0, frame.width as f64, frame.height as f64);

        if let ResolvedKind::Glyphs { run } = draw.kind {
            self.render_glyphs(
                resolved,
                draw,
                run.get(),
                target,
                (surface, bounds),
                (offset, shift, draw_transform),
                params,
                simd,
                stats,
            );
            return;
        }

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
            // An outer shadow fills its extent less its box: even-odd over
            // the two, so the box's edge is antialiased like any other.
            // An inset one fills its box.
            ResolvedKind::Shadow { shadow } => resolved.scene().shadow(shadow).map(|shadow| {
                let rule = if shadow.inset {
                    FillRule::NonZero
                } else {
                    FillRule::EvenOdd
                };
                (rule, Outline::Shadow(shadow), None)
            }),
            _ => None,
        };
        let Some((rule, outline, stroke)) = geometry else {
            // A draw this build cannot honour is counted, never guessed
            // at.
            stats.draws_skipped += 1;
            return;
        };
        // The image rectangle's corners, or a shadow's outline, when the
        // outline is one: built here, so a frame allocates nothing (I-9).
        let corners: [f64; 8];
        let shadow_outline: ShadowOutline;
        let (verbs, points) = match outline {
            Outline::Path(path) => match resolved.scene().path(path) {
                Some(view) => (view.raw_verbs(), view.raw_points()),
                None => {
                    stats.draws_skipped += 1;
                    return;
                }
            },
            Outline::Image(image) => match image_size(params.images, image) {
                Some((width, height)) => {
                    corners = [0.0, 0.0, width, 0.0, width, height, 0.0, height];
                    (&RECT_VERBS[..], &corners[..])
                }
                None => {
                    stats.draws_skipped += 1;
                    return;
                }
            },
            Outline::Shadow(shadow) => match ShadowOutline::new(&shadow, draw.transform) {
                Some(outline) => {
                    shadow_outline = outline;
                    (shadow_outline.verbs(), shadow_outline.points())
                }
                None => {
                    stats.draws_skipped += 1;
                    return;
                }
            },
        };
        let Some(paint) = draw_paint(resolved, draw, params.cmyk) else {
            stats.draws_skipped += 1;
            return;
        };
        // A shadow's paint is its solid colour, scaled by the shadow.
        let paint = match (outline, paint) {
            (Outline::Shadow(shadow), DrawPaint::Solid(color)) => {
                let color = if self.shape { Color::WHITE } else { color };
                DrawPaint::Shadow { shadow, color }
            }
            (Outline::Shadow(_), _) => {
                stats.draws_skipped += 1;
                return;
            }
            _ if self.shape => DrawPaint::Solid(Color::WHITE),
            (_, paint) => paint,
        };

        let Some((cut, masked)) = self.prepare_clip(
            resolved, draw, offset, shift, bounds, params, surface, stats,
        ) else {
            return;
        };

        // Stage 3.
        self.flattener.reset();
        match stroke {
            None => self
                .flattener
                .add_path(verbs, points, transform, params.tolerance),
            Some(desc) => self.flattener.add_stroke(
                verbs,
                points,
                transform,
                params.tolerance,
                &stroke_spec(desc, resolved.scene().stroke_dash(desc)),
            ),
        }

        self.finish_outline(
            resolved,
            draw,
            paint,
            rule,
            (cut, masked),
            target,
            surface,
            draw_transform,
            params,
            simd,
            stats,
        );
    }

    /// Stages 3 to 6 from the flattener on: what it holds, cut to the clip
    /// and painted.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn finish_outline(
        &mut self,
        resolved: &ResolvedScene<'_>,
        draw: &ResolvedDraw,
        paint: DrawPaint<'_>,
        rule: FillRule,
        (cut, masked): (Rect, bool),
        target: &mut TargetMut<'_>,
        surface: SurfaceSize,
        draw_transform: Affine,
        params: &RenderParams<'_>,
        simd: Simd,
        stats: &mut RenderStats,
    ) {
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
            return;
        }

        if let DrawPaint::Pattern {
            pattern, transform, ..
        } = paint
        {
            let scene = resolved.scene();
            let to_device = scene.transform(transform).then(draw_transform);
            if !self.draw_cell(scene, pattern, to_device, target.format(), params, simd) {
                return;
            }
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
        let fine = paint_strips(
            target,
            &strips,
            paint,
            mask,
            &self.tables,
            &mut self.stops,
            &mut self.shadows,
            self.pattern.as_deref(),
            resolved,
            draw,
            draw_transform,
            params,
            simd,
        );
        stats.alpha_pixels += fine.pixels_blended;
        stats.solid_pixels += fine.pixels_stored;
        stats.draws_resolved += 1;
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
        // A window may be any size; the whole surface must be the size
        // the parameters say.
        if target.origin().is_none()
            && (target.width() != params.width || target.height() != params.height)
        {
            return Err(RenderError::TargetSize {
                expected: (params.width, params.height),
                found: (target.width(), target.height()),
            });
        }
        if let Some(table) = params.cmyk {
            table.validate().map_err(RenderError::InvalidCmykTable)?;
        }
        check_images(resolved.scene(), params.images)?;
        self.text.prepare(resolved.scene(), params)?;

        let simd = params.simd.resolve();
        let mut stats = RenderStats {
            simd,
            ..RenderStats::default()
        };

        stats.pipeline = choose_pipeline(params, target.format(), resolved.scene())?;
        stats.draws_culled = resolved.stats().culled;
        let space = resolved.scene().blend_space();
        self.use_space(space);
        if !resolved.scene().patterns().is_empty() {
            let format = if stats.pipeline == Pipeline::F32 {
                PixelFormat::Rgba32FPremul
            } else {
                target.format()
            };
            let scene = resolved.scene();
            let tags = 0..scene.tags().len();
            check_patterns(
                scene,
                tags,
                params.transform,
                None,
                format.bytes_per_pixel(),
            )?;
            self.forget_cells();
        }
        if !resolved.scene().drop_shadows().is_empty() {
            let float = stats.pipeline == Pipeline::F32;
            check_casting(resolved, params, if float { 16 } else { 4 })?;
        }
        // Drawn onto the pixels already there (D-107): nothing else changes,
        // since blends and knockout groups read the target anyway.
        let onto = params.backdrop == Backdrop::Target;
        if stats.pipeline == Pipeline::F32
            && (!target.format().is_float() || space != BlendSpace::LinearLight)
        {
            // An 8-bit target under the f32 pipeline: draw into a float
            // working buffer, kept across frames, and encode it once at the
            // end (D-87). So too a float target when the scene blends in
            // sRGB: its pixels are linear light, so the picture is decoded
            // into it at the end (D-100).
            // Onto the target's own pixels, they are read into it first.
            let mut work = core::mem::take(&mut self.layers.float_work);
            let len = target.width() as usize
                * target.height() as usize
                * PixelFormat::Rgba32FPremul.bytes_per_pixel();
            work.resize(len, 0);
            if onto {
                decode_f32_in(target, &mut work, space);
            }
            if let Ok(float_target) = TargetMut::new(
                &mut work,
                target.width(),
                target.height(),
                PixelFormat::Rgba32FPremul,
            ) {
                let mut float_target = match target.origin() {
                    Some((x, y)) => float_target.with_origin(x, y),
                    None => float_target,
                };
                if !onto {
                    float_target.clear(params.base_color, &self.tables);
                }
                self.draw_all(resolved, &mut float_target, params, simd, &mut stats);
            }
            if onto {
                encode_f32_onto(&work, target, space);
            } else {
                encode_f32_in(&work, target, space);
            }
            self.layers.float_work = work;
        } else {
            if !onto {
                target.clear(params.base_color, &self.tables);
            }
            self.draw_all(resolved, target, params, simd, &mut stats);
        }

        stats.peak_memory = self.memory_usage();
        Ok(stats)
    }

    fn capabilities(&self) -> Capabilities {
        let mut capabilities = Capabilities::NONE;
        capabilities.u8_pipeline = true;
        capabilities.f32_pipeline = true;
        capabilities.path_clips = true;
        capabilities.strokes = true;
        capabilities.gradients = true;
        capabilities.images = true;
        capabilities.glyphs = true;
        capabilities.layers = true;
        capabilities.threads = true;
        capabilities.simd = Simd::detect().resolve();
        capabilities
    }

    fn memory_usage(&self) -> usize {
        CpuBackend::memory_usage(self)
    }
}

/// Draws the cell of one tiling pattern at a time (D-105): a backend of its
/// own, since a pattern is drawn in the middle of the draw it paints, and
/// the pixels it leaves. A pattern inside a pattern uses this one's own.
/// Kept across frames, so a frame allocates nothing (I-9).
#[derive(Debug)]
struct PatternWorker {
    backend: CpuBackend,
    resolver: Resolver,
    /// At most [`otf_2d_engine_raster::MAX_PATTERN_CELL_BYTES`].
    pixels: Vec<u8>,
    /// What `pixels` holds this frame, so draws that follow each other with
    /// one pattern draw its cell once.
    held: Option<(PatternRef, u32, u32, PixelFormat)>,
    /// The cell as the current draw places it.
    cell: Option<PatternCell>,
}

impl PatternWorker {
    fn new() -> PatternWorker {
        PatternWorker {
            backend: CpuBackend::new(),
            resolver: Resolver::new(),
            pixels: Vec::new(),
            held: None,
            cell: None,
        }
    }

    fn memory_usage(&self) -> usize {
        self.backend.memory_usage() + self.resolver.memory_usage() + self.pixels.capacity()
    }
}

impl CpuBackend {
    /// Forgets the drawn cells: another scene may give the same handles
    /// other patterns.
    fn forget_cells(&mut self) {
        let mut next = self.pattern.as_mut();
        while let Some(worker) = next {
            worker.held = None;
            next = worker.backend.pattern.as_mut();
        }
    }

    /// Draws the cell of `pattern` as `to_device` places it, for
    /// [`paint_strips`] to read. False when there is nothing to paint with.
    fn draw_cell(
        &mut self,
        scene: &Scene,
        pattern: PatternRef,
        to_device: Affine,
        format: PixelFormat,
        params: &RenderParams<'_>,
        simd: Simd,
    ) -> bool {
        let bytes = format.bytes_per_pixel();
        let Some(tiling) = scene.pattern(pattern) else {
            return false;
        };
        // One too large was refused before anything was drawn.
        let Ok(Some(cell)) = PatternCell::new(&tiling, to_device, bytes) else {
            return false;
        };
        let worker = self
            .pattern
            .get_or_insert_with(|| alloc::boxed::Box::new(PatternWorker::new()));
        worker.cell = Some(cell);
        let held = Some((pattern, cell.width, cell.height, format));
        if worker.held == held {
            return true;
        }
        worker.held = held;
        worker.pixels.clear();
        worker.pixels.resize(cell.len(bytes), 0);
        worker.backend.use_space(self.tables.space());
        // One glyph cache, within one budget, whatever draws the text.
        core::mem::swap(&mut self.text, &mut worker.backend.text);
        let inside = RenderParams {
            width: cell.width,
            height: cell.height,
            damage: None,
            transform: Affine::IDENTITY,
            ..*params
        };
        let whole = Rect::new(0.0, 0.0, cell.width as f64, cell.height as f64);
        // The tiles that reach into the cell from the left and above, then
        // the cell's own: further right and down is on top.
        let (across, down) = tiling.overlap();
        for row in (0..down).rev() {
            for column in (0..across).rev() {
                let back = Vec2::new(
                    -(column as f64) * tiling.x_step,
                    -(row as f64) * tiling.y_step,
                );
                let place = Affine::translate(back).then(cell.from_pattern);
                let shown = place.transform_rect_bbox(tiling.rect).intersect(whole);
                let resolved = worker.resolver.resolve_pattern(
                    scene,
                    pattern,
                    &ResolveParams::new(shown).with_transform(place),
                );
                let Ok(mut target) =
                    TargetMut::new(&mut worker.pixels, cell.width, cell.height, format)
                else {
                    continue;
                };
                // What the pattern costs is not counted as the scene's.
                let mut stats = RenderStats::default();
                worker
                    .backend
                    .draw_all(&resolved, &mut target, &inside, simd, &mut stats);
            }
        }
        core::mem::swap(&mut self.text, &mut worker.backend.text);
        true
    }
}

/// Checks the size of every layer that casts shadows before anything is
/// drawn (I-8, D-110). By the surface, not a window onto it, so tiles fail
/// where the whole does.
fn check_casting(
    resolved: &ResolvedScene<'_>,
    params: &RenderParams<'_>,
    bytes_per_pixel: usize,
) -> Result<(), RenderError> {
    let surface = Rect::new(0.0, 0.0, params.width as f64, params.height as f64);
    for layer in resolved.layers() {
        if layer.drop_shadows_len > 0 && !layer.bounds.is_empty() {
            check_layer_size(pixel_bounds(layer.content), surface, bytes_per_pixel)?;
        }
    }
    Ok(())
}

fn check_layer_size(layer: Rect, surface: Rect, bytes_per_pixel: usize) -> Result<(), RenderError> {
    let bytes = |rect: Rect| rect.width() * rect.height() * bytes_per_pixel as f64;
    // Rasterized in `f32`, which past this many pixels across no longer
    // holds the 256ths of one that coverage needs.
    let side = f64::from(1 << 16)
        .max(surface.width() * 3.0)
        .max(surface.height() * 3.0);
    let fits = bytes(layer) <= (MAX_LAYER_BYTES as f64).max(bytes(surface) * 9.0)
        && layer.width() <= side
        && layer.height() <= side;
    if fits || layer.is_empty() {
        return Ok(());
    }
    Err(RenderError::LayerTooLarge {
        width: layer.width() as u32,
        height: layer.height() as u32,
    })
}

/// Checks every pattern the draws in `tags` paint with, and the patterns
/// those are painted with, before anything is drawn (I-8, D-105): a render
/// that would need a cell over the limit fails whole. Read from the scene's
/// tags, as [`check_images`] reads its paints, so culling cannot matter.
fn check_patterns(
    scene: &Scene,
    tags: core::ops::Range<usize>,
    to_device: Affine,
    cell: Option<Rect>,
    bytes_per_pixel: usize,
) -> Result<(), RenderError> {
    // In a cell, how far its layers' shadows are cast from: at most this
    // far around it, all the open ones together.
    let mut casting = cell;
    let mut next = tags.start;
    while let Some(tag) = scene.tags().get(next).filter(|_| next < tags.end) {
        next += 1;
        if tag.kind == DrawKind::BeginPattern.to_u8() {
            if let Some(desc) = scene.patterns().get(tag.payload as usize) {
                next = next.max(desc.end_tag as usize);
            }
            continue;
        }
        if let Some(around) = &mut casting {
            let opens = tag.kind == DrawKind::PushLayer.to_u8();
            let layer = scene.layers().get(tag.payload as usize).filter(|layer| {
                (opens || tag.kind == DrawKind::PopLayer.to_u8()) && layer.drop_shadows_len > 0
            });
            if let Some(layer) = layer {
                let transform = scene
                    .transform(TransformRef::new(layer.transform))
                    .then(to_device);
                let none = Rect::new(0.0, 0.0, 0.0, 0.0);
                let grown = scene
                    .layer_shadows(layer)
                    .iter()
                    .map(|shadow| shadow.on_device(transform).casting_into(none))
                    .filter(|rect| rect.is_finite())
                    .fold(none, Rect::union);
                let by = if opens { 1.0 } else { -1.0 };
                around.x0 += grown.x0 * by;
                around.y0 += grown.y0 * by;
                around.x1 += grown.x1 * by;
                around.y1 += grown.y1 * by;
                let surface = cell.unwrap_or(*around);
                check_layer_size(*around, surface, bytes_per_pixel)?;
            }
        }
        // A glyph run paints with what its mode uses, twice at most (D-106).
        let run = (tag.kind == DrawKind::Glyphs.to_u8())
            .then(|| scene.glyph_runs().get(tag.payload as usize))
            .flatten();
        let paints = match run {
            Some(run) => {
                let mode = TextRenderMode::from_u32(run.mode).unwrap_or_default();
                let fill = if mode.fills() { tag.paint } else { NO_REF };
                [fill, run.stroke_paint]
            }
            None => [tag.paint, NO_REF],
        };
        for paint in paints {
            check_pattern_paint(scene, paint, tag.transform, to_device, bytes_per_pixel)?;
        }
    }
    Ok(())
}

/// [`check_patterns`] for one paint of a draw under `transform`.
fn check_pattern_paint(
    scene: &Scene,
    paint: u32,
    transform: u32,
    to_device: Affine,
    bytes_per_pixel: usize,
) -> Result<(), RenderError> {
    let Some(paint) = scene
        .paints()
        .get(paint as usize)
        .filter(|paint| paint.kind == PaintKind::Pattern.to_u32())
    else {
        return Ok(());
    };
    let pattern = PatternRef::new(paint.image);
    let (Some(tiling), Some(desc)) = (
        scene.pattern(pattern),
        scene.patterns().get(paint.image as usize),
    ) else {
        return Ok(());
    };
    let transform = scene
        .transform(TransformRef::new(paint.transform))
        .then(scene.transform(TransformRef::new(transform)))
        .then(to_device);
    let cell =
        PatternCell::new(&tiling, transform, bytes_per_pixel).map_err(|(width, height)| {
            RenderError::PatternTooLarge {
                pattern,
                width: width as u32,
                height: height as u32,
            }
        })?;
    // Patterns nest a fixed, small depth, which the scene checks.
    if let Some(cell) = cell
        && (desc.depth > 1 || !scene.drop_shadows().is_empty())
    {
        let content = desc.begin_tag as usize + 1..desc.end_tag as usize;
        let whole = Rect::new(0.0, 0.0, cell.width as f64, cell.height as f64);
        check_patterns(
            scene,
            content,
            cell.from_pattern,
            Some(whole),
            bytes_per_pixel,
        )?;
    }
    Ok(())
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

/// The pipeline a render runs (D-87).
fn choose_pipeline(
    params: &RenderParams<'_>,
    format: PixelFormat,
    scene: &Scene,
) -> Result<Pipeline, RenderError> {
    match params.pipeline {
        Pipeline::U8 if format.is_float() => Err(RenderError::PipelineTarget {
            pipeline: Pipeline::U8,
            format,
        }),
        Pipeline::U8 => Ok(Pipeline::U8),
        Pipeline::F32 => Ok(Pipeline::F32),
        Pipeline::Auto if format.is_float() || wide_gamut(params, scene) => Ok(Pipeline::F32),
        Pipeline::Auto => Ok(Pipeline::U8),
        other => Err(RenderError::UnsupportedPipeline(other)),
    }
}

/// Whether any colour the render draws with is outside sRGB's own space: a
/// paint or stop recorded in Display P3 or Rec.2020, the base colour if it is
/// used, or a
/// CMYK table converting into one while the scene has print colours.
fn wide_gamut(params: &RenderParams<'_>, scene: &Scene) -> bool {
    let wide = |code: u32| color_space_from_u32(code) != ColorSpace::Srgb;
    (params.backdrop == Backdrop::BaseColor && params.base_color.space != ColorSpace::Srgb)
        || (params
            .cmyk
            .is_some_and(|table| table.space != ColorSpace::Srgb)
            && !scene.print_colors().is_empty())
        || scene.paints().iter().any(|paint| wide(paint.color_space))
        || scene.stops().iter().any(|stop| wide(stop.color_space))
}

/// Offscreen buffers for layers with group opacity (Doc 01 stage 7, D-86).
///
/// One buffer per nesting depth, kept across frames: a layer is drawn into
/// the buffer of its depth, sized to its own bounds in whole pixels — never
/// the surface — and composited down when it closes. Under a window, only
/// to the part of those bounds the window shows (D-98). Once the buffers have
/// grown, a frame allocates nothing (I-9).
#[derive(Debug, Default)]
struct LayerStack {
    buffers: Vec<Vec<u8>>,
    /// The `f32` pipeline's working picture for an 8-bit target (D-87).
    float_work: Vec<u8>,
    /// The layers open now, innermost last; layer `i` draws into
    /// `buffers[i]`.
    open: Vec<OpenLayer>,
    /// For layers that cast shadows (D-110): the shadows of the one closing,
    /// what it shows, and the blur's workspaces.
    casts: Vec<ShadowCast>,
    shown: Vec<u8>,
    effects: EffectWork,
}

/// A rectangle of whole device pixels.
#[derive(Debug, Clone, Copy)]
struct Frame {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl Frame {
    /// `rect`, which lies on whole pixels.
    fn of(rect: Rect) -> Frame {
        Frame {
            x: rect.x0 as i32,
            y: rect.y0 as i32,
            width: rect.width() as u32,
            height: rect.height() as u32,
        }
    }

    fn rect(&self) -> Rect {
        Rect::new(
            self.x as f64,
            self.y as f64,
            self.x as f64 + self.width as f64,
            self.y as f64 + self.height as f64,
        )
    }
}

/// What a layer does as a group (D-103, D-104).
#[derive(Debug, Clone, Copy)]
struct Group {
    alpha: f32,
    blend: BlendMode,
    isolated: bool,
    knockout: bool,
}

impl Group {
    /// Source-over at full opacity.
    const PLAIN: Group = Group {
        alpha: 1.0,
        blend: BlendMode::SrcOver,
        isolated: false,
        knockout: false,
    };

    fn of(layer: &ResolvedLayer) -> Group {
        Group {
            alpha: layer.alpha,
            blend: layer.blend,
            isolated: layer.isolated,
            knockout: layer.knockout,
        }
    }
}

/// A layer being drawn into its buffer.
#[derive(Debug, Clone, Copy)]
struct OpenLayer {
    /// The resolved layer's index, matched against its `EndLayer`.
    layer: u32,
    /// The layer's region of the surface. Its draws are rasterized in the
    /// region's own pixels, whatever part of it the buffer holds.
    frame: Frame,
    /// The part of `frame` the buffer holds: all of it, unless the target
    /// is a window.
    buffer: Frame,
    alpha: f32,
    /// How it composites onto its parent (D-103).
    blend: BlendMode,
    /// Blends inside stop at it, and elements inside knock out (D-104).
    isolated: bool,
    knockout: bool,
    /// It is the mask of the layer below it in the stack (D-109).
    mask: Option<MaskKind>,
    /// For a layer that casts shadows (D-110), its region with them and the
    /// part of that a buffer will hold: `frame` and `buffer` are its
    /// content's until it closes.
    shown: Option<(Frame, Frame)>,
    /// Which of the stack's buffers it draws into.
    slot: usize,
    /// The destination's format, which the buffer shares: 8-bit or float.
    format: PixelFormat,
}

impl OpenLayer {
    fn len(&self) -> usize {
        self.buffer.width as usize * self.buffer.height as usize * self.format.bytes_per_pixel()
    }

    /// The buffer as a render target, a window onto the layer's region.
    fn target<'b>(&self, buffers: &'b mut [Vec<u8>]) -> TargetMut<'b> {
        self.target_in(&mut buffers[self.slot])
    }

    /// The bytes of surface pixel `(x, y)`, or `None` outside the buffer.
    fn pixel_at<'b>(&self, buffers: &'b [Vec<u8>], x: i32, y: i32) -> Option<&'b [u8]> {
        let x = u32::try_from(x - self.buffer.x).ok()?;
        let y = u32::try_from(y - self.buffer.y).ok()?;
        if x >= self.buffer.width || y >= self.buffer.height {
            return None;
        }
        let size = self.format.bytes_per_pixel();
        let start = (y as usize * self.buffer.width as usize + x as usize) * size;
        buffers[self.slot].get(start..start + size)
    }

    fn target_in<'b>(&self, buffer: &'b mut [u8]) -> TargetMut<'b> {
        let len = self.len();
        TargetMut::new(
            &mut buffer[..len],
            self.buffer.width,
            self.buffer.height,
            self.format,
        )
        .expect("a layer buffer is sized for its layer")
        .with_origin(self.buffer.x - self.frame.x, self.buffer.y - self.frame.y)
    }
}

impl LayerStack {
    /// Opens `layer` over `frame`, with a cleared buffer holding `buffer`,
    /// a part of it.
    fn open_layer(
        &mut self,
        layer: u32,
        frame: Frame,
        buffer: Frame,
        group: Group,
        format: PixelFormat,
    ) {
        let slot = self.open.len();
        let open = OpenLayer {
            layer,
            frame,
            buffer,
            alpha: group.alpha,
            blend: group.blend,
            isolated: group.isolated,
            knockout: group.knockout,
            mask: None,
            shown: None,
            slot,
            format,
        };
        self.clear_buffer(slot, open.len());
        self.open.push(open);
    }

    /// Opens a layer that casts shadows (D-110), over everything in it that
    /// shows or casts a shadow into the part of `around` — the region
    /// around it, and what of that is shown. False when none of it does.
    ///
    /// Out of line for the reason [`LayerStack::open_mask`] is.
    #[inline(never)]
    fn open_casting(
        &mut self,
        resolved: &ResolvedScene<'_>,
        begin: &ResolvedDraw,
        desc: &ResolvedLayer,
        (around, shown): (Frame, Rect),
        group: Group,
        format: PixelFormat,
    ) -> bool {
        let region = pixel_bounds(desc.bounds.intersect(around.rect()));
        let part = region.intersect(shown);
        if region.is_empty() || part.is_empty() {
            return false;
        }
        let content = pixel_bounds(desc.content);
        let buffer = desc
            .shadows(resolved.scene())
            .iter()
            .map(|shadow| shadow.on_device(begin.transform).casting_into(part))
            .filter(|casting| casting.is_finite())
            .fold(part, Rect::union);
        let buffer = pixel_bounds(buffer).intersect(content);
        if content.is_empty() || buffer.is_empty() {
            return false;
        }
        let layer = match begin.kind {
            ResolvedKind::BeginLayer { layer } => layer,
            _ => return false,
        };
        self.open_layer(layer, Frame::of(content), Frame::of(buffer), group, format);
        if let Some(open) = self.open.last_mut() {
            open.shown = Some((Frame::of(region), Frame::of(part)));
        }
        true
    }

    /// Closes the innermost layer onto the one around it, source-over at
    /// full opacity.
    fn close_plain(&mut self, tables: &FineTables, simd: Simd) {
        let Some(child) = self.open.pop() else {
            return;
        };
        let Some(parent) = self.open.last() else {
            return;
        };
        let (below, above) = self.buffers.split_at_mut(child.slot);
        let pixels = &above[0][..child.len()];
        let mut onto = parent.target(below);
        let (x, y) = (
            (child.buffer.x - parent.frame.x) as u32,
            (child.buffer.y - parent.frame.y) as u32,
        );
        let (width, height) = (child.buffer.width, child.buffer.height);
        if child.format.is_float() {
            composite_layer_f32(&mut onto, x, y, pixels, width, height, 1.0);
        } else {
            composite_layer(&mut onto, x, y, pixels, width, height, 1.0, tables, simd);
        }
    }

    /// Opens the mask of the innermost open layer, over the part of it the
    /// mask reaches (D-109). False when there is nothing to draw: a mask
    /// that reaches none of the layer hides it all.
    ///
    /// Out of line, as [`LayerStack::close_mask`] is: inlined, the two grew
    /// the draw loop enough to cost scenes without a mask 4 to 7%.
    #[inline(never)]
    fn open_mask(&mut self, layer: u32, desc: &ResolvedLayer, kind: MaskKind) -> bool {
        let Some(masked) = self.open.last().copied() else {
            return false;
        };
        let region = pixel_bounds(desc.bounds.intersect(masked.frame.rect()));
        let buffer = region.intersect(masked.buffer.rect());
        if region.is_empty() || buffer.is_empty() {
            self.clear_buffer(masked.slot, masked.len());
            return false;
        }
        let group = Group {
            isolated: true,
            ..Group::PLAIN
        };
        self.open_layer(
            layer,
            Frame::of(region),
            Frame::of(buffer),
            group,
            masked.format,
        );
        if let Some(open) = self.open.last_mut() {
            open.mask = Some(kind);
        }
        true
    }

    /// Closes the mask on top of the stack: multiplies it into the layer it
    /// masks.
    #[inline(never)]
    fn close_mask(&mut self, tables: &FineTables) {
        let Some(mask) = self.open.pop() else {
            return;
        };
        let (Some(masked), Some(kind)) = (self.open.last(), mask.mask) else {
            return;
        };
        let (below, above) = self.buffers.split_at_mut(mask.slot);
        mask_layer(
            &mut below[masked.slot][..masked.len()],
            masked.buffer.width,
            masked.format,
            kind,
            &MaskPixels {
                pixels: &above[0][..mask.len()],
                x: mask.buffer.x - masked.buffer.x,
                y: mask.buffer.y - masked.buffer.y,
                width: mask.buffer.width,
                height: mask.buffer.height,
            },
            tables,
        );
    }

    /// Makes `buffers[slot]` `len` transparent bytes.
    fn clear_buffer(&mut self, slot: usize, len: usize) {
        while self.buffers.len() <= slot {
            self.buffers.push(Vec::new());
        }
        let buffer = &mut self.buffers[slot];
        buffer.clear();
        buffer.resize(len, 0);
    }

    /// Closes the innermost layer, compositing it onto its parent's buffer
    /// or onto `target`. Returns the pixels blended.
    fn close_layer(
        &mut self,
        target: &mut TargetMut<'_>,
        tables: &FineTables,
        simd: Simd,
    ) -> usize {
        let Some(child) = self.open.pop() else {
            return 0;
        };
        let (below, above) = self.buffers.split_at_mut(child.slot);
        let pixels = &above[0][..child.len()];
        let (width, height) = (child.buffer.width, child.buffer.height);
        let composite = |onto: &mut TargetMut<'_>, x: u32, y: u32| {
            if onto.format().is_float() {
                composite_layer_f32(onto, x, y, pixels, width, height, child.alpha)
            } else {
                composite_layer(onto, x, y, pixels, width, height, child.alpha, tables, simd)
            }
        };
        let knocks_out = self.open.last().is_some_and(|parent| parent.knockout);
        if child.blend != BlendMode::SrcOver || knocks_out {
            // Drawn by `draw_shape` just before.
            let shape = knocks_out
                .then(|| above.get(1).and_then(|shape| shape.get(..child.len())))
                .flatten();
            let how = |beneath| GroupComposite {
                blend: child.blend,
                alpha: child.alpha,
                beneath,
                shape,
            };
            return match self.open.last() {
                None => composite_group(
                    target,
                    // Inside the surface, where a layer with nothing around
                    // it is.
                    child.buffer.x as u32,
                    child.buffer.y as u32,
                    pixels,
                    width,
                    height,
                    &how(None),
                    tables,
                ),
                Some(parent) => {
                    let (outer, own) = below.split_at_mut(parent.slot);
                    let (outer, target, open) = (&*outer, &*target, &self.open[..]);
                    let beneath = |x: u32, y: u32| {
                        let (x, y) = (x as i32 + parent.frame.x, y as i32 + parent.frame.y);
                        beneath_innermost(open, outer, target, tables, x, y)
                    };
                    composite_group(
                        &mut parent.target_in(&mut own[0]),
                        (child.buffer.x - parent.frame.x) as u32,
                        (child.buffer.y - parent.frame.y) as u32,
                        pixels,
                        width,
                        height,
                        &how(Some(&beneath)),
                        tables,
                    )
                }
            };
        }
        match self.open.last() {
            None => composite(target, child.buffer.x as u32, child.buffer.y as u32),
            Some(parent) => {
                // Inside its parent's buffer, since a layer's bounds are
                // part of its parent's; placed in the parent's region.
                let mut parent_target = parent.target(below);
                composite(
                    &mut parent_target,
                    (child.buffer.x - parent.frame.x) as u32,
                    (child.buffer.y - parent.frame.y) as u32,
                )
            }
        }
    }

    fn memory_usage(&self) -> usize {
        self.buffers.iter().map(Vec::capacity).sum::<usize>()
            + self.float_work.capacity()
            + self.shown.capacity()
            + self.effects.memory_usage()
            + self.casts.capacity() * core::mem::size_of::<ShadowCast>()
            + self.buffers.capacity() * core::mem::size_of::<Vec<u8>>()
            + self.open.capacity() * core::mem::size_of::<OpenLayer>()
    }
}

/// What was at surface pixel `(x, y)` when the innermost of `open` began,
/// as a blend inside it sees it: the pixels of every layer around it over
/// the target's. An isolated layer began on nothing (D-104), and an element
/// of a knockout group on what the group itself began on.
fn beneath_innermost(
    open: &[OpenLayer],
    buffers: &[Vec<u8>],
    target: &TargetMut<'_>,
    tables: &FineTables,
    x: i32,
    y: i32,
) -> [f32; 4] {
    let (first, mut color) = match open.iter().rposition(|layer| layer.isolated) {
        Some(isolated) => (isolated, [0.0; 4]),
        None => (
            0,
            u32::try_from(x)
                .ok()
                .zip(u32::try_from(y).ok())
                .and_then(|(x, y)| target.pixel_at(x, y))
                .map_or([0.0; 4], |p| decode_premul(p, target.format(), tables)),
        ),
    };
    let around = open.split_last().map_or(open, |(_, around)| around);
    for layer in around.iter().skip(first).filter(|layer| !layer.knockout) {
        if let Some(over) = layer.pixel_at(buffers, x, y) {
            color = src_over_premul(decode_premul(over, layer.format, tables), color);
        }
    }
    color
}

/// What a draw's coverage is the fill of.
#[derive(Clone, Copy)]
enum Outline {
    /// A path from the scene.
    Path(PathRef),
    /// The rectangle `[0, w] × [0, h]` of an image from the caller.
    Image(ImageRef),
    /// Where a box shadow shows (D-99).
    Shadow(BoxShadow),
}

/// The pixels a shadow's outline can reach under `transform`, clamped to a
/// `width × height` surface: its tabulated block (D-99). Any pixel a strip
/// covers lies inside, so none falls back to direct evaluation.
fn shadow_block(
    shadow: &BoxShadow,
    transform: Affine,
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    let Some(sigma) = shadow.render_sigma(transform) else {
        return (0, 0, 0, 0);
    };
    let e = shadow.extent(sigma);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in [
        Point::new(e.x0, e.y0),
        Point::new(e.x1, e.y0),
        Point::new(e.x0, e.y1),
        Point::new(e.x1, e.y1),
    ] {
        let p = transform.transform_point(p);
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    // `as` saturates, and NaN becomes 0.
    let clamp = |v: f64, limit: u32| v.clamp(0.0, f64::from(limit)) as u32;
    (
        clamp((x0 - 1.0).floor(), width),
        clamp((y0 - 1.0).floor(), height),
        clamp((x1 + 1.0).ceil(), width),
        clamp((y1 + 1.0).ceil(), height),
    )
}

/// The circle's cubic handle length, as `PathBuilder::rounded_rect` draws a
/// corner.
const ARC_HANDLE: f64 = 0.552_284_749_830_793_4;

/// A box shadow's outline in local space, on the stack: for an outer
/// shadow its extent and its box (filled even-odd), for an inset one its
/// box.
struct ShadowOutline {
    verbs: [u8; 16],
    verb_len: usize,
    points: [f64; 48],
    point_len: usize,
}

impl ShadowOutline {
    /// `None` when the transform has no inverse.
    fn new(shadow: &BoxShadow, transform: Affine) -> Option<ShadowOutline> {
        let sigma = shadow.render_sigma(transform)?;
        let mut outline = ShadowOutline {
            verbs: [0; 16],
            verb_len: 0,
            points: [0.0; 48],
            point_len: 0,
        };
        if !shadow.inset {
            let e = shadow.extent(sigma);
            outline.verb(PathVerb::MoveTo, &[e.x0, e.y0]);
            outline.verb(PathVerb::LineTo, &[e.x1, e.y0]);
            outline.verb(PathVerb::LineTo, &[e.x1, e.y1]);
            outline.verb(PathVerb::LineTo, &[e.x0, e.y1]);
            outline.verb(PathVerb::ClosePath, &[]);
        }
        let (r, radii) = shadow.box_shape();
        if r.width() > 0.0 && r.height() > 0.0 {
            let k = ARC_HANDLE;
            let (tl, tr, br, bl) = (
                radii.top_left,
                radii.top_right,
                radii.bottom_right,
                radii.bottom_left,
            );
            outline.verb(PathVerb::MoveTo, &[r.x0 + tl.x, r.y0]);
            outline.verb(PathVerb::LineTo, &[r.x1 - tr.x, r.y0]);
            if tr.y > 0.0 {
                let (x, y) = (r.x1, r.y0);
                outline.verb(
                    PathVerb::CurveTo,
                    &[x - tr.x + k * tr.x, y, x, y + tr.y - k * tr.y, x, y + tr.y],
                );
            }
            outline.verb(PathVerb::LineTo, &[r.x1, r.y1 - br.y]);
            if br.y > 0.0 {
                let (x, y) = (r.x1, r.y1);
                outline.verb(
                    PathVerb::CurveTo,
                    &[x, y - br.y + k * br.y, x - br.x + k * br.x, y, x - br.x, y],
                );
            }
            outline.verb(PathVerb::LineTo, &[r.x0 + bl.x, r.y1]);
            if bl.y > 0.0 {
                let (x, y) = (r.x0, r.y1);
                outline.verb(
                    PathVerb::CurveTo,
                    &[x + bl.x - k * bl.x, y, x, y - bl.y + k * bl.y, x, y - bl.y],
                );
            }
            outline.verb(PathVerb::LineTo, &[r.x0, r.y0 + tl.y]);
            if tl.y > 0.0 {
                let (x, y) = (r.x0, r.y0);
                outline.verb(
                    PathVerb::CurveTo,
                    &[x, y + tl.y - k * tl.y, x + tl.x - k * tl.x, y, x + tl.x, y],
                );
            }
            outline.verb(PathVerb::ClosePath, &[]);
        }
        Some(outline)
    }

    fn verb(&mut self, verb: PathVerb, coordinates: &[f64]) {
        self.verbs[self.verb_len] = verb as u8;
        self.verb_len += 1;
        self.points[self.point_len..self.point_len + coordinates.len()]
            .copy_from_slice(coordinates);
        self.point_len += coordinates.len();
    }

    fn verbs(&self) -> &[u8] {
        &self.verbs[..self.verb_len]
    }

    fn points(&self) -> &[f64] {
        &self.points[..self.point_len]
    }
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
    text: &'a mut Text,
}

/// Rasterizes the path and text clips of `resolved_clip` into `work.mask`, over
/// the pixels of `rect`, which lies on whole pixels.
///
/// Each path is filled non-zero (D-73) under its own transform by stages
/// 3–5 and multiplied in: nested clips intersect. Cutting a path to `rect`
/// changes no coverage inside it, because `rect` is pixel-aligned; the rect
/// clips' own fractional edges are applied once, to the draw.
#[allow(clippy::too_many_arguments)]
fn build_mask(
    work: MaskWorkspace<'_>,
    resolved: &otf_2d_engine_scene::ResolvedScene<'_>,
    resolved_clip: &otf_2d_engine_scene::ResolvedClip,
    rect: Rect,
    shift: Affine,
    params: &RenderParams<'_>,
    surface: SurfaceSize,
    stats: &mut RenderStats,
) {
    // `rect` is whole pixels inside the target, so the casts are exact.
    let x0 = rect.x0 as u32;
    let y0 = rect.y0 as u32;
    let x1 = (rect.x1 as u32).min(surface.width);
    let y1 = (rect.y1 as u32).min(surface.height);
    work.mask
        .reset(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0));

    for clip_mask in resolved.clip_masks(resolved_clip) {
        if clip_mask.text_clip_len > 0 {
            // Text (D-106): the glyphs' own coverage, from their cache.
            let scene = resolved.scene();
            let start = clip_mask.text_clip as usize;
            let runs = scene
                .clip_runs()
                .get(start..start + clip_mask.text_clip_len as usize)
                .unwrap_or(&[]);
            let mut raster = Raster {
                flattener: &mut *work.flattener,
                clipped: &mut *work.clipped,
                binner: &mut *work.binner,
                striper: &mut *work.striper,
            };
            let strips = work.text.clip_strips(
                scene,
                runs,
                clip_mask.transform.then(shift),
                Rect::new(x0.into(), y0.into(), x1.into(), y1.into()),
                params,
                surface,
                &mut raster,
                stats,
            );
            work.mask.intersect(&strips);
            continue;
        }
        let Some(view) = resolved.scene().path(clip_mask.path) else {
            continue;
        };
        work.flattener.reset();
        work.flattener.add_path(
            view.raw_verbs(),
            view.raw_points(),
            clip_mask.transform.then(shift),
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

/// Stage 6 for one draw: `paint` through `strips`, under `mask` when the
/// draw has a path clip. Shared by fills, strokes, images and glyph runs, so
/// every paint treats them all alike.
#[allow(clippy::too_many_arguments)]
#[inline]
fn paint_strips(
    target: &mut TargetMut<'_>,
    strips: &Strips<'_>,
    paint: DrawPaint<'_>,
    mask: Option<&CoverageMask>,
    tables: &FineTables,
    stops: &mut Vec<GradientStop>,
    shadows: &mut ShadowTables,
    pattern: Option<&PatternWorker>,
    resolved: &ResolvedScene<'_>,
    draw: &ResolvedDraw,
    draw_transform: Affine,
    params: &RenderParams<'_>,
    simd: Simd,
) -> FineStats {
    let transform = draw_transform;
    let float = target.format().is_float();
    match paint {
        DrawPaint::Pattern { color, .. } => {
            let paint = pattern.and_then(|worker| {
                PatternPaint::new(worker.cell?, &worker.pixels, color, target.format(), tables)
            });
            match paint {
                Some(paint) if float => {
                    render_pattern_f32(target, strips, &paint, mask, simd, params.threads)
                }
                Some(paint) => {
                    render_pattern(target, strips, &paint, mask, tables, simd, params.threads)
                }
                None => FineStats::default(),
            }
        }
        DrawPaint::Shadow { shadow, color } => {
            let paint = ShadowPaint::new(&shadow, transform, color, target.format(), tables);
            let surface = strips.surface();
            match paint.map(|paint| {
                let block = shadow_block(&shadow, transform, surface.width, surface.height);
                paint.tabulated(block, shadows)
            }) {
                Some(paint) if float => {
                    render_shadow_f32(target, strips, &paint, mask, simd, params.threads)
                }
                Some(paint) => {
                    render_shadow(target, strips, &paint, mask, tables, simd, params.threads)
                }
                None => FineStats::default(),
            }
        }
        DrawPaint::Solid(color) if float => render_solid_f32(
            target,
            strips,
            &FloatSolid::in_space(color, tables.space()),
            mask,
            simd,
            params.threads,
        ),
        DrawPaint::Solid(color) => match mask {
            None => render_solid_paint(
                target,
                strips,
                &SolidPaint::new(color, target.format(), tables),
                tables,
                simd,
                params.threads,
            ),
            Some(mask) => render_solid_masked(
                target,
                strips,
                &SolidPaint::new(color, target.format(), tables),
                mask,
                tables,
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
                stops,
            );
            let gradient = GradientPaint::new(geometry, extend, transform, stops, target.format());
            match gradient.map(|gradient| gradient.with_space(tables.space())) {
                Some(gradient) if float => {
                    render_gradient_f32(target, strips, &gradient, mask, simd, params.threads)
                }
                Some(gradient) => render_gradient(
                    target,
                    strips,
                    &gradient,
                    mask,
                    tables,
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
                ResolvedKind::Image { alpha, .. } => (draw_transform, alpha, ImageEdge::Clamp),
                _ => (
                    resolved.scene().transform(transform).then(draw_transform),
                    1.0,
                    ImageEdge::Transparent,
                ),
            };
            let paint = params
                .images
                .and_then(|images| images.image(image))
                .and_then(|view| {
                    ImagePaint::new(view, transform, sampling, alpha, edge, target.format())
                })
                .map(|paint| paint.with_space(tables.space()));
            match paint {
                Some(paint) if float => {
                    render_image_f32(target, strips, &paint, mask, simd, params.threads)
                }
                Some(paint) => {
                    render_image(target, strips, &paint, mask, tables, simd, params.threads)
                }
                // Faded to nothing, or placed by a transform with no
                // inverse: there is nothing to paint.
                None => FineStats::default(),
            }
        }
    }
}

/// A draw's paint, as stage 6 takes it.
enum DrawPaint<'a> {
    /// In sRGB primaries, unclamped; prepared for the pipeline at stage 6.
    Solid(Color),
    /// Stops are prepared at stage 6, into the renderer's reused buffer.
    Gradient {
        geometry: GradientGeometry,
        extend: Extend,
        desc: &'a PaintDesc,
    },
    /// A box shadow in its solid colour (D-99).
    Shadow { shadow: BoxShadow, color: Color },
    /// The view is looked up at stage 6, from the caller's source.
    Image {
        image: ImageRef,
        sampling: Sampling,
        /// Image space to path space, for an image paint.
        transform: TransformRef,
    },
    /// The cell is drawn before stage 6, by `CpuBackend::draw_cell`.
    Pattern {
        pattern: PatternRef,
        transform: TransformRef,
        /// An uncoloured pattern's colour.
        color: Option<Color>,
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
/// The colour a paint record holds, in sRGB primaries, unclamped.
#[inline]
fn solid_color(
    resolved: &otf_2d_engine_scene::ResolvedScene<'_>,
    desc: &PaintDesc,
    cmyk: Option<&CmykConversion<'_>>,
) -> Option<Color> {
    let color = if desc.print_color == NO_REF {
        color_from_record(desc.color, desc.color_space)
    } else {
        print_to_rgb(resolved.scene().paint_color(desc)?, cmyk)
    };
    Some(color.convert_to(ColorSpace::Srgb))
}

fn draw_paint<'a>(
    resolved: &otf_2d_engine_scene::ResolvedScene<'a>,
    draw: &otf_2d_engine_scene::ResolvedDraw,
    cmyk: Option<&CmykConversion<'_>>,
) -> Option<DrawPaint<'a>> {
    let desc = draw
        .paint
        .get()
        .and_then(|index| resolved.scene().paints().get(index))?;
    let [g0, g1, g2, g3, g4, _] = desc.geometry;
    match PaintKind::from_u32(desc.kind)? {
        PaintKind::Solid => Some(DrawPaint::Solid(solid_color(resolved, desc, cmyk)?)),
        PaintKind::Pattern => {
            let pattern = PatternRef::new(desc.image);
            let color = match resolved.scene().pattern(pattern)?.uncolored {
                true => Some(solid_color(resolved, desc, cmyk)?),
                false => None,
            };
            Some(DrawPaint::Pattern {
                pattern,
                transform: TransformRef::new(desc.transform),
                color,
            })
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
        PaintKind::ConicGradient => Some(DrawPaint::Gradient {
            geometry: GradientGeometry::Conic {
                center: Point::new(g0, g1),
                start_angle: g2,
                turns: (g3, g4),
            },
            extend: extend_from(desc.mode),
            desc,
        }),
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
