//! Tiling patterns (D-105): against Ghostscript, against the same tiles
//! drawn one by one, and through SVG.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{
    CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderError, RenderParams, Simd, ThreadPool,
};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, ColorStop, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint,
    PatternRef, Scene, SceneBuilder, SceneUnit, StrokeStyle, Tiling, TransformRef,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, render_case, star};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

fn color(r: u8, g: u8, b: u8) -> Color {
    Color::from_srgb8(r, g, b, 255)
}

fn fill(sb: &mut SceneBuilder<'_>, paint: &Paint, path: &Path) {
    sb.fill(FillRule::NonZero, Affine::IDENTITY, paint, path)
        .expect("fill");
}

fn solid(sb: &mut SceneBuilder<'_>, c: Color, path: &Path) {
    fill(sb, &Paint::Solid(c.into()), path);
}

/// `content` as a pattern under `transform`, in `ink` when uncoloured.
fn pattern<'a>(
    sb: &mut SceneBuilder<'a>,
    tiling: Tiling,
    transform: Affine,
    ink: Option<Color>,
    content: impl FnOnce(&mut SceneBuilder<'a>),
) -> Paint {
    sb.push_pattern(&tiling).expect("a pattern");
    content(sb);
    Paint::Pattern {
        pattern: sb.pop_pattern().expect("balanced"),
        transform: sb.intern_transform(transform).expect("transform"),
        color: ink.map(Into::into),
    }
}

/// The tile of `tests/ghostscript/patterns.py`.
fn bricks(sb: &mut SceneBuilder<'_>) {
    solid(sb, color(230, 150, 40), &rect(0.0, 0.0, 8.0, 6.0));
    solid(sb, color(24, 42, 96), &rect(6.0, 4.0, 14.0, 10.0));
}

fn stepped(x_step: f64, y_step: f64) -> Tiling {
    Tiling {
        x_step,
        y_step,
        ..Tiling::new(Rect::new(0.0, 0.0, 16.0, 12.0))
    }
}

fn colored(sb: &mut SceneBuilder<'_>, x_step: f64, y_step: f64, matrix: [f64; 6]) {
    let paint = pattern(
        sb,
        stepped(x_step, y_step),
        Affine::new(matrix),
        None,
        bricks,
    );
    fill(sb, &paint, &rect(4.0, 4.0, 92.0, 60.0));
}

/// The pages of `patterns.py`.
fn ghostscript_page(sb: &mut SceneBuilder<'_>, name: &str) {
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    match name {
        "pattern_colored" => colored(sb, 16.0, 12.0, [1.0, 0.0, 0.0, 1.0, 5.0, 3.0]),
        "pattern_spaced" => colored(sb, 20.0, 15.0, [2.0, 0.0, 0.0, 2.0, 7.0, 1.0]),
        "pattern_turned" => colored(sb, 16.0, 12.0, [0.0, 1.0, -1.0, 0.0, 40.0, 9.0]),
        "pattern_uncolored" => {
            let tiling = Tiling {
                uncolored: true,
                ..stepped(18.0, 13.0)
            };
            let place = Affine::translate(Vec2::new(5.0, 3.0));
            let red = pattern(sb, tiling, place, Some(color(206, 68, 44)), bricks);
            fill(sb, &red, &rect(4.0, 4.0, 50.0, 60.0));
            // One stencil, another colour.
            let green = match red {
                Paint::Pattern {
                    pattern, transform, ..
                } => Paint::Pattern {
                    pattern,
                    transform,
                    color: Some(color(24, 142, 96).into()),
                },
                _ => unreachable!(),
            };
            fill(sb, &green, &rect(50.0, 4.0, 92.0, 60.0));
        }
        other => panic!("{other}"),
    }
}

const GHOSTSCRIPT: [&str; 4] = [
    "pattern_colored",
    "pattern_spaced",
    "pattern_turned",
    "pattern_uncolored",
];

