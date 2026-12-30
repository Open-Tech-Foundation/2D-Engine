//! Text render modes and text clips (D-106): against Ghostscript's `Tr` 0
//! to 7, against the same outlines drawn as paths, and through SVG.

mod support;
mod svg_round_trip;
mod usvg_scene;

use std::sync::LazyLock;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderError, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, ColorStop, Dash, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions,
    Join, LayerOptions, Paint, Scene, SceneBuilder, SceneUnit, StrokeStyle, TextRenderMode,
    TextRun, Tiling, TransformRef,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

use support::rect;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;
const HEBREW: FontRef = FontRef::new(0);
const COLOR: FontRef = FontRef::new(1);

/// The glyphs of `tests/ghostscript/text_modes.py`.
const GLYPHS: [Glyph; 2] = [Glyph::new(10, 8.0, 48.0), Glyph::new(13, 50.0, 48.0)];
const SIZE: f32 = 56.0;

fn font() -> &'static Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        [fonts::HEBREW, fonts::COLR]
            .map(|name| Font::from_bytes(fonts::bytes(name), 0).expect("font"))
            .into()
    })
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    for (font, handle) in font().iter().zip([HEBREW, COLOR]) {
        let identity = FontIdentity::new(font.fingerprint(), font.index());
        sb.add_font(handle, identity).expect("a font");
    }
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

fn params() -> RenderParams<'static> {
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.fonts = Some(font());
    params
}

fn render(scene: &Scene) -> Vec<u8> {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params())
        .expect("render");
    pixmap.into_data()
}

fn worst(a: &[u8], b: &[u8]) -> u8 {
    let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    off.max().expect("pixels")
}

static BLUE: LazyLock<Paint> = LazyLock::new(|| Paint::hex(0x182a60ff));
static RED: LazyLock<Paint> = LazyLock::new(|| Paint::hex(0xce442cff));
static LINE: LazyLock<StrokeStyle> = LazyLock::new(|| round(2.0));

fn round(width: f32) -> StrokeStyle {
    StrokeStyle {
        join: Join::Round,
        ..StrokeStyle::new(width)
    }
}

fn draw<'a>(
    sb: &mut SceneBuilder<'_>,
    mode: TextRenderMode,
    change: impl FnOnce(&mut TextRun<'a>),
) {
    let mut run = TextRun {
        mode,
        stroke: mode.strokes().then_some((&*LINE, &*RED)),
        ..TextRun::new(HEBREW, SIZE, &BLUE, &GLYPHS)
    };
    change(&mut run);
    sb.draw_text_run(&run).expect("a run");
}

fn stripes(sb: &mut SceneBuilder<'_>) {
    for y in (0..8).map(|i| f64::from(i) * 8.0) {
        let stripe = rect(0.0, y, 96.0, y + 4.0);
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0xe69628ff),
            &stripe,
        )
        .expect("fill");
    }
}

/// One page of `text_modes.py`.
fn page(sb: &mut SceneBuilder<'_>, mode: TextRenderMode) {
    draw(sb, mode, |_| {});
    if mode.clips() {
        sb.push_text_clip().expect("text");
        stripes(sb);
        sb.pop_layer().expect("open");
    } else {
        stripes(sb);
    }
}

// ------------------------------------------------------------------ goldens

/// Gradients, a dash, a pattern and a slant; and text clips inside a clip
/// and a fade, of two runs under different transforms.
fn paints(sb: &mut SceneBuilder<'_>) {
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(240, 190, 60, 255)),
            ColorStop::new(1.0, Color::from_srgb8(206, 68, 44, 160)),
        ])
        .expect("stops");
    let ramp = Paint::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(90.0, 0.0),
        stops,
        extend: Extend::Pad,
    };
    let style = round(3.0).with_dash(Dash::new(&[5.0, 5.0], 1.0));
    draw(sb, TextRenderMode::FillStroke, |run| {
        run.transform = Affine::scale(0.5).then(Affine::translate(Vec2::new(0.4, 5.3)));
        run.options.synthetic_skew = GlyphOptions::SYNTHETIC_SKEW;
        run.options.synthetic_bold = GlyphOptions::SYNTHETIC_BOLD;
        run.stroke = Some((&style, &ramp));
    });
    let window = PathBuilder::new()
        .circle(Point::new(48.0, 40.0), 30.0)
        .build();
    sb.push_layer(BlendMode::SrcOver, 0.8, Affine::IDENTITY, Some(&window))
        .expect("layer");
    draw(sb, TextRenderMode::Clip, |run| {
        run.transform = Affine::translate(Vec2::new(8.0, 10.0));
    });
    draw(sb, TextRenderMode::StrokeClip, |run| {
        run.transform = Affine::rotate(-0.3).then(Affine::translate(Vec2::new(0.0, 20.0)));
    });
    sb.push_text_clip().expect("text");
    let all = rect(0.0, 0.0, 96.0, 64.0);
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &ramp, &all)
        .expect("fill");
    sb.pop_layer().expect("open");
    sb.pop_layer().expect("open");
}

