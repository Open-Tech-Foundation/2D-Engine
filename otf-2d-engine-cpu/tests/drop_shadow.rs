//! Drop shadows of layers (D-110): against Chrome's `drop-shadow()`, against
//! resvg, in tiles, and what a shadow means with the clips, masks, groups
//! and patterns around it.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{
    Backdrop, CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderError, RenderParams, Simd,
};
use otf_2d_engine_geom::{Affine, Path, Rect, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, DropShadow, EncodeError, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions,
    LayerOptions, MaskKind, Paint, Scene, SceneBuilder, Tiling,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, star, tiles};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 200;
const HEIGHT: u32 = 160;
const SPACES: [BlendSpace; 2] = [BlendSpace::LinearLight, BlendSpace::Srgb];

fn rgba(r: u8, g: u8, b: u8, alpha: f32) -> Color {
    Color::from_srgb8(r, g, b, (alpha * 255.0).round() as u8)
}

fn black(alpha: f32) -> Color {
    rgba(0, 0, 0, alpha)
}

fn shadow(x: f64, y: f64, sigma: f64, color: Color) -> DropShadow {
    DropShadow {
        offset: Vec2::new(x, y),
        sigma,
        ..DropShadow::new(color)
    }
}

fn fill(sb: &mut SceneBuilder<'_>, c: Color, path: &Path, transform: Affine) {
    sb.fill(FillRule::NonZero, transform, &Paint::Solid(c.into()), path)
        .expect("fill");
}

fn cast(sb: &mut SceneBuilder<'_>, alpha: f32, shadows: &[DropShadow], transform: Affine) {
    let options = LayerOptions {
        alpha,
        ..LayerOptions::default()
    };
    sb.push_layer_with_shadows(&options, shadows, transform, None)
        .expect("layer");
}

fn boxes(sb: &mut SceneBuilder<'_>, transform: Affine) {
    let first = rect(50.0, 40.0, 110.0, 90.0);
    fill(sb, rgba(230, 180, 40, 1.0), &first, transform);
    let second = rect(90.0, 70.0, 140.0, 110.0);
    fill(sb, rgba(24, 42, 196, 0.5), &second, transform);
}

/// The cases of `tests/chrome/drop_shadows.py`.
const CASES: [&str; 9] = [
    "drop_soft",
    "drop_small",
    "drop_sharp",
    "drop_wide",
    "drop_chain",
    "drop_clipped",
    "drop_faded",
    "drop_from_outside",
    "drop_scaled",
];

fn case(sb: &mut SceneBuilder<'_>, name: &str) {
    let plain = Affine::IDENTITY;
    let one = |sb: &mut SceneBuilder<'_>, shadow, transform| {
        cast(sb, 1.0, &[shadow], transform);
        boxes(sb, transform);
        sb.pop_layer().expect("pop");
    };
    match name {
        "drop_soft" => one(sb, shadow(6.0, 8.0, 5.0, black(0.6)), plain),
        "drop_small" => one(sb, shadow(3.0, 3.0, 1.2, rgba(160, 20, 60, 0.9)), plain),
        "drop_sharp" => one(sb, shadow(-10.0, 6.0, 0.0, rgba(40, 60, 210, 1.0)), plain),
        "drop_wide" => one(sb, shadow(0.0, 12.0, 16.0, black(0.9)), plain),
        "drop_chain" => {
            cast(sb, 1.0, &[shadow(0.0, 14.0, 3.0, black(0.7))], plain);
            one(sb, shadow(12.0, 0.0, 0.0, rgba(24, 142, 96, 1.0)), plain);
            sb.pop_layer().expect("pop");
        }
        "drop_clipped" => {
            let clip = rect(60.0, 50.0, 120.0, 100.0);
            let shadows = [shadow(8.0, 8.0, 4.0, black(0.8))];
            sb.push_layer_with_shadows(&LayerOptions::default(), &shadows, plain, Some(&clip))
                .expect("layer");
            boxes(sb, plain);
            sb.pop_layer().expect("pop");
        }
        "drop_faded" => {
            cast(sb, 0.5, &[shadow(8.0, 8.0, 4.0, black(0.8))], plain);
            boxes(sb, plain);
            sb.pop_layer().expect("pop");
        }
        "drop_from_outside" => one(
            sb,
            shadow(140.0, 4.0, 3.0, rgba(200, 40, 120, 1.0)),
            Affine::translate(Vec2::new(-140.0, 0.0)),
        ),
        "drop_scaled" => one(
            sb,
            shadow(8.0, 8.0, 4.0, black(0.8)),
            Affine::scale_non_uniform(1.5, 0.75),
        ),
        other => panic!("no case {other}"),
    }
}