/// Curves, a gradient and translucency, slanted and off the pixel grid.
fn slanted(sb: &mut SceneBuilder<'_>) {
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, color(240, 190, 60)),
            ColorStop::new(1.0, Color::from_srgb8(206, 68, 44, 120)),
        ])
        .expect("stops");
    let ramp = Paint::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(0.0, 14.0),
        stops,
        extend: Extend::Pad,
    };
    let place = Affine::scale(1.3)
        .then(Affine::rotate(0.35))
        .then(Affine::translate(Vec2::new(10.4, 7.7)));
    let tiling = Tiling::new(Rect::new(0.0, 0.0, 15.0, 14.0));
    let paint = pattern(sb, tiling, place, None, |sb| {
        fill(sb, &ramp, &star((7.5, 7.0), 6.5, 5));
    });
    solid(sb, color(226, 232, 240), &rect(0.0, 0.0, 96.0, 64.0));
    fill(sb, &paint, &star((48.0, 32.0), 46.0, 7));
}

/// A pattern of a pattern, stroked; and tiles overlapping their neighbours.
fn nested(sb: &mut SceneBuilder<'_>) {
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    let checks = pattern(
        sb,
        Tiling::new(Rect::new(0.0, 0.0, 4.0, 4.0)),
        Affine::IDENTITY,
        None,
        |sb| {
            solid(sb, color(206, 68, 44), &rect(0.0, 0.0, 2.0, 2.0));
            solid(sb, color(24, 42, 96), &rect(2.0, 2.0, 4.0, 4.0));
        },
    );
    let outer = Tiling {
        x_step: 18.0,
        y_step: 16.0,
        ..Tiling::new(Rect::new(0.0, 0.0, 30.0, 16.0))
    };
    let paint = pattern(
        sb,
        outer,
        Affine::translate(Vec2::new(3.0, 2.0)),
        None,
        |sb| {
            solid(
                sb,
                Color::from_srgb8(240, 190, 60, 255),
                &PathBuilder::new()
                    .circle(Point::new(15.0, 8.0), 7.5)
                    .build(),
            );
            fill(
                sb,
                &checks,
                &PathBuilder::new()
                    .circle(Point::new(22.0, 8.0), 6.0)
                    .build(),
            );
        },
    );
    let wave = PathBuilder::new()
        .move_to(Point::new(14.0, 46.0))
        .curve_to(
            Point::new(34.0, -20.0),
            Point::new(60.0, 90.0),
            Point::new(82.0, 16.0),
        )
        .build();
    sb.stroke(&StrokeStyle::new(24.0), Affine::IDENTITY, &paint, &wave)
        .expect("stroke");
}

/// The bricks of [`bricks`], from the corner of a tile box at `(x, y)`.
fn bricks_at(sb: &mut SceneBuilder<'_>, x: f64, y: f64) {
    solid(sb, color(230, 150, 40), &rect(x, y, x + 8.0, y + 6.0));
    solid(
        sb,
        color(24, 42, 96),
        &rect(x + 6.0, y + 4.0, x + 14.0, y + 10.0),
    );
}

/// A 16×12 tile box with its corner at `(x, y)`.
fn boxed(x: f64, y: f64, x_step: f64, y_step: f64) -> Tiling {
    Tiling {
        x_step,
        y_step,
        ..Tiling::new(Rect::new(x, y, x + 16.0, y + 12.0))
    }
}