fn golden(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<Image, String> {
    let scene = scene(build);
    let format = PixelFormat::Rgba8Premul;
    let data = render(&scene);
    support::pipelines_agree(&scene, &params(), format, &data)?;
    support::tiles::tiles_match(&scene, &params(), format)?;
    Image::from_rgba8(WIDTH, HEIGHT, data).map_err(|e| e.to_string())
}

#[test]
fn golden_corpus_matches() {
    macro_rules! modes {
        ($suite:ident; $($name:literal $mode:ident)*) => {$(
            $suite.register(GoldenCase::new($name, |_| {
                golden(|sb| page(sb, TextRenderMode::$mode))
            }));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    modes!(suite;
        "text_mode_fill" Fill
        "text_mode_stroke" Stroke
        "text_mode_fill_stroke" FillStroke
        "text_mode_invisible" Invisible
        "text_mode_fill_clip" FillClip
        "text_mode_stroke_clip" StrokeClip
        "text_mode_fill_stroke_clip" FillStrokeClip
        "text_mode_clip" Clip
    );
    suite.register(GoldenCase::new("text_mode_paints", |_| golden(paints)));
    suite.run_or_panic();
}

/// Compares with another renderer. Pixels next to an edge depend on how each
/// antialiases it; all the others must agree, and the edges on average.
fn agrees(ours: &[u8], theirs: &[u8], name: &str) {
    let at = |of: &[u8], x: i32, y: i32| {
        let i = (y as usize * WIDTH as usize + x as usize) * 4;
        [of[i], of[i + 1], of[i + 2]]
    };
    let (width, height) = (WIDTH as i32, HEIGHT as i32);
    let (mut flat, mut sum) = (0, 0);
    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        let (a, b) = (at(ours, x, y), at(theirs, x, y));
        let off = worst(&a, &b);
        sum += u32::from(off);
        let mut near = (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y)));
        if near.all(|(x, y)| {
            !(0..width).contains(&x) || !(0..height).contains(&y) || at(ours, x, y) == a
        }) {
            flat += 1;
            assert!(off <= 1, "{name} ({x}, {y}): {a:?}, theirs {b:?}");
        }
    }
    assert!(flat > 1000, "{name}: {flat} pixels compared");
    let mean = f64::from(sum) / f64::from(WIDTH * HEIGHT);
    assert!(mean < 4.0, "{name}: {mean} codes apart on average");
}

#[test]
fn each_mode_draws_what_ghostscript_does() {
    for (number, mode) in TextRenderMode::ALL.into_iter().enumerate() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ghostscript");
        let theirs = Image::read_png(format!("{dir}/text_mode_{number}.png")).expect("reference");
        let theirs: Vec<u8> = (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .flat_map(|(x, y)| theirs.pixel(x, y))
            .collect();
        let ours = render(&scene(|sb| page(sb, mode)));
        agrees(&ours, &theirs, &format!("Ghostscript, Tr {number}"));
    }
}

// ----------------------------------------------------------- against paths

/// The glyphs stand on whole pixels, so the outlines drawn as paths are the
/// same picture.
#[test]
fn a_mode_draws_the_outlines_as_paths() {
    for mode in TextRenderMode::ALL {
        let text = scene(|sb| page(sb, mode));
        let paths = svg_round_trip::outlined(&text, font());
        // `outlined` leaves the scene's space behind.
        let (text, paths) = (linear(&text, mode), render(&paths));
        let off = worst(&text, &paths);
        assert!(off <= 3, "{mode:?} differs from paths by {off}");
    }
}

fn linear(_: &Scene, mode: TextRenderMode) -> Vec<u8> {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut sb = SceneBuilder::new(&mut scene);
    let font = &font()[0];
    sb.add_font(HEBREW, FontIdentity::new(font.fingerprint(), font.index()))
        .expect("a font");
    page(&mut sb, mode);
    sb.finish().expect("balanced");
    render(&scene)
}

#[test]
fn modes_and_clips_round_trip_through_svg() {
    let lent = svg_round_trip::Lent {
        fonts: Some(font()),
        ..Default::default()
    };
    for mode in TextRenderMode::ALL {
        let scene = scene(|sb| page(sb, mode));
        let result = svg_round_trip::round_trip(&scene, WIDTH, HEIGHT, &lent);
        assert!(result.is_ok(), "{mode:?}: {result:?}");
        // And as another viewer draws it.
        let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &lent).expect("svg");
        let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect("resvg");
        agrees(&render(&scene), &theirs, &format!("resvg, {mode:?}"));
    }
}

