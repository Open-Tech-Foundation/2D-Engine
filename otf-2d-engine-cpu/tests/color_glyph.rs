//! T4.4: colour glyphs (`COLR` v0 and v1), painted by the CPU backend (D-95).
//!
//! The test font is otf-fonts' `NotoSansVF-Colr.ttf`: one glyph for each
//! kind of paint (see `otf_2d_engine_testing::fonts::COLR`). Palette 0 is
//! red, green, half-transparent blue and yellow.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams, Simd};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_raster::GlyphOutlines;
use otf_2d_engine_scene::{
    BlendSpace, ColorStop, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint,
    Scene, SceneBuilder,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const COLR: FontRef = FontRef::new(0);
const DAMAGED: FontRef = FontRef::new(1);

/// Every glyph of the test font with colour data, and `t` without.
const GLYPHS: &str = "Habefgimnosvt";

fn registry() -> Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            [fonts::COLR, fonts::COLR_DAMAGED]
                .into_iter()
                .map(|name| Font::from_bytes(fonts::bytes(name), 0).unwrap())
                .collect()
        })
        .clone()
}

/// Adds the registry's fonts under their handles, as a scene records them
/// (D-97).
fn add_fonts(sb: &mut SceneBuilder<'_>) {
    for (i, font) in registry().iter().enumerate() {
        sb.add_font(
            FontRef::new(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .expect("a font");
    }
}

fn id(fonts: &[Font], font: FontRef, ch: char) -> u32 {
    fonts[font.get().unwrap()].glyph_id(ch).unwrap().0
}

fn solid(r: u8, g: u8, b: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(r, g, b, 255).into())
}

/// The run colour, for the foreground entry.
fn purple() -> Paint {
    solid(120, 40, 160)
}

/// [`scene`], declaring `space` first (D-100).
fn scene_in(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    scene(|sb| {
        sb.set_blend_space(space).unwrap();
        build(sb);
    })
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    add_fonts(&mut sb);
    build(&mut sb);
    sb.finish().unwrap();
    scene
}

fn one(
    sb: &mut SceneBuilder<'_>,
    font: FontRef,
    glyph: u32,
    x: f32,
    y: f32,
    size: f32,
    paint: &Paint,
) {
    sb.draw_glyphs(
        font,
        size,
        Affine::IDENTITY,
        paint,
        &[Glyph { id: glyph, x, y }],
        GlyphOptions::default(),
        None,
    )
    .unwrap();
}

struct Rendered {
    pixels: Vec<u8>,
    stats: otf_2d_engine_cpu::RenderStats,
}

fn render_with(
    renderer: &mut CpuRenderer,
    scene: &Scene,
    (width, height): (u32, u32),
    bypass: bool,
) -> Rendered {
    let fonts = registry();
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = support::background();
    params.fonts = Some(&fonts);
    params.bypass_caches = bypass;
    let stats = renderer
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    Rendered {
        pixels: pixmap.into_data(),
        stats,
    }
}

fn render(scene: &Scene, size: (u32, u32)) -> Rendered {
    render_with(&mut CpuRenderer::new(), scene, size, false)
}

fn difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

// Golden images.

/// Every glyph in its own cell at device scale `s`; below, `m` at `wght`
/// 900, `f` under a gradient paint (black foreground) and at half alpha,
/// `e` rotated and `b` at a quarter-pixel offset.
fn sheet(sb: &mut SceneBuilder<'_>, s: f64) {
    let fonts = registry();
    let size = 32.0;
    let scale = Affine::scale(s);
    let draw = |sb: &mut SceneBuilder<'_>, ch: char, place: Affine, paint: &Paint, o| {
        sb.draw_glyphs(
            COLR,
            size,
            place.then(scale),
            paint,
            &[Glyph {
                id: id(&fonts, COLR, ch),
                x: 0.0,
                y: 0.0,
            }],
            o,
            None,
        )
        .unwrap();
    };
    let at = |x: f64, y: f64| Affine::translate(Vec2::new(x, y));
    for (i, ch) in GLYPHS.chars().enumerate() {
        draw(
            sb,
            ch,
            at(6.0 + 46.0 * i as f64, 40.0),
            &purple(),
            GlyphOptions::default(),
        );
    }
    let heavy = GlyphOptions {
        variations: sb.intern_variations(&[900.0]).unwrap(),
        ..GlyphOptions::default()
    };
    draw(sb, 'm', at(6.0, 90.0), &purple(), heavy);
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(200, 30, 30, 255)),
            ColorStop::new(1.0, Color::from_srgb8(30, 30, 200, 255)),
        ])
        .unwrap();
    let gradient = Paint::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(30.0, 0.0),
        stops,
        extend: Extend::Pad,
    };
    draw(sb, 'f', at(70.0, 90.0), &gradient, GlyphOptions::default());
    let faded = Paint::Solid(Color::from_srgb8(120, 40, 160, 128).into());
    draw(sb, 'f', at(116.0, 90.0), &faded, GlyphOptions::default());
    draw(
        sb,
        'e',
        Affine::rotate(-0.5).then(at(170.0, 92.0)),
        &purple(),
        GlyphOptions::default(),
    );
    draw(
        sb,
        'b',
        at(230.25, 90.0),
        &purple(),
        GlyphOptions::default(),
    );
    draw(sb, 't', at(280.0, 90.0), &gradient, GlyphOptions::default());
}