/// Patterns whose tile box does not start at the origin (D-114), a panel
/// each: past it, before it with gaps, overlapping, on fractions of a pixel,
/// under a transform, and one pattern in another.
fn origins(sb: &mut SceneBuilder<'_>) {
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    let plain = |sb: &mut SceneBuilder<'_>, tiling: Tiling, place: Affine| {
        pattern(sb, tiling, place, None, |sb| {
            bricks_at(sb, tiling.rect.x0, tiling.rect.y0);
        })
    };
    let still = Affine::IDENTITY;
    let twice = Affine::scale(2.0).then(Affine::translate(Vec2::new(3.0, 1.0)));
    let inner = plain(sb, boxed(-3.0, 2.0, 16.0, 12.0), still);
    let nested = Tiling::new(Rect::new(-9.0, 5.0, 11.0, 21.0));
    let paints = [
        plain(sb, boxed(5.0, 3.0, 16.0, 12.0), still),
        plain(sb, boxed(-7.0, -10.0, 20.0, 15.0), still),
        plain(sb, boxed(9.0, -5.0, 11.0, 12.0), still),
        plain(sb, boxed(2.5, -1.25, 16.0, 12.0), still),
        plain(sb, boxed(-4.0, 6.0, 16.0, 12.0), twice),
        pattern(sb, nested, still, None, |sb| {
            fill(sb, &inner, &rect(-7.0, 7.0, 10.0, 19.0));
        }),
    ];
    for (i, paint) in paints.iter().enumerate() {
        let (x, y) = ((i % 3) as f64 * 32.0, (i / 3) as f64 * 32.0);
        fill(sb, paint, &rect(x + 1.0, y + 1.0, x + 31.0, y + 31.0));
    }
}

// ------------------------------------------------------------------ goldens

/// `render_case` also checks the `f32` pipeline and every tiling of each.
#[test]
fn golden_corpus_matches() {
    macro_rules! ghostscript {
        ($suite:ident; $($index:literal)*) => {$(
            $suite.register(GoldenCase::new(GHOSTSCRIPT[$index], |_| {
                render_case(WIDTH, HEIGHT, |sb| ghostscript_page(sb, GHOSTSCRIPT[$index]))
            }));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    ghostscript!(suite; 0 1 2 3);
    suite.register(GoldenCase::new("pattern_slanted", |_| {
        // Mixed from an 8-bit cell, a translucent pixel rounds once more
        // than `render_case` allows the `u8` pipeline.
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        let scene = scene(slanted);
        let params = RenderParams::new(WIDTH, HEIGHT);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .map_err(|e| e.to_string())?;
        let format = PixelFormat::Rgba8Premul;
        let (worst, at) = support::pipeline_difference(&scene, &params, format, pixmap.data())?;
        if worst > 2 {
            return Err(format!("f32 differs by {worst} codes at pixel {at}"));
        }
        support::tiles::tiles_match(&scene, &params, format)?;
        Image::from_rgba8(WIDTH, HEIGHT, pixmap.into_data()).map_err(|e| e.to_string())
    }));
    suite.register(GoldenCase::new("pattern_nested_stroke", |_| {
        render_case(WIDTH, HEIGHT, nested)
    }));
    suite.register(GoldenCase::new("pattern_origins", |_| {
        render_case(WIDTH, HEIGHT, origins)
    }));
    assert_eq!(suite.len(), 7);
    suite.run_or_panic();
}

/// Every edge is on a whole pixel, so nothing may differ at all beyond
/// Ghostscript's truncation of a colour.
#[test]
fn placed_and_coloured_as_ghostscript_does() {
    for name in GHOSTSCRIPT {
        let ours = render_case(WIDTH, HEIGHT, |sb| ghostscript_page(sb, name)).expect(name);
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ghostscript");
        let theirs = Image::read_png(format!("{dir}/{name}.png")).expect("the reference");
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (ours.pixel(x, y), theirs.pixel(x, y));
                let off = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                assert!(off <= 1, "{name} ({x}, {y}): {a:?}, Ghostscript {b:?}");
            }
        }
    }
}

type Page<'a> = (&'a str, &'a dyn Fn(&mut SceneBuilder<'_>));

