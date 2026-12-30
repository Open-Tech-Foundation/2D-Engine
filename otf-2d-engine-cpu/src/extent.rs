//! What a layer needs a buffer for (D-125).
//!
//! Stage 2 does not know how far a glyph run or an image reaches: outlines
//! and image sizes are the caller's, lent for the render. It says
//! [`Rect::EVERYTHING`], and a layer holding one is as large as its clip.
//! Here both are at hand, so a layer's buffer is cut to what can show in it.
//!
//! Only the buffer. The layer's frame, whose pixels its draws are rasterized
//! in, stays where stage 2 put it, so the cut is a window onto the layer as a
//! tile is one onto the surface (D-98), and changes no byte.

use alloc::vec::Vec;

use otf_2d_engine_geom::{Affine, Rect};
use otf_2d_engine_raster::RenderParams;
use otf_2d_engine_scene::{JOIN_MITER, ResolvedDraw, ResolvedKind, ResolvedScene, StrokeDesc};

use crate::text::Text;

/// Past this many pixels from the origin, `f32` no longer places an edge to
/// a 256th of one, and the coverage a scanline sums from the left may leave a
/// trace of a shape to its right.
const PRECISE: f64 = 65_536.0;

/// How far a layer reaches, in device pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Extent {
    /// What is drawn in it.
    pub(crate) content: Rect,
    /// The same with the shadows it casts.
    pub(crate) shown: Rect,
}

impl Extent {
    const UNKNOWN: Extent = Extent {
        content: Rect::EVERYTHING,
        shown: Rect::EVERYTHING,
    };
}

/// The extents of a scene's layers, worked out as they are asked for: most
/// layers are plain clips, which need no buffer. Kept across frames for its
/// allocations (I-9).
#[derive(Debug, Default)]
pub(crate) struct Extents {
    layers: Vec<Extent>,
    /// The draws measured so far end here.
    until: usize,
    /// The open layers of the walk, and what is in each.
    open: Vec<(u32, Rect)>,
}

impl Extents {
    /// Forgets the last scene's.
    pub(crate) fn reset(&mut self) {
        self.layers.clear();
        self.until = 0;
    }

    pub(crate) fn memory_usage(&self) -> usize {
        self.layers.capacity() * core::mem::size_of::<Extent>()
            + self.open.capacity() * core::mem::size_of::<(u32, Rect)>()
    }

    /// Layer `layer`'s extent, if [`Extents::measure`] has reached it.
    pub(crate) fn get(&self, layer: u32) -> Extent {
        self.layers
            .get(layer as usize)
            .copied()
            .unwrap_or(Extent::UNKNOWN)
    }

    /// Works out the extent of `layer` and of every layer inside it. Each
    /// draw is looked at once a render, however deep the layers nest: those
    /// inside a layer already measured are too.
    pub(crate) fn measure(
        &mut self,
        resolved: &ResolvedScene<'_>,
        layer: u32,
        text: &mut Text,
        params: &RenderParams<'_>,
    ) {
        let Some(desc) = resolved.layers().get(layer as usize) else {
            return;
        };
        let first = desc.first_draw as usize;
        if first < self.until {
            return;
        }
        let end = first.saturating_add(desc.draw_len as usize);
        let Some(draws) = resolved.draws().get(first..end) else {
            return;
        };
        self.until = end;
        self.layers.resize(resolved.layers().len(), Extent::UNKNOWN);
        self.open.clear();
        for draw in draws {
            let reached = match draw.kind {
                ResolvedKind::BeginLayer { layer } => {
                    self.open.push((layer, Rect::NOTHING));
                    continue;
                }
                ResolvedKind::EndLayer { .. } => {
                    let Some((layer, inside)) = self.open.pop() else {
                        continue;
                    };
                    let extent = close(resolved, layer, inside);
                    if let Some(slot) = self.layers.get_mut(layer as usize) {
                        *slot = extent;
                    }
                    // A mask only takes away from the layer it is in.
                    if resolved
                        .layers()
                        .get(layer as usize)
                        .is_some_and(|desc| desc.mask.is_some())
                    {
                        continue;
                    }
                    extent.shown
                }
                _ => of_draw(resolved, draw, text, params),
            };
            if let Some((_, inside)) = self.open.last_mut() {
                *inside = inside.union(reached);
            }
        }
    }
}