fn golden_sheet(s: u32, bypass: bool) -> Result<Image, String> {
    let fonts = registry();
    let (width, height) = (610 * s, 110 * s);
    let scene = scene(|sb| sheet(sb, f64::from(s)));
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = support::background();
    params.fonts = Some(&fonts);
    params.bypass_caches = bypass;
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .map_err(|e| e.to_string())?;
    if stats.glyphs_skipped != 0 {
        return Err(format!("{} glyphs skipped", stats.glyphs_skipped));
    }
    params.bypass_caches = false;
    support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())?;
    // The windows are checked once; bypassing the caches is not about them.
    if !bypass {
        support::tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)?;
    }
    Image::from_rgba8(width, height, pixmap.into_data()).map_err(|e| e.to_string())
}

#[test]
fn color_glyph_goldens_at_three_scales() {
    fn x1(bypass: bool) -> Result<Image, String> {
        golden_sheet(1, bypass)
    }
    fn x2(bypass: bool) -> Result<Image, String> {
        golden_sheet(2, bypass)
    }
    fn x3(bypass: bool) -> Result<Image, String> {
        golden_sheet(3, bypass)
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("color_glyphs_1x", x1));
    suite.register(GoldenCase::new("color_glyphs_2x", x2));
    suite.register(GoldenCase::new("color_glyphs_3x", x3));
    suite.run_or_panic();
}

/// D-100: a colour glyph's layers composite in the scene's blend space.
/// `f` lays half-alpha yellow over the text colour and `a` runs a gradient
/// to half-transparent blue; drawn large, alone and at half alpha, over the
/// light background, in each space.
fn translucent_layers(space: BlendSpace) -> Result<Image, String> {
    let fonts = registry();
    let (width, height) = (300, 100);
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.set_blend_space(space).map_err(|e| e.to_string())?;
        add_fonts(&mut sb);
        let faded = Paint::Solid(Color::from_srgb8(120, 40, 160, 128).into());
        for (i, (ch, paint)) in [('f', purple()), ('a', purple()), ('f', faded)]
            .into_iter()
            .enumerate()
        {
            one(
                &mut sb,
                COLR,
                id(&fonts, COLR, ch),
                10.0 + 96.0 * i as f32,
                80.0,
                72.0,
                &paint,
            );
        }
        sb.finish().map_err(|e| e.to_string())?;
    }
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = support::background();
    params.fonts = Some(&fonts);
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .map_err(|e| e.to_string())?;
    if stats.glyphs_skipped != 0 {
        return Err(format!("{} glyphs skipped", stats.glyphs_skipped));
    }
    support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())?;
    support::tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)?;
    Image::from_rgba8(width, height, pixmap.into_data()).map_err(|e| e.to_string())
}