/// Written as `<pattern>` and read back into this engine; and, for the
/// upright pages on whole pixels, drawn by resvg.
#[test]
fn patterns_round_trip_through_svg() {
    let pages: [Page<'_>; 7] = [
        ("colored", &|sb| ghostscript_page(sb, GHOSTSCRIPT[0])),
        ("spaced", &|sb| ghostscript_page(sb, GHOSTSCRIPT[1])),
        ("turned", &|sb| ghostscript_page(sb, GHOSTSCRIPT[2])),
        ("uncolored", &|sb| ghostscript_page(sb, GHOSTSCRIPT[3])),
        ("slanted", &slanted),
        ("nested", &nested),
        ("origins", &origins),
    ];
    let mut failed = Vec::new();
    for (name, page) in pages {
        let scene = svg_round_trip::pixel_scene(|sb| page(sb));
        let lent = svg_round_trip::Lent::default();
        if let Err(error) = svg_round_trip::round_trip(&scene, WIDTH, HEIGHT, &lent) {
            let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &lent);
            failed.push(format!("{name}: {error}\n{}", svg.unwrap_or_default()));
        }
        // resvg filters a turned cell even where it lands on whole pixels;
        // Ghostscript holds that page.
        if ["colored", "spaced", "uncolored"].contains(&name) {
            let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &lent).expect(name);
            let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect(name);
            let ours = render(&scene);
            let worst = ours.iter().zip(&theirs).map(|(a, b)| a.abs_diff(*b)).max();
            if worst > Some(1) {
                failed.push(format!("{name}: resvg differs by {worst:?}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Chrome drawing the SVG the writer makes of `pattern_origins`
/// (`tests/chrome/patterns.py`) shows what this engine draws, to a code: tiles
/// on fractions of a pixel round theirs their own way.
#[test]
fn chrome_puts_a_written_pattern_where_the_scene_has_it() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
    let scene = svg_round_trip::pixel_scene(origins);
    let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &Default::default()).expect("written");
    let path = format!("{dir}/pattern_origins.svg");
    if std::env::var_os("OTF_BLESS").is_some() {
        std::fs::write(&path, &svg).expect("write");
    }
    let drawn = std::fs::read_to_string(&path).expect("the SVG Chrome drew");
    assert_eq!(svg, drawn, "bless it, then run tests/chrome/patterns.py");

    let ours = Image::from_rgba8(WIDTH, HEIGHT, render(&scene)).expect("image");
    let theirs = Image::read_png(format!("{dir}/pattern_origins.png")).expect("the reference");
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (a, b) = (ours.pixel(x, y), theirs.pixel(x, y));
            let off = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
            assert!(off <= 1, "({x}, {y}): {a:?}, Chrome {b:?}");
        }
    }
}