/// Everything a shadow meets: clips that are not rectangles around and in
/// it, a mask, a blend, a list, nesting, a knockout group, a pattern, and
/// edges at fractions of a pixel, some off the surface.
fn busy(sb: &mut SceneBuilder<'_>) {
    let plain = Affine::IDENTITY;
    fill(
        sb,
        rgba(250, 244, 230, 1.0),
        &rect(0.0, 0.0, 200.0, 80.3),
        plain,
    );
    let around = star((70.2, 70.4), 78.0, 5);
    sb.push_layer(BlendMode::SrcOver, 0.9, plain, Some(&around))
        .expect("layer");
    let list = [
        shadow(9.3, 7.6, 2.5, rgba(200, 40, 40, 0.8)),
        shadow(-14.0, -3.5, 0.9, rgba(20, 90, 200, 0.6)),
        shadow(0.0, 20.0, 8.0, black(0.5)),
    ];
    let options = LayerOptions {
        blend: BlendMode::Multiply,
        ..LayerOptions::default()
    };
    let turned = Affine::rotate(0.2).then(Affine::translate(Vec2::new(12.0, -8.0)));
    sb.push_layer_with_shadows(&options, &list, turned, Some(&star((70.0, 70.0), 50.0, 7)))
        .expect("layer");
    fill(
        sb,
        rgba(240, 200, 60, 0.9),
        &rect(20.4, 30.2, 110.7, 90.5),
        plain,
    );
    cast(
        sb,
        0.8,
        &[shadow(4.0, 4.0, 1.5, rgba(0, 120, 60, 1.0))],
        plain,
    );
    fill(
        sb,
        rgba(90, 200, 160, 0.7),
        &star((74.0, 62.0), 26.0, 5),
        plain,
    );
    sb.pop_layer().expect("pop");
    sb.push_mask(MaskKind::Luminosity).expect("mask");
    fill(
        sb,
        rgba(255, 255, 255, 1.0),
        &rect(0.0, 0.0, 80.5, 200.0),
        plain,
    );
    fill(
        sb,
        rgba(128, 128, 128, 1.0),
        &rect(80.5, 0.0, 200.0, 200.0),
        plain,
    );
    for _ in 0..3 {
        sb.pop_layer().expect("pop");
    }
    let knockout = LayerOptions {
        knockout: true,
        ..LayerOptions::default()
    };
    sb.push_layer_with(&knockout, plain, Some(&rect(118.5, 8.5, 196.4, 150.0)))
        .expect("layer");
    fill(
        sb,
        rgba(60, 60, 200, 1.0),
        &rect(120.0, 20.0, 180.0, 120.0),
        plain,
    );
    cast(
        sb,
        0.7,
        &[shadow(10.0, 10.0, 3.0, rgba(0, 0, 0, 0.7))],
        plain,
    );
    fill(
        sb,
        rgba(230, 90, 60, 0.8),
        &star((150.0, 60.0), 30.0, 5),
        plain,
    );
    sb.pop_layer().expect("pop");
    push_inner_cast(sb);
    sb.pop_layer().expect("pop");
    // Mostly off the surface, its shadow on it.
    cast(
        sb,
        1.0,
        &[shadow(60.4, -40.0, 4.0, rgba(120, 0, 160, 1.0))],
        plain,
    );
    fill(
        sb,
        rgba(0, 0, 0, 1.0),
        &star((-20.0, 180.0), 28.0, 5),
        plain,
    );
    sb.pop_layer().expect("pop");
}