// ---------------------------------------------------------------- the rest

#[test]
fn invisible_text_changes_nothing_and_needs_no_font() {
    let with = scene(|sb| {
        stripes(sb);
        sb.push_layer(BlendMode::Multiply, 0.5, Affine::IDENTITY, None)
            .expect("layer");
        draw(sb, TextRenderMode::Invisible, |_| {});
        sb.pop_layer().expect("open");
    });
    let without = scene(stripes);
    assert_eq!(with.glyph_runs().len(), 1);
    assert!(render(&with) == render(&without));

    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut bare = params();
    bare.fonts = None;
    let mut renderer = CpuRenderer::new();
    renderer
        .render(&with, &mut pixmap.as_target(), &bare)
        .expect("no font is read");
    // One that clips is read.
    let clips = scene(|sb| draw(sb, TextRenderMode::Clip, |_| {}));
    assert_eq!(
        renderer
            .render(&clips, &mut pixmap.as_target(), &bare)
            .err(),
        Some(RenderError::MissingFont(HEBREW))
    );
}

/// What a run says of its letter spacing (D-121) is for a vector writer: the
/// positions decide the pixels, and the SVG writer writes those.
#[test]
fn letter_spacing_is_recorded_and_draws_nothing() {
    let spaced = |spacing| {
        scene(|sb| {
            draw(sb, TextRenderMode::FillStroke, |run| {
                run.letter_spacing = spacing;
            });
        })
    };
    let lent = svg_round_trip::Lent {
        fonts: Some(font()),
        ..Default::default()
    };
    let svg = |scene: &Scene| svg_round_trip::write(scene, WIDTH, HEIGHT, &lent).expect("svg");
    let (plain, plain_svg) = (render(&spaced(None)), svg(&spaced(None)));
    for spacing in [Some(0.0), Some(3.0), Some(-1.5)] {
        assert_eq!(render(&spaced(spacing)), plain, "{spacing:?}");
        assert_eq!(svg(&spaced(spacing)), plain_svg, "{spacing:?}");
    }
}

/// A clip to nothing (a space, or glyphs off the page) hides everything.
#[test]
fn a_clip_to_text_without_ink_hides_what_follows() {
    let far = [Glyph::new(10, -4000.0, 0.0)];
    let blank = scene(|sb| {
        draw(sb, TextRenderMode::Clip, |run| run.glyphs = &far);
        sb.push_text_clip().expect("text");
        stripes(sb);
        sb.pop_layer().expect("open");
    });
    assert!(render(&blank).iter().all(|&byte| byte == 255));
}

/// A colour glyph clips to what it paints.
#[test]
fn a_colour_glyph_clips_to_its_own_shape() {
    let id = font()[1].glyph_id('H').expect("covered").0;
    let shape = |color: bool| {
        scene(|sb| {
            let glyphs = [Glyph::new(id, 20.0, 50.0)];
            let ink = Paint::hex(0x000000ff);
            let mode = if color {
                TextRenderMode::Fill
            } else {
                TextRenderMode::Clip
            };
            let run = TextRun {
                mode,
                ..TextRun::new(COLOR, 50.0, &ink, &glyphs)
            };
            sb.draw_text_run(&run).expect("run");
            if !color {
                sb.push_text_clip().expect("text");
                let all = rect(0.0, 0.0, 96.0, 64.0);
                sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink, &all)
                    .expect("fill");
                sb.pop_layer().expect("open");
            }
        })
    };
    let (glyph, clipped) = (render(&shape(true)), render(&shape(false)));
    let (mut inked, mut hidden) = (0, 0);
    for (a, b) in glyph.chunks(4).zip(clipped.chunks(4)) {
        if b[0] < 255 {
            inked += 1;
        } else if a != [255; 4] {
            hidden += 1;
        }
    }
    assert!(inked > 100, "{inked} pixels show");
    assert_eq!(hidden, 0, "the glyph paints where the clip is closed");
}