/// Wherever its tile box starts, a pattern comes back from SVG in place:
/// read into this engine for every origin, and drawn by resvg for those on
/// whole pixels. Moving the box and its content one way and the pattern the
/// other is no change at all, in the scene or in the SVG.
#[test]
fn a_tile_box_may_start_anywhere_in_svg() {
    let steps = [(16.0, 12.0), (20.0, 15.0), (11.0, 12.0)];
    let mut failed = Vec::new();
    for (x, y) in [
        (0.0, 0.0),
        (5.0, 3.0),
        (-7.0, -10.0),
        (40.0, -300.0),
        (0.0, 9.0),
        (0.5, 0.25),
        (-3.75, 6.125),
        (-0.3, -1000.7),
    ] {
        for (x_step, y_step) in steps {
            let tiling = boxed(x, y, x_step, y_step);
            let at = |place: Affine| {
                svg_round_trip::pixel_scene(|sb| {
                    sb.set_blend_space(BlendSpace::Srgb).expect("space");
                    let paint = pattern(sb, tiling, place, None, |sb| bricks_at(sb, x, y));
                    fill(sb, &paint, &rect(4.0, 4.0, 92.0, 60.0));
                })
            };
            let name = format!("({x}, {y}) every {x_step}×{y_step}");
            let lent = svg_round_trip::Lent::default();
            let scene = at(Affine::IDENTITY);
            if let Err(error) = svg_round_trip::round_trip(&scene, WIDTH, HEIGHT, &lent) {
                failed.push(format!("{name}: {error}"));
            }
            let mut drawn = vec![("in place", scene)];
            if (x, y) != (0.0, 0.0) {
                drawn.push(("moved back", at(Affine::translate(Vec2::new(-x, -y)))));
            }
            for (what, scene) in drawn {
                let whole = x.fract() == 0.0 && y.fract() == 0.0;
                if what == "in place" && !whole {
                    continue;
                }
                let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &lent).expect("written");
                let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect("resvg");
                let ours = render(&scene);
                let worst = ours.iter().zip(&theirs).map(|(a, b)| a.abs_diff(*b)).max();
                if worst > Some(1) {
                    failed.push(format!("{name}, {what}: resvg differs by {worst:?}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

// --------------------------------------------------------- tiles by hand

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut sb = SceneBuilder::new(&mut scene);
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

fn font() -> &'static Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).expect("font")]
    })
}

fn render_with(
    scene: &Scene,
    format: PixelFormat,
    change: impl FnOnce(&mut RenderParams<'_>),
) -> Result<Vec<u8>, RenderError> {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, format);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.fonts = Some(font());
    change(&mut params);
    CpuRenderer::new().render(scene, &mut pixmap.as_target(), &params)?;
    Ok(pixmap.into_data())
}

fn render(scene: &Scene) -> Vec<u8> {
    render_with(scene, PixelFormat::Rgba8Premul, |_| {}).expect("render")
}

/// Shapes with curved edges, a fade and text.
fn leaves(sb: &mut SceneBuilder<'_>) {
    solid(sb, color(24, 142, 96), &star((9.0, 8.0), 9.0, 5));
    sb.push_layer(BlendMode::Multiply, 0.6, Affine::IDENTITY, None)
        .expect("layer");
    solid(
        sb,
        color(230, 150, 40),
        &PathBuilder::new()
            .circle(Point::new(13.0, 10.0), 6.5)
            .build(),
    );
    sb.pop_layer().expect("layer");
    let font = &font()[0];
    sb.add_font(
        FontRef::new(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )
    .expect("font");
    sb.draw_glyphs(
        FontRef::new(0),
        12.0,
        Affine::IDENTITY,
        &Paint::hex(0x182a60ff),
        &[Glyph::new(40, 2.0, 12.0)],
        GlyphOptions::default(),
        None,
    )
    .expect("glyphs");
}

/// When steps are whole pixels a pattern is its tiles, each cut to its box
/// and drawn right after the one to its left, rows downwards: overlapping,
/// meeting and with gaps.
#[test]
fn a_pattern_is_its_tiles_drawn_one_by_one() {
    let area = rect(3.0, 2.0, 90.0, 61.0);
    for (x_step, y_step) in [(20.0, 18.0), (13.0, 18.0), (7.0, 5.0), (26.0, 23.0)] {
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            let tiling = Tiling {
                x_step,
                y_step,
                ..Tiling::new(Rect::new(1.0, -1.0, 21.0, 17.0))
            };
            let tiled = scene(|sb| {
                sb.set_blend_space(space).unwrap();
                let place = Affine::translate(Vec2::new(4.0, 6.0));
                let paint = pattern(sb, tiling, place, None, leaves);
                fill(sb, &paint, &area);
            });
            // The tiles in a group of their own, as a cell is drawn on
            // nothing; its members moved by whole pixels.
            let by_hand = scene(|sb| {
                sb.set_blend_space(space).unwrap();
                sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&area))
                    .unwrap();
                sb.push_layer_with(
                    &otf_2d_engine_scene::LayerOptions {
                        isolated: true,
                        ..Default::default()
                    },
                    Affine::IDENTITY,
                    None,
                )
                .unwrap();
                for row in -12..14 {
                    for column in -12..16 {
                        let at = Vec2::new(4.0 + column as f64 * x_step, 6.0 + row as f64 * y_step);
                        let boxed = rect(1.0, -1.0, 21.0, 17.0);
                        sb.push_layer(BlendMode::SrcOver, 1.0, Affine::translate(at), Some(&boxed))
                            .unwrap();
                        leaves_at(sb, at);
                        sb.pop_layer().unwrap();
                    }
                }
                sb.pop_layer().unwrap();
                sb.pop_layer().unwrap();
            });
            let (a, b) = (render(&tiled), render(&by_hand));
            let worst = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(
                worst <= Some(2),
                "steps {x_step}×{y_step} in {space:?}: {worst:?}"
            );
        }
    }
}

/// `leaves` moved by `at`.
fn leaves_at(sb: &mut SceneBuilder<'_>, at: Vec2) {
    let mut one = Scene::new();
    let mut inner = SceneBuilder::new(&mut one);
    leaves(&mut inner);
    inner.finish().unwrap();
    use otf_2d_engine_scene::{DrawItem, ResolveParams, Resolver};
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(-1e4, -1e4, 1e4, 1e4)).without_culling();
    let resolved = resolver.resolve(&one, &params);
    let font = &font()[0];
    sb.add_font(
        FontRef::new(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )
    .unwrap();
    for item in resolved.items() {
        match item {
            DrawItem::Fill { path, paint, .. } => sb
                .fill(
                    FillRule::NonZero,
                    Affine::translate(at),
                    &paint,
                    &path.to_path(),
                )
                .unwrap(),
            DrawItem::Glyphs { run, paint, .. } => sb
                .draw_glyphs(
                    run.font(),
                    run.size(),
                    Affine::translate(at),
                    &paint,
                    &run.glyphs().collect::<Vec<_>>(),
                    GlyphOptions::default(),
                    None,
                )
                .unwrap(),
            DrawItem::BeginLayer { blend, alpha, .. } => {
                sb.push_layer(blend, alpha, Affine::IDENTITY, None).unwrap()
            }
            DrawItem::EndLayer { .. } => sb.pop_layer().unwrap(),
            other => panic!("{other:?}"),
        }
    }
}

/// A print colour reaches a stencil through the same conversion as a fill.
#[test]
fn a_stencil_takes_a_print_colour() {
    use otf_2d_engine_color::Cmyk;
    let ink = Cmyk::new(0.1, 0.8, 0.6, 0.05).with_alpha(0.5);
    let area = rect(8.0, 8.0, 88.0, 56.0);
    let tiled = scene(|sb| {
        let tiling = Tiling {
            uncolored: true,
            ..Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0))
        };
        sb.push_pattern(&tiling).unwrap();
        // Its own colour does not matter.
        solid(sb, color(9, 200, 90), &rect(0.0, 0.0, 8.0, 8.0));
        let paint = Paint::Pattern {
            pattern: sb.pop_pattern().unwrap(),
            transform: TransformRef::NONE,
            color: Some(ink.into()),
        };
        fill(sb, &paint, &area);
    });
    let plain = scene(|sb| fill(sb, &Paint::solid(ink), &area));
    let (tiled, plain) = (render(&tiled), render(&plain));
    assert_ne!(plain[(32 * WIDTH as usize + 48) * 4 + 1], 255);
    assert!(tiled == plain);
}