#[test]
fn translucent_colour_layers_goldens_in_both_blend_spaces() {
    fn linear(_: bool) -> Result<Image, String> {
        translucent_layers(BlendSpace::LinearLight)
    }
    fn srgb(_: bool) -> Result<Image, String> {
        translucent_layers(BlendSpace::Srgb)
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("color_glyph_translucent_linear", linear));
    suite.register(GoldenCase::new("color_glyph_translucent_srgb", srgb));
    suite.run_or_panic();
    // The two spaces differ where the layers are translucent.
    let (a, b) = (linear(false).unwrap(), srgb(false).unwrap());
    assert!(
        difference(a.data(), b.data()) > 20,
        "the blend space changed no colour glyph pixel"
    );
}

// Against ordinary paths.

/// Design units to the target for a glyph at `(x, y)`, 48 px: exact under
/// the D-93 snapping (48 px per em is whole quarter pixels).
fn placed(x: f64, y: f64) -> Affine {
    Affine::new([0.048, 0.0, 0.0, -0.048, x, y])
}

/// `ch`'s outline mapped into target pixels, as the glyph path maps it.
fn outline(ch: char, at: Affine) -> otf_2d_engine_geom::Path {
    let fonts = registry();
    let outlines = GlyphOutlines::new(&fonts[0], &[]).unwrap();
    let mut path = PathBuilder::new();
    outlines
        .outline(id(&fonts, COLR, ch), at, &mut path)
        .unwrap();
    path.build()
}

#[test]
fn solid_layers_match_the_same_shapes_filled_as_paths() {
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        solid_layers_match_paths_in(space);
    }
}

/// In either blend space a colour glyph's layers composite as the same
/// shapes filled as paths do (D-100).
fn solid_layers_match_paths_in(space: BlendSpace) {
    let at = placed(20.0, 60.0);
    // H: palette entry 0, red.
    let glyph = render(
        &scene_in(space, |sb| {
            one(
                sb,
                COLR,
                id(&registry(), COLR, 'H'),
                20.0,
                60.0,
                48.0,
                &purple(),
            )
        }),
        (80, 80),
    );
    let paths = render(
        &scene_in(space, |sb| {
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &solid(255, 0, 0),
                &outline('H', at),
            )
            .unwrap();
        }),
        (80, 80),
    );
    let diff = difference(&glyph.pixels, &paths.pixels);
    assert!(diff <= 2, "H differs by {diff}");

    // f: the foreground colour on `f`, then yellow at half alpha on `i`.
    let glyph = render(
        &scene_in(space, |sb| {
            one(
                sb,
                COLR,
                id(&registry(), COLR, 'f'),
                20.0,
                60.0,
                48.0,
                &purple(),
            )
        }),
        (80, 80),
    );
    let paths = render(
        &scene_in(space, |sb| {
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &purple(),
                &outline('f', at),
            )
            .unwrap();
            let yellow = Paint::Solid(
                Color::from_srgb8(255, 204, 0, 255)
                    .with_alpha_multiplied(0.5)
                    .into(),
            );
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &yellow,
                &outline('i', at),
            )
            .unwrap();
        }),
        (80, 80),
    );
    let diff = difference(&glyph.pixels, &paths.pixels);
    assert!(diff <= 2, "f differs by {diff}");
}

#[test]
fn a_linear_gradient_layer_matches_a_gradient_filled_path() {
    // a: green to half-alpha blue (entry 2's own alpha 128, times 0.5),
    // from (0, 0) to (500, 0) in font units, padded, inside the clip box
    // (0, -10)–(600, 700).
    let at = placed(20.0, 60.0);
    let glyph = render(
        &scene(|sb| {
            one(
                sb,
                COLR,
                id(&registry(), COLR, 'a'),
                20.0,
                60.0,
                48.0,
                &purple(),
            )
        }),
        (80, 80),
    );
    let paths = render(
        &scene(|sb| {
            let stops = sb
                .intern_stops(&[
                    ColorStop::new(0.0, Color::from_srgb8(0, 128, 0, 255)),
                    ColorStop::new(
                        1.0,
                        Color::from_srgb8(0, 0, 255, 128).with_alpha_multiplied(0.5),
                    ),
                ])
                .unwrap();
            let gradient = Paint::LinearGradient {
                start: at * Point::new(0.0, 0.0),
                end: at * Point::new(500.0, 0.0),
                stops,
                extend: Extend::Pad,
            };
            let (p0, p1) = (at * Point::new(0.0, -10.0), at * Point::new(600.0, 700.0));
            let mut clip = PathBuilder::new();
            clip.rect(Rect::new(
                p0.x.min(p1.x),
                p0.y.min(p1.y),
                p0.x.max(p1.x),
                p0.y.max(p1.y),
            ));
            sb.push_layer(
                otf_2d_engine_color::BlendMode::SrcOver,
                1.0,
                Affine::IDENTITY,
                Some(&clip.build()),
            )
            .unwrap();
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &gradient,
                &outline('a', at),
            )
            .unwrap();
            sb.pop_layer().unwrap();
        }),
        (80, 80),
    );
    let diff = difference(&glyph.pixels, &paths.pixels);
    assert!(diff <= 2, "a differs by {diff}");
}