/// An element of a knockout group that has a shadow only further inside.
fn push_inner_cast(sb: &mut SceneBuilder<'_>) {
    let plain = Affine::IDENTITY;
    sb.push_layer(BlendMode::SrcOver, 0.8, plain, None)
        .expect("layer");
    cast(
        sb,
        1.0,
        &[shadow(-6.0, 9.0, 2.2, rgba(0, 80, 0, 0.9))],
        plain,
    );
    fill(
        sb,
        rgba(250, 250, 90, 1.0),
        &rect(140.5, 90.5, 172.0, 130.0),
        plain,
    );
    for _ in 0..2 {
        sb.pop_layer().expect("pop");
    }
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    svg_round_trip::pixel_scene(|sb| {
        sb.set_blend_space(space).expect("space");
        build(sb);
    })
}

fn render_with(scene: &Scene, params: &RenderParams<'_>) -> Result<Vec<u8>, RenderError> {
    let mut pixmap = Pixmap::new(params.width, params.height, PixelFormat::Rgba8Premul);
    CpuRenderer::new().render(scene, &mut pixmap.as_target(), params)?;
    Ok(pixmap.into_data())
}

fn render(scene: &Scene, base: Color) -> Vec<u8> {
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = base;
    render_with(scene, &params).expect("render")
}

fn at(data: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * WIDTH + x) * 4) as usize;
    data[i..i + 4].try_into().unwrap()
}

fn far(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()
}

fn font() -> Font {
    Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).expect("a font")
}

/// Text under a list of shadows, as CSS `text-shadow` draws it.
fn text(sb: &mut SceneBuilder<'_>, font: &Font) {
    let handle = FontRef::new(0);
    sb.add_font(handle, FontIdentity::new(font.fingerprint(), font.index()))
        .expect("font");
    let list = [
        shadow(2.0, 2.0, 0.5, rgba(220, 40, 60, 1.0)),
        shadow(0.0, 0.0, 6.0, rgba(30, 80, 220, 1.0)),
    ];
    cast(sb, 1.0, &list, Affine::IDENTITY);
    let glyphs: Vec<Glyph> = (0..5)
        .map(|i| Glyph::new(36 + i * 7, 4.0 + i as f32 * 36.0, 100.0))
        .collect();
    sb.draw_glyphs(
        handle,
        52.0,
        Affine::IDENTITY,
        &Paint::Solid(rgba(30, 30, 40, 1.0).into()),
        &glyphs,
        GlyphOptions::default(),
        None,
    )
    .expect("glyphs");
    sb.pop_layer().expect("pop");
}

// ----------------------------------------------------------------- goldens

/// Rendered over white, in both pipelines and in tiles.
fn golden(scene: &Scene, fonts: Option<&Vec<Font>>) -> Result<Image, String> {
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.fonts = fonts.map(|fonts| fonts as _);
    let format = PixelFormat::Rgba8Premul;
    let data = render_with(scene, &params).map_err(|e| e.to_string())?;
    // The content, each shadow under it, the content over them and the layer
    // over the page are each rounded to a byte: four halves of a code.
    let (off, at) = support::pipeline_difference(scene, &params, format, &data)?;
    if off > 2 {
        return Err(format!("the pipelines differ by {off} at pixel {at}"));
    }
    tiles::tiles_match(scene, &params, format)?;
    Image::from_rgba8(WIDTH, HEIGHT, data).map_err(|e| e.to_string())
}