/// Text painted with a pattern shows it, like any shape.
#[test]
fn glyphs_are_painted_with_a_pattern() {
    let red = color(206, 68, 44);
    let page = |tiled: bool| {
        scene(|sb| {
            let paint = if tiled {
                pattern(
                    sb,
                    Tiling::new(Rect::new(0.0, 0.0, 5.0, 5.0)),
                    Affine::IDENTITY,
                    None,
                    |sb| solid(sb, red, &rect(0.0, 0.0, 5.0, 5.0)),
                )
            } else {
                Paint::Solid(red.into())
            };
            let font = &font()[0];
            let identity = FontIdentity::new(font.fingerprint(), font.index());
            sb.add_font(FontRef::new(0), identity).unwrap();
            let glyphs = [Glyph::new(40, 6.0, 50.0), Glyph::new(52, 46.0, 50.0)];
            sb.draw_glyphs(
                FontRef::new(0),
                48.0,
                Affine::IDENTITY,
                &paint,
                &glyphs,
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        })
    };
    let (tiled, plain) = (render(&page(true)), render(&page(false)));
    assert!(plain.iter().any(|&byte| byte < 200), "the text shows");
    assert!(tiled == plain);
}

/// Colours outside sRGB survive a cell of the float pipeline.
#[test]
fn a_float_cell_keeps_extended_colours() {
    let wide = Color::from_rgba_f32_in(
        0.0,
        1.0,
        0.0,
        1.0,
        otf_2d_engine_color::ColorSpace::DisplayP3,
    );
    let page = |tiled: bool| {
        scene(|sb| {
            let area = rect(0.0, 0.0, 96.0, 64.0);
            if tiled {
                let tiling = Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0));
                let paint = pattern(sb, tiling, Affine::IDENTITY, None, |sb| {
                    solid(sb, wide, &rect(0.0, 0.0, 8.0, 8.0));
                });
                fill(sb, &paint, &area);
            } else {
                solid(sb, wide, &area);
            }
        })
    };
    let render = |scene: &Scene| render_with(scene, PixelFormat::Rgba32FPremul, |_| {}).unwrap();
    let (tiled, plain) = (render(&page(true)), render(&page(false)));
    let red = f32::from_ne_bytes(plain[..4].try_into().unwrap());
    assert!(red < -0.1, "outside sRGB: {red}");
    assert!(tiled == plain);
}