// The cache.

#[test]
fn colour_glyphs_are_cached_in_their_own_atlas_and_bypassing_changes_no_byte() {
    let fonts = registry();
    let mut renderer = CpuRenderer::new();
    let page = |sb: &mut SceneBuilder<'_>, size: f32| {
        for (i, ch) in GLYPHS.chars().enumerate() {
            one(
                sb,
                COLR,
                id(&fonts, COLR, ch),
                4.0 + size * 1.1 * i as f32,
                size * 1.2,
                size,
                &purple(),
            );
        }
    };
    let text = scene(|sb| page(sb, 24.0));
    let first = render_with(&mut renderer, &text, (420, 40), false);
    let again = render_with(&mut renderer, &text, (420, 40), false);
    assert!(first.pixels == again.pixels);
    // 12 colour glyphs painted once, then found; `t` is coverage.
    assert_eq!(first.stats.glyphs_rasterized, 13, "{:?}", first.stats);
    assert_eq!(again.stats.glyphs_cached, 13, "{:?}", again.stats);
    let stats = renderer.backend().cache_stats();
    assert!(stats.glyph_color_bytes > 0, "{stats:?}");
    assert!(
        stats.glyph_color_bytes <= otf_2d_engine_cpu::CacheBudgets::default().glyph_color_bytes
    );
    let bypassed = render_with(&mut CpuRenderer::new(), &text, (420, 40), true);
    assert!(bypassed.pixels == first.pixels);

    // A different text colour is a different bitmap for `f` only.
    let red = scene(|sb| {
        for (i, ch) in GLYPHS.chars().enumerate() {
            one(
                sb,
                COLR,
                id(&fonts, COLR, ch),
                4.0 + 26.4 * i as f32,
                28.8,
                24.0,
                &solid(200, 0, 0),
            );
        }
    });
    let recoloured = render_with(&mut renderer, &red, (420, 40), false);
    assert_eq!(
        recoloured.stats.glyphs_rasterized, 1,
        "only f uses the text colour; t's coverage is the same: {:?}",
        recoloured.stats
    );
}

#[test]
fn a_small_colour_atlas_evicts_and_still_draws_every_frame_exactly() {
    let fonts = registry();
    let mut small = CpuRenderer::new();
    // Two 64² RGBA pages: a handful of glyphs.
    let budget = 2 * 64 * 64 * 4;
    small.backend_mut().set_color_atlas_pages(budget, 64);
    for frame in 0..12 {
        let size = 14.0 + (frame * 5 % 22) as f32;
        let text = scene(|sb| {
            for (i, ch) in GLYPHS.chars().enumerate() {
                one(
                    sb,
                    COLR,
                    id(&fonts, COLR, ch),
                    2.0 + 30.0 * i as f32,
                    34.0,
                    size,
                    &purple(),
                );
            }
        });
        let cached = render_with(&mut small, &text, (400, 48), false);
        let bypassed = render_with(&mut CpuRenderer::new(), &text, (400, 48), true);
        assert!(cached.pixels == bypassed.pixels, "frame {frame}");
        assert!(small.backend().cache_stats().glyph_color_bytes <= budget);
    }
    let stats = small.backend().cache_stats();
    assert!(stats.evictions > 0, "{stats:?}");
}