/// In a knockout group a run is one element, stroke and fill together, and
/// one that draws nothing is none.
#[test]
fn a_stroked_run_is_one_element_of_a_knockout_group() {
    let group = |sb: &mut SceneBuilder<'_>, mode, under: bool| {
        let knockout = LayerOptions {
            knockout: true,
            ..LayerOptions::default()
        };
        sb.push_layer_with(&knockout, Affine::IDENTITY, None)
            .expect("layer");
        if under {
            stripes(sb);
        }
        let (fill, ink, style) = (Paint::hex(0x182a6080), Paint::hex(0xce442c80), round(4.0));
        draw(sb, mode, |run| {
            run.paint = &fill;
            run.stroke = mode.strokes().then_some((&style, &ink));
        });
        sb.pop_layer().expect("open");
    };
    let over = render(&scene(|sb| group(sb, TextRenderMode::FillStroke, true)));
    let alone = render(&scene(|sb| group(sb, TextRenderMode::FillStroke, false)));
    let solid = render(&scene(|sb| {
        draw(sb, TextRenderMode::FillStroke, |_| {});
    }));
    let mut inside = 0;
    for ((a, b), shape) in over.chunks(4).zip(alone.chunks(4)).zip(solid.chunks(4)) {
        if shape[..3] == [24, 42, 96] {
            inside += 1;
            assert!(worst(a, b) <= 1, "the stripes show through: {a:?} {b:?}");
        }
    }
    assert!(inside > 100);
    let unseen = render(&scene(|sb| group(sb, TextRenderMode::Invisible, true)));
    assert!(unseen == render(&scene(stripes)));
}

/// A pattern too large to draw is refused where a stroke uses it, and not
/// where the mode leaves it out.
#[test]
fn a_run_is_checked_for_the_paints_it_uses() {
    let with = |mode: TextRenderMode, on_stroke: bool| {
        scene(|sb| {
            sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 9000.0, 9000.0)))
                .expect("pattern");
            stripes(sb);
            let huge = Paint::Pattern {
                pattern: sb.pop_pattern().expect("open"),
                transform: TransformRef::NONE,
                color: None,
            };
            let (style, plain) = (round(2.0), Paint::hex(0x182a60ff));
            draw(sb, mode, |run| {
                run.paint = if on_stroke { &plain } else { &huge };
                let ink = if on_stroke { &huge } else { &plain };
                run.stroke = mode.strokes().then_some((&style, ink));
            });
        })
    };
    let render = |scene: &Scene| {
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(scene, &mut pixmap.as_target(), &params())
            .map(|_| ())
    };
    let refused = |result| matches!(result, Err(RenderError::PatternTooLarge { .. }));
    assert!(refused(render(&with(TextRenderMode::Stroke, true))));
    assert!(refused(render(&with(TextRenderMode::Fill, false))));
    assert_eq!(render(&with(TextRenderMode::Stroke, false)), Ok(()));
    assert_eq!(render(&with(TextRenderMode::Invisible, false)), Ok(()));
}

/// Cached or not, the bytes are the same (I-6), and a steady frame
/// allocates nothing (I-9).
#[test]
fn caches_change_nothing_and_a_steady_frame_allocates_nothing() {
    let scene = scene(paints);
    let mut renderer = CpuRenderer::new();
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut bypass = params();
    bypass.bypass_caches = true;
    renderer
        .render(&scene, &mut pixmap.as_target(), &bypass)
        .expect("render");
    let uncached = pixmap.data().to_vec();
    for _ in 0..3 {
        renderer
            .render(&scene, &mut pixmap.as_target(), &params())
            .expect("render");
        assert!(pixmap.data() == uncached);
    }
    let params = params();
    let cost = measure(|| {
        renderer
            .render(&scene, &mut pixmap.as_target(), &params)
            .expect("render")
    })
    .1;
    assert_eq!(cost.acquisitions(), 0, "{cost:?}");
}