// ------------------------------------------------------------ the limits

#[test]
fn a_cell_past_the_memory_limit_is_an_error() {
    let huge = |sb: &mut SceneBuilder<'_>, scale: f64, x: f64| {
        let tiling = Tiling::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        let paint = pattern(sb, tiling, Affine::scale(scale), None, bricks);
        fill(sb, &paint, &rect(x, 0.0, x + 9.0, 9.0));
    };
    let render = |scene: &Scene, format| render_with(scene, format, |_| {}).map(|_| ());
    let too_large = |pattern, side| {
        Err(RenderError::PatternTooLarge {
            pattern: PatternRef::new(pattern),
            width: side,
            height: side,
        })
    };
    let fits = scene(|sb| huge(sb, 40.0, 0.0));
    assert_eq!(render(&fits, PixelFormat::Rgba8Premul), Ok(()));
    // Four times the bytes a pixel.
    assert_eq!(
        render(&fits, PixelFormat::Rgba32FPremul),
        too_large(0, 4000)
    );
    let over = scene(|sb| huge(sb, 41.0, 0.0));
    assert_eq!(render(&over, PixelFormat::Rgba8Premul), too_large(0, 4100));
    // Whether it is on the surface does not matter.
    let hidden = scene(|sb| huge(sb, 41.0, 5000.0));
    assert_eq!(
        render(&hidden, PixelFormat::Rgba8Premul),
        too_large(0, 4100)
    );
    // Inside another pattern, whose own cell is small.
    let nested = scene(|sb| {
        let tiling = Tiling::new(Rect::new(0.0, 0.0, 9.0, 9.0));
        let paint = pattern(sb, tiling, Affine::IDENTITY, None, |sb| huge(sb, 41.0, 0.0));
        fill(sb, &paint, &rect(0.0, 0.0, 90.0, 60.0));
    });
    assert_eq!(
        render(&nested, PixelFormat::Rgba8Premul),
        too_large(1, 4100)
    );
    // The transform to the device counts: the same scene, zoomed.
    let zoomed = render_with(&fits, PixelFormat::Rgba8Premul, |params| {
        params.transform = Affine::scale(2.0);
    });
    assert_eq!(zoomed.map(|_| ()), too_large(0, 8000));
}

/// A pattern flattened by its transform paints nothing, like a gradient.
#[test]
fn a_flattened_pattern_paints_nothing() {
    let flat = scene(|sb| {
        let tiling = Tiling::new(Rect::new(0.0, 0.0, 16.0, 12.0));
        let paint = pattern(
            sb,
            tiling,
            Affine::scale_non_uniform(1.0, 0.0),
            None,
            bricks,
        );
        fill(sb, &paint, &rect(0.0, 0.0, 90.0, 60.0));
    });
    assert!(render(&flat).iter().all(|&byte| byte == 255));
}

// --------------------------------------------------------- the invariants