#[test]
fn threads_and_kernels_change_no_colour_glyph_byte() {
    use otf_2d_engine_testing::pool::ScopedPool;
    let fonts = registry();
    let text = scene(|sb| {
        for (i, ch) in GLYPHS.chars().enumerate() {
            one(
                sb,
                COLR,
                id(&fonts, COLR, ch),
                4.0 + 40.0 * i as f32,
                40.0,
                36.0,
                &purple(),
            );
        }
    });
    let reference = render(&text, (540, 56)).pixels;
    for threads in [1, 4] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let mut pixmap = Pixmap::new(540, 56, PixelFormat::Rgba8Premul);
            let mut params = RenderParams::new(540, 56);
            params.base_color = support::background();
            params.fonts = Some(&fonts);
            params.threads = Some(&pool);
            params.simd = simd;
            CpuRenderer::new()
                .render(&text, &mut pixmap.as_target(), &params)
                .unwrap();
            assert!(
                pixmap.data() == reference.as_slice(),
                "{threads} threads, {simd:?}"
            );
        }
    }
}

// Damage and allocation.

#[test]
fn a_damaged_paint_graph_skips_the_glyph_and_paints_nothing_of_it() {
    let fonts = registry();
    let blank = render(&scene(|_| {}), (120, 60)).pixels;
    for ch in ['r', 'u'] {
        let text = scene(|sb| {
            one(
                sb,
                DAMAGED,
                id(&fonts, DAMAGED, ch),
                10.0,
                44.0,
                40.0,
                &purple(),
            )
        });
        for bypass in [false, true] {
            let drawn = render_with(&mut CpuRenderer::new(), &text, (120, 60), bypass);
            assert_eq!(drawn.stats.glyphs_skipped, 1, "{ch}: {:?}", drawn.stats);
            assert!(drawn.pixels == blank, "{ch}: something of it was drawn");
        }
    }
    // The same font's sound glyphs still draw.
    let h = scene(|sb| {
        one(
            sb,
            DAMAGED,
            id(&fonts, DAMAGED, 'H'),
            10.0,
            44.0,
            40.0,
            &purple(),
        )
    });
    let drawn = render(&h, (120, 60));
    assert_eq!(drawn.stats.glyphs_skipped, 0);
    assert!(drawn.pixels != blank);
}

#[test]
fn a_steady_state_colour_glyph_frame_allocates_nothing() {
    let fonts = registry();
    let text = scene(|sb| {
        for (i, ch) in GLYPHS.chars().enumerate() {
            one(
                sb,
                COLR,
                id(&fonts, COLR, ch),
                4.0 + 30.0 * i as f32,
                30.0,
                26.0,
                &purple(),
            );
        }
    });
    let mut renderer = CpuRenderer::new();
    let mut pixmap = Pixmap::new(400, 40, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(400, 40);
    params.fonts = Some(&fonts);
    let ((), first) = measure(|| {
        renderer
            .render(&text, &mut pixmap.as_target(), &params)
            .unwrap();
    });
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let ((), second) = measure(|| {
        renderer
            .render(&text, &mut pixmap.as_target(), &params)
            .unwrap();
    });
    assert_eq!(
        second.acquisitions(),
        0,
        "a repeated colour glyph frame allocated"
    );
    // With the cache bypassed every glyph is painted again, into buffers
    // the first such frame grew.
    params.bypass_caches = true;
    renderer
        .render(&text, &mut pixmap.as_target(), &params)
        .unwrap();
    let ((), third) = measure(|| {
        renderer
            .render(&text, &mut pixmap.as_target(), &params)
            .unwrap();
    });
    assert_eq!(
        third.acquisitions(),
        0,
        "painting colour glyphs again allocated"
    );
}

/// The SVG writer writes glyphs as outlines only, so the colour-glyph
/// sheet is refused, naming a colour glyph, rather than written in the
/// text colour.
#[test]
fn the_svg_writer_refuses_colour_glyphs() {
    let fonts = registry();
    let scene = svg_round_trip::pixel_scene(|sb| {
        add_fonts(sb);
        sheet(sb, 1.0);
    });
    let lent = svg_round_trip::Lent {
        fonts: Some(&fonts),
        ..Default::default()
    };
    let error = svg_round_trip::write(&scene, 610, 110, &lent).expect_err("refused");
    assert!(error.contains("colour glyph"), "{error}");
}