/// The extent of a layer whose draws reach `inside`: under its clip, with its
/// shadows, as stage 2 works it out.
fn close(resolved: &ResolvedScene<'_>, layer: u32, inside: Rect) -> Extent {
    let Some(desc) = resolved.layers().get(layer as usize) else {
        return Extent::UNKNOWN;
    };
    let clip = |clip: u32| {
        resolved
            .clips()
            .get(clip as usize)
            .map_or(Rect::EVERYTHING, |clip| clip.rect)
    };
    let content = inside.intersect(clip(desc.clip));
    if desc.drop_shadows_len == 0 || content.is_empty() {
        return Extent {
            content,
            shown: content,
        };
    }
    let transform = resolved
        .draws()
        .get(desc.first_draw as usize)
        .map_or(Affine::IDENTITY, |begin| begin.transform);
    let shown = desc
        .shadows(resolved.scene())
        .iter()
        .map(|shadow| shadow.on_device(transform).of(content))
        .filter(|bounds| bounds.is_finite())
        .fold(content, Rect::union)
        .intersect(clip(desc.outer_clip));
    Extent { content, shown }
}

/// The pixels `draw` can touch. [`Rect::EVERYTHING`] when that cannot be
/// told, and never less than it does touch.
pub(crate) fn of_draw(
    resolved: &ResolvedScene<'_>,
    draw: &ResolvedDraw,
    text: &mut Text,
    params: &RenderParams<'_>,
) -> Rect {
    let bounds = match draw.kind {
        ResolvedKind::Glyphs { run } => {
            let Some(run) = run.get() else {
                return Rect::NOTHING;
            };
            let bounds = text.extent(resolved.scene(), run, draw.transform, params);
            if bounds.is_empty() {
                return Rect::NOTHING;
            }
            bounds
        }
        ResolvedKind::Image { image, .. } => {
            match crate::render::image_size(params.images, image) {
                Some((width, height)) => draw
                    .transform
                    .transform_rect_bbox(Rect::new(0.0, 0.0, width, height)),
                None => Rect::EVERYTHING,
            }
        }
        _ => draw.bounds,
    };
    if !bounds.is_finite() {
        // Unknown, or past what a float holds; but an empty path is nothing.
        return if bounds == Rect::NOTHING {
            bounds
        } else {
            Rect::EVERYTHING
        };
    }
    // A flattened curve strays from its shape by up to the tolerance.
    let mut bounds = bounds.inflate(params.tolerance.max(0.0) + 1.0);
    let far = [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
        .iter()
        .any(|v| v.abs() > PRECISE);
    if far && !matches!(draw.kind, ResolvedKind::Glyphs { .. }) {
        bounds.x1 = f64::INFINITY;
    }
    bounds
}

/// How far a stroke reaches from its path, before any transform. As stage 2
/// has it: to the end of a miter, or the corner of a square cap.
pub(crate) fn stroke_reach(stroke: &StrokeDesc) -> f64 {
    let miter = if stroke.join == JOIN_MITER {
        f64::from(stroke.miter_limit)
    } else {
        1.0
    };
    f64::from(stroke.width).max(0.0) / 2.0 * miter.max(core::f64::consts::SQRT_2)
}

#[cfg(test)]
mod tests {
    use otf_2d_engine_color::Color;
    use otf_2d_engine_geom::Vec2;
    use otf_2d_engine_raster::otf_fonts_core::Font;
    use otf_2d_engine_raster::{ImageView, PixelFormat, TargetMut};
    use otf_2d_engine_scene::{
        FontIdentity, FontRef, Glyph, GlyphOptions, ImageRef, Join, Paint, ResolveParams, Resolver,
        Sampling, Scene, SceneBuilder, StrokeStyle, TextRenderMode, TextRun,
    };
    use otf_2d_engine_testing::fonts;

    use super::*;
    use crate::CpuRenderer;

    const SIDE: u32 = 240;

    fn solid(alpha: u8) -> Paint {
        Paint::Solid(Color::from_srgb8(10, 40, 90, alpha).into())
    }

    /// The pixels `scene`'s one draw leaves a mark on, and the extent it is
    /// given.
    fn ink_and_extent(scene: &Scene, params: &RenderParams<'_>) -> (Rect, Rect) {
        let mut pixels = vec![0; (SIDE * SIDE * 4) as usize];
        let mut target =
            TargetMut::new(&mut pixels, SIDE, SIDE, PixelFormat::Rgba8Premul).expect("target");
        CpuRenderer::new()
            .render(scene, &mut target, params)
            .expect("render");
        let mut ink = Rect::NOTHING;
        for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            if *pixel != [0; 4] {
                let (x, y) = (f64::from(i as u32 % SIDE), f64::from(i as u32 / SIDE));
                ink = ink.union(Rect::new(x, y, x + 1.0, y + 1.0));
            }
        }
        let surface = Rect::new(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        let mut resolver = Resolver::new();
        let resolved = resolver.resolve(scene, &ResolveParams::new(surface));
        let mut text = Text::default();
        text.prepare(scene, params).expect("fonts");
        let extent = of_draw(&resolved, &resolved.draws()[0], &mut text, params);
        (ink, extent)
    }

    #[allow(clippy::ptr_arg)] // Lent as `dyn`, which a slice cannot be.
    fn params(fonts: &Vec<Font>, bypass: bool) -> RenderParams<'_> {
        let mut params = RenderParams::new(SIDE, SIDE);
        params.base_color = Color::from_rgba_f32(0.0, 0.0, 0.0, 0.0);
        params.fonts = Some(fonts);
        params.bypass_caches = bypass;
        params
    }

    fn transforms() -> [(&'static str, Affine); 5] {
        let at = Affine::translate(Vec2::new(110.3, 130.6));
        [
            ("upright", at),
            ("rotated", Affine::rotate(0.7).then(at)),
            ("upside down", Affine::scale_non_uniform(-1.0, 1.3).then(at)),
            (
                "a quarter turn",
                Affine::new([0.0, 1.0, -1.0, 0.0, 110.3, 130.6]),
            ),
            ("skewed", Affine::new([1.0, 0.4, -0.9, 0.7, 110.3, 130.6])),
        ]
    }

    /// Every glyph of every test font: accents, descenders, marks drawn left
    /// of their origin, glyphs wider than their advance, colour glyphs of
    /// each kind of paint, and none. Upright and turned, plain, widened,
    /// slanted and stroked, no pixel may be marked outside the extent.
    #[test]
    fn no_glyph_marks_a_pixel_outside_its_extent() {
        for name in [
            fonts::TRUETYPE_VARIABLE,
            fonts::CFF,
            fonts::CFF2_VARIABLE,
            fonts::COLR,
            fonts::COLR_DAMAGED,
            fonts::HEBREW,
            fonts::TAMIL,
        ] {
            let fonts = vec![Font::from_bytes(fonts::bytes(name), 0).expect("font")];
            let count = fonts[0].info().glyph_count;
            let mut marked = 0;
            for id in 0..count {
                // Each glyph one way, each way on many glyphs.
                let n = id as usize;
                let (what, transform) = transforms()[n % 5];
                let miter = StrokeStyle::new(3.0).with_join(Join::Miter { limit: 10.0 });
                let (fill, stroke) = (solid(255), solid(128));
                let mode = [
                    TextRenderMode::Fill,
                    TextRenderMode::Fill,
                    TextRenderMode::FillStroke,
                    TextRenderMode::Stroke,
                ][n / 5 % 4];
                let options = GlyphOptions {
                    synthetic_bold: if n % 3 == 1 { 0.08 } else { 0.0 },
                    synthetic_skew: if n % 7 > 4 { 0.3 } else { 0.0 },
                    ..GlyphOptions::default()
                };
                let mut scene = Scene::new();
                let mut sb = SceneBuilder::new(&mut scene);
                let font = FontRef::new(0);
                let identity = FontIdentity::new(fonts[0].fingerprint(), fonts[0].index());
                sb.add_font(font, identity).expect("a font");
                sb.draw_text_run(&TextRun {
                    transform,
                    options,
                    mode,
                    stroke: mode.strokes().then_some((&miter, &stroke)),
                    ..TextRun::new(font, 44.0, &fill, &[Glyph { id, x: 0.2, y: 0.4 }])
                })
                .expect("run");
                sb.finish().expect("balanced");
                for bypass in [false, true] {
                    let (ink, extent) = ink_and_extent(&scene, &params(&fonts, bypass));
                    let at = format!("{name} glyph {id}, {what}, {mode:?}, {options:?}");
                    if ink.is_empty() {
                        continue;
                    }
                    marked += 1;
                    assert!(extent.is_finite(), "{at}: unknown");
                    assert!(extent.contains_rect(ink), "{at}: {ink:?} past {extent:?}");
                }
            }
            assert!(marked > 10, "{name}: {marked} glyphs drawn");
        }
    }

    /// The bounds are worth having: near the ink, not the em or the surface.
    #[test]
    fn a_words_extent_is_close_around_it() {
        let fonts =
            vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).expect("font")];
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        let identity = FontIdentity::new(fonts[0].fingerprint(), fonts[0].index());
        sb.add_font(FontRef::new(0), identity).expect("a font");
        let glyphs: Vec<Glyph> = "tuba"
            .chars()
            .zip(0u8..)
            .map(|(ch, i)| Glyph {
                id: fonts[0].glyph_id(ch).expect("a letter").0,
                x: 40.0 + 16.0 * f32::from(i),
                y: 90.0,
            })
            .collect();
        sb.draw_glyphs(
            FontRef::new(0),
            24.0,
            Affine::IDENTITY,
            &solid(255),
            &glyphs,
            GlyphOptions::default(),
            None,
        )
        .expect("run");
        sb.finish().expect("balanced");
        let (ink, extent) = ink_and_extent(&scene, &params(&fonts, false));
        assert!(!ink.is_empty() && extent.contains_rect(ink));
        assert!(
            ink.inflate(5.0).contains_rect(extent),
            "{ink:?}, {extent:?}"
        );
    }

    #[test]
    fn an_images_extent_is_its_rectangle_and_an_unknown_one_is_everything() {
        let pixels = [255u8; 20 * 10 * 4];
        let images = [ImageView::new(&pixels, 20, 10, PixelFormat::Rgba8Premul)];
        for (what, transform) in transforms() {
            let mut scene = Scene::new();
            let mut sb = SceneBuilder::new(&mut scene);
            sb.draw_image(ImageRef::new(0), transform, Sampling::Bilinear, 1.0)
                .expect("image");
            sb.finish().expect("balanced");
            let fonts = Vec::new();
            let mut params = params(&fonts, false);
            params.images = Some(&images);
            let (ink, extent) = ink_and_extent(&scene, &params);
            assert!(extent.contains_rect(ink), "{what}: {ink:?} past {extent:?}");
            assert!(ink.inflate(4.0).contains_rect(extent), "{what}: {extent:?}");

            params.images = None;
            let mut resolver = Resolver::new();
            let resolved = resolver.resolve(
                &scene,
                &ResolveParams::new(Rect::new(0.0, 0.0, 240.0, 240.0)),
            );
            let draw = &resolved.draws()[0];
            let extent = of_draw(&resolved, draw, &mut Text::default(), &params);
            assert_eq!(extent, Rect::EVERYTHING, "{what}");
        }
    }

    /// Text whose font was not looked up, or placed past what a float holds,
    /// is unknown, never nothing.
    #[test]
    fn text_that_cannot_be_measured_is_everything() {
        let fonts =
            vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).expect("font")];
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        let identity = FontIdentity::new(fonts[0].fingerprint(), fonts[0].index());
        sb.add_font(FontRef::new(0), identity).expect("a font");
        sb.draw_glyphs(
            FontRef::new(0),
            20.0,
            Affine::IDENTITY,
            &solid(255),
            &[Glyph {
                id: 5,
                x: 0.0,
                y: 0.0,
            }],
            GlyphOptions::default(),
            None,
        )
        .expect("run");
        sb.finish().expect("balanced");
        let params = params(&fonts, false);
        let unprepared = Text::default().extent(&scene, 0, Affine::IDENTITY, &params);
        assert_eq!(unprepared, Rect::EVERYTHING);
        let mut text = Text::default();
        text.prepare(&scene, &params).expect("fonts");
        let huge = Affine::scale(f64::MAX);
        assert_eq!(text.extent(&scene, 0, huge, &params), Rect::EVERYTHING);
    }
}