fn busy() -> Scene {
    scene(|sb| {
        nested(sb);
        let tiling = Tiling::new(Rect::new(0.0, 0.0, 21.5, 18.25));
        let paint = pattern(sb, tiling, Affine::rotate(0.4), None, leaves);
        fill(sb, &paint, &star((40.0, 30.0), 30.0, 5));
        sb.push_layer(BlendMode::Screen, 0.7, Affine::IDENTITY, None)
            .unwrap();
        fill(sb, &paint, &star((60.0, 30.0), 30.0, 6));
        sb.pop_layer().unwrap();
    })
}

#[test]
fn kernels_threads_and_formats_agree() {
    let scene = busy();
    let pool = ScopedPool::new(4);
    for (pipeline, format) in [
        (Pipeline::Auto, PixelFormat::Rgba8Premul),
        (Pipeline::Auto, PixelFormat::Bgra8Premul),
        (Pipeline::F32, PixelFormat::Rgba8Premul),
        (Pipeline::Auto, PixelFormat::Rgba32FPremul),
    ] {
        let render = |simd: Simd, threads: Option<&dyn ThreadPool>, bypass: bool| {
            let mut pixmap = Pixmap::new(WIDTH, HEIGHT, format);
            let mut params = RenderParams::new(WIDTH, HEIGHT);
            params.pipeline = pipeline;
            params.simd = simd;
            params.threads = threads;
            params.bypass_caches = bypass;
            params.fonts = Some(font());
            CpuRenderer::new()
                .render(&scene, &mut pixmap.as_target(), &params)
                .unwrap();
            pixmap.into_data()
        };
        let reference = render(Simd::Scalar, None, true);
        assert!(
            reference == render(Simd::detect(), None, false),
            "{format:?}"
        );
        assert!(
            reference == render(Simd::detect(), Some(&pool), false),
            "{format:?} threaded"
        );
    }
}

/// One renderer, two scenes whose patterns share a handle and a cell size.
#[test]
fn a_cell_is_not_kept_for_another_scene() {
    let page = |c: Color| {
        scene(|sb| {
            let tiling = Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0));
            let paint = pattern(sb, tiling, Affine::IDENTITY, None, |sb| {
                let checks = pattern(sb, tiling, Affine::IDENTITY, None, |sb| {
                    solid(sb, c, &rect(0.0, 0.0, 8.0, 8.0));
                });
                fill(sb, &checks, &rect(0.0, 0.0, 8.0, 8.0));
            });
            fill(sb, &paint, &rect(0.0, 0.0, 96.0, 64.0));
        })
    };
    let mut renderer = CpuRenderer::new();
    for c in [color(255, 0, 0), color(0, 0, 255)] {
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        renderer
            .render(
                &page(c),
                &mut pixmap.as_target(),
                &RenderParams::new(WIDTH, HEIGHT),
            )
            .unwrap();
        assert_eq!(pixmap.data()[..4], c.to_srgb8());
    }
}

#[test]
fn a_steady_state_frame_of_patterns_allocates_nothing() {
    let scene = busy();
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.fonts = Some(font());
    let mut renderer = CpuRenderer::new();
    let mut frame = || {
        measure(|| {
            renderer
                .render(&scene, &mut pixmap.as_target(), &params)
                .unwrap()
        })
        .1
        .acquisitions()
    };
    assert!(frame() > 0, "the counting allocator is not installed");
    assert_eq!(frame(), 0);
}

/// The identity needs no handle.
#[test]
fn no_transform_is_the_identity() {
    let page = |interned: bool| {
        scene(|sb| {
            let paint = pattern(sb, stepped(16.0, 12.0), Affine::IDENTITY, None, bricks);
            let Paint::Pattern { pattern, color, .. } = paint else {
                unreachable!()
            };
            let paint = if interned {
                paint
            } else {
                Paint::Pattern {
                    pattern,
                    transform: TransformRef::NONE,
                    color,
                }
            };
            fill(sb, &paint, &rect(0.0, 0.0, 96.0, 64.0));
        })
    };
    assert!(render(&page(true)) == render(&page(false)));
}