#[test]
fn golden_corpus_matches() {
    macro_rules! goldens {
        ($suite:ident; $($name:literal)*) => {$(
            $suite.register(GoldenCase::new($name, |_| {
                golden(&scene(BlendSpace::Srgb, |sb| case(sb, $name)), None)
            }));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    goldens! { suite;
        "drop_soft" "drop_small" "drop_sharp" "drop_wide" "drop_chain"
        "drop_clipped" "drop_faded" "drop_from_outside" "drop_scaled"
    }
    assert_eq!(suite.len(), CASES.len());
    suite.register(GoldenCase::new("drop_soft_linear", |_| {
        golden(
            &scene(BlendSpace::LinearLight, |sb| case(sb, "drop_soft")),
            None,
        )
    }));
    suite.register(GoldenCase::new("drop_everything", |_| {
        let data = render(&scene(BlendSpace::Srgb, busy), Color::WHITE);
        Image::from_rgba8(WIDTH, HEIGHT, data).map_err(|e| e.to_string())
    }));
    suite.register(GoldenCase::new("drop_text", |_| {
        let fonts = vec![font()];
        golden(
            &scene(BlendSpace::Srgb, |sb| text(sb, &fonts[0])),
            Some(&fonts),
        )
    }));
    suite.run_or_panic();
}

#[test]
fn drop_shadows_match_chrome() {
    let mut failed = Vec::new();
    for name in CASES {
        let ours = render(&scene(BlendSpace::Srgb, |sb| case(sb, name)), Color::WHITE);
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
        let chrome = Image::read_png(format!("{dir}/{name}.png")).expect("the reference");
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        let (off, x, y) = (0..WIDTH * HEIGHT)
            .map(|i| (i % WIDTH, i / WIDTH))
            .map(|(x, y)| (far(at(&ours, x, y), chrome.pixel(x, y)), x, y))
            .max()
            .unwrap();
        // Chrome approximates a deviation under 2 by two box blurs: its
        // `drop_small` is up to 7 codes off the Gaussian, and this 2.
        if off > if name == "drop_small" { 7 } else { 3 } {
            let (a, b) = (at(&ours, x, y), chrome.pixel(x, y));
            failed.push(format!("{name}: {off} at ({x}, {y}): {a:?}, Chrome {b:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Written as a `<filter>` and drawn by resvg itself, whose blur is nearer
/// the Gaussian than the three boxes of Chrome and this renderer: they are
/// up to 6 codes of a black-on-white edge apart, more where two add up.
#[test]
fn drop_shadows_written_to_svg_are_drawn_the_same_by_resvg() {
    let mut failed = Vec::new();
    for name in CASES {
        let scene = scene(BlendSpace::Srgb, |sb| case(sb, name));
        let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &Default::default()).unwrap();
        svg_round_trip::check_document(&svg).expect("document");
        let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect("resvg");
        let ours = render(&scene, Color::WHITE);
        if let Ok(dir) = std::env::var("OTF_SHADOW_DUMP") {
            for (who, data) in [("ours", &ours), ("resvg", &theirs)] {
                Image::from_rgba8(WIDTH, HEIGHT, data.clone())
                    .unwrap()
                    .write_png(format!("{dir}/{name}.{who}.png"))
                    .unwrap();
            }
        }
        let off = (0..WIDTH * HEIGHT)
            .map(|i| (i % WIDTH, i / WIDTH))
            .map(|(x, y)| (far(at(&ours, x, y), at(&theirs, x, y)), x, y))
            .max()
            .unwrap();
        if off.0 > 8 {
            failed.push(format!("{name}: {off:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

// ------------------------------------------------------------- composition

/// A shadow stays inside the clips around its layer, their edges
/// antialiased once, and leaves the layer's own.
#[test]
fn a_shadow_leaves_its_own_clip_and_not_the_ones_around() {
    let image = render(
        &scene(BlendSpace::Srgb, |sb| {
            let around = rect(0.0, 0.0, 100.5, 160.0);
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&around))
                .unwrap();
            let own = rect(20.0, 20.0, 40.0, 40.0);
            let shadows = [shadow(60.0, 0.0, 0.0, black(1.0))];
            sb.push_layer_with_shadows(
                &LayerOptions::default(),
                &shadows,
                Affine::IDENTITY,
                Some(&own),
            )
            .unwrap();
            fill(
                sb,
                rgba(255, 0, 0, 1.0),
                &rect(0.0, 0.0, 200.0, 160.0),
                Affine::IDENTITY,
            );
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
        }),
        Color::TRANSPARENT,
    );
    assert_eq!(at(&image, 30, 30), [255, 0, 0, 255]);
    assert_eq!(at(&image, 45, 30), [0; 4]);
    assert_eq!(at(&image, 85, 30), [0, 0, 0, 255]);
    assert_eq!(at(&image, 99, 30), [0, 0, 0, 255]);
    assert_eq!(at(&image, 100, 30), [0; 4], "the shadow ends at 100");
    // Moved further, it is cut by the clip around: half a pixel of it.
    let cut = render(
        &scene(BlendSpace::Srgb, |sb| {
            let around = rect(0.0, 0.0, 90.5, 160.0);
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&around))
                .unwrap();
            cast(
                sb,
                1.0,
                &[shadow(60.0, 0.0, 0.0, black(1.0))],
                Affine::IDENTITY,
            );
            fill(
                sb,
                black(1.0),
                &rect(20.0, 20.0, 40.0, 40.0),
                Affine::IDENTITY,
            );
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
        }),
        Color::TRANSPARENT,
    );
    assert_eq!(at(&cut, 89, 30)[3], 255);
    assert!(at(&cut, 90, 30)[3].abs_diff(128) <= 1);
    assert_eq!(at(&cut, 91, 30)[3], 0);
}

/// The first of a list is on top; a shadow is cast by what a mask leaves.
#[test]
fn a_list_and_a_mask() {
    let image = render(
        &scene(BlendSpace::Srgb, |sb| {
            let list = [
                shadow(40.0, 0.0, 0.0, rgba(255, 0, 0, 1.0)),
                shadow(50.0, 0.0, 0.0, rgba(0, 0, 255, 1.0)),
            ];
            cast(sb, 1.0, &list, Affine::IDENTITY);
            fill(
                sb,
                black(1.0),
                &rect(10.0, 10.0, 40.0, 40.0),
                Affine::IDENTITY,
            );
            sb.push_mask(MaskKind::Alpha).unwrap();
            fill(
                sb,
                black(1.0),
                &rect(0.0, 0.0, 200.0, 25.0),
                Affine::IDENTITY,
            );
            fill(
                sb,
                black(0.5),
                &rect(0.0, 25.0, 200.0, 30.0),
                Affine::IDENTITY,
            );
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
        }),
        Color::TRANSPARENT,
    );
    assert_eq!(at(&image, 70, 15), [255, 0, 0, 255], "the first is on top");
    assert_eq!(at(&image, 85, 15), [0, 0, 255, 255]);
    assert!(at(&image, 85, 27)[3].abs_diff(128) <= 1, "half masked");
    assert_eq!(at(&image, 85, 35), [0; 4], "masked out");
}

/// Under a layer that casts, the shape a knockout group knocks out by is
/// the content and its shadows.
#[test]
fn a_shadow_knocks_out_by_its_density() {
    let image = render(
        &scene(BlendSpace::Srgb, |sb| {
            let knockout = LayerOptions {
                knockout: true,
                ..LayerOptions::default()
            };
            sb.push_layer_with(&knockout, Affine::IDENTITY, None)
                .unwrap();
            fill(
                sb,
                rgba(255, 0, 0, 1.0),
                &rect(0.0, 0.0, 200.0, 160.0),
                Affine::IDENTITY,
            );
            cast(
                sb,
                1.0,
                &[shadow(50.0, 0.0, 0.0, black(0.5))],
                Affine::IDENTITY,
            );
            fill(
                sb,
                rgba(0, 0, 255, 1.0),
                &rect(10.0, 10.0, 40.0, 40.0),
                Affine::IDENTITY,
            );
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
        }),
        Color::WHITE,
    );
    assert_eq!(at(&image, 20, 20), [0, 0, 255, 255]);
    assert!(
        far(at(&image, 70, 20), [127, 127, 127, 255]) <= 1,
        "on the page"
    );
    assert_eq!(at(&image, 120, 20), [255, 0, 0, 255]);
}

/// With no shadow, or one that shows nothing, the layer is as it was.
#[test]
fn a_shadow_that_shows_nothing_changes_nothing() {
    for space in SPACES {
        let draw = |shadows: &[DropShadow]| {
            render(
                &scene(space, |sb| {
                    cast(sb, 0.7, shadows, Affine::IDENTITY);
                    fill(
                        sb,
                        rgba(200, 60, 160, 0.8),
                        &star((90.3, 80.2), 60.0, 5),
                        Affine::IDENTITY,
                    );
                    sb.pop_layer().unwrap();
                }),
                Color::WHITE,
            )
        };
        let plain = draw(&[]);
        assert!(
            draw(&[shadow(0.0, 9000.0, 3.0, black(1.0))]) == plain,
            "far off"
        );
        assert!(draw(&[shadow(5.0, 5.0, 3.0, black(0.0))]) == plain, "clear");
        assert!(
            draw(&[shadow(1e300, 0.0, 3.0, black(1.0))]) == plain,
            "out of reach"
        );
        assert!(draw(&[shadow(4.0, 4.0, 3.0, black(1.0))]) != plain);
    }
}

#[test]
fn a_pattern_may_hold_shadows() {
    let build = |offset: f64| {
        scene(BlendSpace::Srgb, move |sb| {
            sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 20.0, 20.0)))
                .unwrap();
            cast(
                sb,
                1.0,
                &[shadow(offset, 8.0, 0.0, rgba(0, 0, 255, 1.0))],
                Affine::IDENTITY,
            );
            fill(sb, black(1.0), &rect(2.0, 2.0, 8.0, 8.0), Affine::IDENTITY);
            sb.pop_layer().unwrap();
            let paint = Paint::Pattern {
                pattern: sb.pop_pattern().unwrap(),
                transform: sb.intern_transform(Affine::IDENTITY).unwrap(),
                color: None,
            };
            let all = rect(0.0, 0.0, 200.0, 160.0);
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &all)
                .unwrap();
        })
    };
    let image = render(&build(8.0), Color::WHITE);
    for tile in 0..8 {
        assert_eq!(at(&image, tile * 20 + 5, 25), [0, 0, 0, 255]);
        assert_eq!(at(&image, tile * 20 + 13, 33), [0, 0, 255, 255]);
        assert_eq!(at(&image, tile * 20 + 13, 25), [255; 4]);
    }
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    assert!(matches!(
        render_with(&build(1e6), &params),
        Err(RenderError::LayerTooLarge { .. })
    ));
}

/// Refused whole, before a pixel is drawn, in any window.
#[test]
fn text_cast_from_too_far_away_is_an_error() {
    let fonts = vec![font()];
    let scene = scene(BlendSpace::Srgb, |sb| {
        sb.add_font(
            FontRef::new(0),
            FontIdentity::new(fonts[0].fingerprint(), fonts[0].index()),
        )
        .unwrap();
        cast(
            sb,
            1.0,
            &[shadow(1e6, 1e6, 0.0, black(1.0))],
            Affine::IDENTITY,
        );
        sb.draw_glyphs(
            FontRef::new(0),
            20.0,
            Affine::IDENTITY,
            &Paint::Solid(black(1.0).into()),
            &[Glyph::new(40, 0.0, 0.0)],
            GlyphOptions::default(),
            None,
        )
        .unwrap();
        sb.pop_layer().unwrap();
    });
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.fonts = Some(&fonts);
    for origin in [None, Some((0, 0)), Some((-50_000, 9))] {
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        let mut target = pixmap.as_target();
        target.row_mut(0).unwrap().fill(7);
        if let Some((x, y)) = origin {
            target = target.with_origin(x, y);
        }
        let result = CpuRenderer::new().render(&scene, &mut target, &params);
        assert!(
            matches!(result, Err(RenderError::LayerTooLarge { .. })),
            "{result:?}"
        );
        assert_eq!(pixmap.data()[0], 7, "nothing was drawn");
    }
}

#[test]
fn invalid_shadows_are_build_errors() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let nan = f64::NAN;
    for bad in [
        shadow(nan, 0.0, 1.0, black(1.0)),
        shadow(0.0, f64::INFINITY, 1.0, black(1.0)),
        shadow(0.0, 0.0, -0.1, black(1.0)),
        shadow(0.0, 0.0, nan, black(1.0)),
    ] {
        let good = shadow(1.0, 1.0, 1.0, black(1.0));
        assert_eq!(
            sb.push_layer_with_shadows(
                &LayerOptions::default(),
                &[good, bad],
                Affine::IDENTITY,
                None
            ),
            Err(EncodeError::InvalidShadow)
        );
    }
    assert_eq!(sb.scene().layers().len(), 0, "nothing was opened");
    sb.finish().unwrap();
}

// ------------------------------------------------------------ every surface

/// Tiles, threads, kernels and `Backdrop::Target`, in every pipeline and
/// format.
#[test]
fn shadowed_scenes_tile_onto_existing_pixels() {
    for space in SPACES {
        let scene = scene(space, busy);
        for (pipeline, format) in [
            (Pipeline::U8, PixelFormat::Rgba8Premul),
            (Pipeline::F32, PixelFormat::Bgra8Premul),
            (Pipeline::F32, PixelFormat::Rgba32FPremul),
        ] {
            let mut params = RenderParams::new(WIDTH, HEIGHT);
            params.backdrop = Backdrop::Target;
            params.pipeline = pipeline;
            let under = move |x: i32, y: i32| -> [u8; 16] {
                let v = (x * 7 + y * 13).rem_euclid(200) as u8;
                let mut out = [0; 16];
                if format.is_float() {
                    for (i, v) in [f32::from(v) / 255.0, 0.2, 0.4, 1.0f32].iter().enumerate() {
                        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
                    }
                } else {
                    out[..4].copy_from_slice(&[v, 60, v / 2, 255]);
                }
                out
            };
            tiles::tiles_match_onto(&scene, &params, format, Some(&under))
                .unwrap_or_else(|e| panic!("{space:?} {pipeline:?} {format:?}: {e}"));

            let pool = ScopedPool::new(4);
            let draw = |params: &RenderParams<'_>| {
                let mut renderer = CpuRenderer::new();
                let size = (WIDTH, HEIGHT);
                tiles::render_onto(
                    &mut renderer,
                    &scene,
                    params,
                    format,
                    None,
                    size,
                    Some(&under),
                )
                .unwrap()
            };
            let plain = draw(&params);
            params.simd = Simd::Scalar;
            assert!(draw(&params) == plain, "scalar");
            params.simd = Simd::detect();
            params.threads = Some(&pool);
            assert!(draw(&params) == plain, "threads");
        }
    }
}

/// Damage redraws exactly what the whole render has there, though what
/// casts the shadow is outside it.
#[test]
fn damage_redraws_a_shadow_from_outside_it() {
    let scene = scene(BlendSpace::Srgb, |sb| case(sb, "drop_soft"));
    let whole = render(&scene, Color::WHITE);
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.damage = Some(Rect::new(141.0, 80.0, 160.0, 130.0));
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .unwrap();
    let part = pixmap.into_data();
    for y in 80..130 {
        for x in 141..160 {
            assert_eq!(at(&part, x, y), at(&whole, x, y), "({x}, {y})");
        }
    }
}

#[test]
fn a_steady_state_shadowed_frame_allocates_nothing() {
    let scene = scene(BlendSpace::Srgb, busy);
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let params = RenderParams::new(WIDTH, HEIGHT);
    let mut renderer = CpuRenderer::new();
    let mut frame = || {
        measure(|| {
            renderer
                .render(&scene, &mut pixmap.as_target(), &params)
                .unwrap();
        })
        .1
        .acquisitions()
    };
    assert!(frame() > 0, "the counting allocator is not installed");
    frame();
    assert_eq!(frame(), 0);
}
