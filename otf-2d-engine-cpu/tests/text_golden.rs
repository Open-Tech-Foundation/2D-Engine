//! T4.6: `draw_glyphs` end to end, as golden images.
//!
//! Sixteen text cases, each recorded at 1×, 2× and 3× device scale: the
//! scene is built in 1× units and drawn under `Affine::scale(s)` onto an
//! `s`-times larger target, as a HiDPI front-end would. Every case is also
//! rendered with the caches bypassed (I-6) and through the f32 pipeline
//! (T3.8), by the golden harness and `support::pipelines_agree`.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::{Font, Variations};
use otf_2d_engine_cpu::{CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    ColorStop, Extend, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder,
};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

/// Noto Sans, variable in `wght` and `wdth`: TrueType quadratics.
const SANS: FontRef = FontRef::new(0);
/// A CFF (Type 2 charstring) subset: cubics.
const CFF: FontRef = FontRef::new(1);
/// Cantarell, CFF2 and variable in `wght`: a full Latin set.
const CANTARELL: FontRef = FontRef::new(2);

fn registry() -> Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            [fonts::TRUETYPE_VARIABLE, fonts::CFF, fonts::CFF2_VARIABLE]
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

fn solid(r: u8, g: u8, b: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(r, g, b, 255).into())
}

fn ink() -> Paint {
    solid(0x1b, 0x22, 0x33)
}

/// `text` laid out from `(x, y)` with the font's default advances; the test
/// fonts are subsets, and characters they lack are left out.
fn line(fonts: &[Font], font: FontRef, text: &str, x: f32, y: f32, size: f32) -> Vec<Glyph> {
    let font = &fonts[font.get().unwrap()];
    let instance = font.instance(size, &Variations::new()).unwrap();
    let mut pen = x;
    text.chars()
        .filter_map(|ch| font.glyph_id(ch))
        .map(|id| {
            let glyph = Glyph {
                id: id.0,
                x: pen,
                y,
            };
            pen += instance.advance(id).unwrap_or(size * 0.5);
            glyph
        })
        .collect()
}

/// Draws one run under the device scale `s` and a 1× `local` transform.
#[allow(clippy::too_many_arguments)]
fn draw(
    sb: &mut SceneBuilder<'_>,
    s: f64,
    font: FontRef,
    size: f32,
    local: Affine,
    paint: &Paint,
    run: &[Glyph],
    options: GlyphOptions,
) {
    sb.draw_glyphs(
        font,
        size,
        local.then(Affine::scale(s)),
        paint,
        run,
        options,
        None,
    )
    .unwrap();
}

fn plain() -> GlyphOptions {
    GlyphOptions::default()
}

fn at(x: f64, y: f64) -> Affine {
    Affine::translate(Vec2::new(x, y))
}

// The cases, in 1× units. Each states what it exercises.

/// Sizes from 7 to 26 px: unhinted small text up to display sizes.
fn size_ramp(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let mut y = 0.0;
    for size in [7.0, 9.0, 11.0, 13.0, 16.0, 20.0, 26.0] {
        y += size * 1.1;
        let run = line(f, SANS, "Hamburgefonts", 6.0, y, size);
        draw(sb, s, SANS, size, Affine::IDENTITY, &ink(), &run, plain());
    }
}

/// A paragraph of body text in a full Latin font, the common case.
fn paragraph(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let text = [
        "The quick brown fox jumps over",
        "the lazy dog. Sphinx of black",
        "quartz, judge my vow! 0123456789",
        "(a+b)*c = {x; y} @ #5 & 10% ~ $7",
    ];
    for (i, words) in text.iter().enumerate() {
        let run = line(f, CANTARELL, words, 8.0, 24.0 + 22.0 * i as f32, 12.0);
        draw(
            sb,
            s,
            CANTARELL,
            12.0,
            Affine::IDENTITY,
            &ink(),
            &run,
            plain(),
        );
    }
}

/// The same word in the three outline formats: quadratic TrueType, CFF and
/// CFF2 cubics.
fn outline_formats(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    // The CFF subset holds only '1', 'A' and 'a'.
    let words = [
        (SANS, "Hamburg Aa1"),
        (CFF, "Aa1 aA1 Aa"),
        (CANTARELL, "Hamburg Aa1"),
    ];
    for (i, (font, word)) in words.into_iter().enumerate() {
        let y = 34.0 + 34.0 * i as f32;
        let run = line(f, font, word, 8.0, y, 26.0);
        draw(sb, s, font, 26.0, Affine::IDENTITY, &ink(), &run, plain());
    }
}

/// One glyph at each quarter-pixel phase, and between phases.
fn subpixel_phases(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let id = f[0].glyph_id('n').unwrap().0;
    for row in 0..3 {
        let mut run = Vec::new();
        for i in 0..16 {
            let phase = [0.0, 0.25, 0.5, 0.75][i % 4] + [0.0, 0.1, 0.4][row];
            run.push(Glyph {
                id,
                x: 6.0 + 11.0 * i as f32 + phase,
                y: 24.0 + 22.0 * row as f32,
            });
        }
        draw(sb, s, SANS, 15.0, Affine::IDENTITY, &ink(), &run, plain());
    }
}

/// Weight and width axes of a TrueType variable font.
fn truetype_variations(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let coords: [&[f32]; 5] = [&[100.0], &[400.0], &[900.0], &[400.0, 62.5], &[900.0, 62.5]];
    for (i, coords) in coords.iter().enumerate() {
        let options = GlyphOptions {
            variations: sb.intern_variations(coords).unwrap(),
            ..plain()
        };
        let run = line(f, SANS, "Hamburgefonts", 8.0, 22.0 + 22.0 * i as f32, 18.0);
        draw(sb, s, SANS, 18.0, Affine::IDENTITY, &ink(), &run, options);
    }
}

/// The weight axis of a CFF2 variable font, where blends live in charstrings.
fn cff2_variations(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    for (i, weight) in [100.0_f32, 400.0, 800.0].into_iter().enumerate() {
        let options = GlyphOptions {
            variations: sb.intern_variations(&[weight]).unwrap(),
            ..plain()
        };
        let run = line(
            f,
            CANTARELL,
            "Variable weight",
            8.0,
            32.0 + 32.0 * i as f32,
            24.0,
        );
        draw(
            sb,
            s,
            CANTARELL,
            24.0,
            Affine::IDENTITY,
            &ink(),
            &run,
            options,
        );
    }
}

/// Rotation through the quadrants, about the run's own origin.
fn rotated(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let run = line(f, CANTARELL, "rotate", 0.0, 0.0, 16.0);
    for (i, turn) in [0.0, 0.3, 1.0, 1.6, std::f64::consts::PI, 4.4]
        .into_iter()
        .enumerate()
    {
        let colour = [solid(0x1b, 0x22, 0x33), solid(0xb3, 0x2d, 0x2e)][i % 2];
        let place = Affine::rotate(turn).then(at(100.0, 70.0));
        draw(sb, s, CANTARELL, 16.0, place, &colour, &run, plain());
    }
}

/// Non-uniform scale and shear from the transform, not synthesis.
fn stretched_and_sheared(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let run = line(f, CANTARELL, "Stretch", 0.0, 0.0, 20.0);
    let places = [
        Affine::scale_non_uniform(1.8, 1.0).then(at(8.0, 30.0)),
        Affine::scale_non_uniform(0.7, 1.6).then(at(8.0, 72.0)),
        Affine::skew(-0.4, 0.0).then(at(110.0, 72.0)),
        Affine::skew(0.0, 0.2).then(at(110.0, 104.0)),
    ];
    for place in places {
        draw(sb, s, CANTARELL, 20.0, place, &ink(), &run, plain());
    }
}

/// Synthetic bold and slant (T4.5), alone and together.
fn synthetic_styles(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let styles = [
        (0.0, 0.0),
        (0.0, 0.25),
        (0.02, 0.0),
        (0.05, 0.0),
        (0.03, 0.2),
    ];
    for (i, (bold, skew)) in styles.into_iter().enumerate() {
        let options = GlyphOptions {
            synthetic_bold: bold,
            synthetic_skew: skew,
            ..plain()
        };
        let run = line(f, SANS, "Hamburgefonts", 8.0, 22.0 + 22.0 * i as f32, 18.0);
        draw(sb, s, SANS, 18.0, Affine::IDENTITY, &ink(), &run, options);
    }
}

/// Text painted with linear and radial gradients spanning the run.
fn gradient_text(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(220, 60, 40, 255)),
            ColorStop::new(0.5, Color::from_srgb8(240, 180, 30, 255)),
            ColorStop::new(1.0, Color::from_srgb8(30, 60, 190, 255)),
        ])
        .unwrap();
    let linear = Paint::LinearGradient {
        start: Point::new(8.0, 0.0),
        end: Point::new(190.0, 0.0),
        stops,
        extend: Extend::Pad,
    };
    let radial = Paint::RadialGradient {
        center: Point::new(100.0, 84.0),
        radius: 90.0,
        focal: None,
        stops,
        extend: Extend::Reflect,
    };
    let run = line(f, CANTARELL, "Gradient", 8.0, 46.0, 40.0);
    draw(
        sb,
        s,
        CANTARELL,
        40.0,
        Affine::IDENTITY,
        &linear,
        &run,
        plain(),
    );
    let run = line(f, CANTARELL, "Radial ink", 8.0, 100.0, 40.0);
    draw(
        sb,
        s,
        CANTARELL,
        40.0,
        Affine::IDENTITY,
        &radial,
        &run,
        plain(),
    );
}

/// Text cut by a circular clip and an antialiased rectangle clip.
fn clipped_text(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let mut circle = PathBuilder::new();
    circle.circle(Point::new(60.0, 60.0), 46.0);
    let circle = circle.build();
    sb.push_layer(BlendMode::SrcOver, 1.0, Affine::scale(s), Some(&circle))
        .unwrap();
    for row in 0..6 {
        let run = line(
            f,
            CANTARELL,
            "clip clip clip",
            0.0,
            22.0 + 18.0 * row as f32,
            16.0,
        );
        draw(
            sb,
            s,
            CANTARELL,
            16.0,
            Affine::IDENTITY,
            &ink(),
            &run,
            plain(),
        );
    }
    sb.pop_layer().unwrap();
    let mut rect = PathBuilder::new();
    rect.rect(Rect::new(120.3, 20.5, 190.6, 99.4));
    let rect = rect.build();
    sb.push_layer(BlendMode::SrcOver, 1.0, Affine::scale(s), Some(&rect))
        .unwrap();
    let run = line(f, SANS, "Hamburgefonts", 104.0, 70.0, 34.0);
    draw(
        sb,
        s,
        SANS,
        34.0,
        Affine::IDENTITY,
        &solid(0xb3, 0x2d, 0x2e),
        &run,
        plain(),
    );
    sb.pop_layer().unwrap();
}

/// Overlapping translucent text: group opacity versus per-run alpha.
fn translucent_text(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let red = Paint::Solid(Color::from_srgb8(200, 40, 40, 128).into());
    let blue = Paint::Solid(Color::from_srgb8(30, 60, 200, 128).into());
    // Per-run alpha: the overlap shows both.
    let run = line(f, CANTARELL, "Overlap", 8.0, 44.0, 36.0);
    draw(
        sb,
        s,
        CANTARELL,
        36.0,
        Affine::IDENTITY,
        &red,
        &run,
        plain(),
    );
    let run = line(f, CANTARELL, "Overlap", 14.0, 50.0, 36.0);
    draw(
        sb,
        s,
        CANTARELL,
        36.0,
        Affine::IDENTITY,
        &blue,
        &run,
        plain(),
    );
    // A half-opacity group of opaque runs: the overlap does not darken.
    sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
        .unwrap();
    let run = line(f, CANTARELL, "Overlap", 8.0, 100.0, 36.0);
    draw(
        sb,
        s,
        CANTARELL,
        36.0,
        Affine::IDENTITY,
        &solid(200, 40, 40),
        &run,
        plain(),
    );
    let run = line(f, CANTARELL, "Overlap", 14.0, 106.0, 36.0);
    draw(
        sb,
        s,
        CANTARELL,
        36.0,
        Affine::IDENTITY,
        &solid(30, 60, 200),
        &run,
        plain(),
    );
    sb.pop_layer().unwrap();
}

/// Light text on a dark ground, where gamma shows most.
fn light_on_dark(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let mut ground = PathBuilder::new();
    ground.rect(Rect::new(0.0, 0.0, 200.0, 120.0));
    sb.fill(
        otf_2d_engine_scene::FillRule::NonZero,
        Affine::scale(s),
        &solid(0x16, 0x1a, 0x24),
        &ground.build(),
    )
    .unwrap();
    let colours = [
        solid(255, 255, 255),
        solid(255, 210, 90),
        solid(120, 220, 255),
    ];
    for (i, size) in [9.0_f32, 12.0, 16.0, 24.0].into_iter().enumerate() {
        let y = 22.0 + [0.0, 18.0, 40.0, 72.0][i];
        let run = line(f, CANTARELL, "Light on dark 123", 8.0, y, size);
        draw(
            sb,
            s,
            CANTARELL,
            size,
            Affine::IDENTITY,
            &colours[i % 3],
            &run,
            plain(),
        );
    }
}

/// Glyphs too large for the atlas (above 128 device px), only partly on
/// the target, beside a small one that is cached.
fn large_glyphs(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    let run = line(f, CANTARELL, "Ag", -20.0, 150.0, 170.0);
    draw(
        sb,
        s,
        CANTARELL,
        170.0,
        Affine::IDENTITY,
        &solid(0x2a, 0x55, 0x9c),
        &run,
        plain(),
    );
    let run = line(f, CANTARELL, "small", 150.0, 20.0, 12.0);
    draw(
        sb,
        s,
        CANTARELL,
        12.0,
        Affine::IDENTITY,
        &ink(),
        &run,
        plain(),
    );
}

/// A run whose glyphs reach past every edge of the target.
fn off_the_edges(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    for (x, y) in [(-14.0, 18.0), (150.0, 60.0), (60.0, 6.0), (70.0, 132.0)] {
        let run = line(f, CANTARELL, "Edges", x, y, 30.0);
        draw(
            sb,
            s,
            CANTARELL,
            30.0,
            Affine::IDENTITY,
            &ink(),
            &run,
            plain(),
        );
    }
}

/// Many short runs of the same few glyphs in many colours: one cached
/// bitmap each, painted again and again.
fn repeated_glyphs(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    for row in 0..8 {
        for col in 0..6 {
            let colour = solid(
                (40 + 25 * col) as u8,
                (60 + 20 * row) as u8,
                (180 - 15 * col) as u8,
            );
            let run = line(
                f,
                SANS,
                "abe",
                6.0 + 32.0 * col as f32,
                16.0 + 14.0 * row as f32,
                12.0,
            );
            draw(sb, s, SANS, 12.0, Affine::IDENTITY, &colour, &run, plain());
        }
    }
}

/// Fractional baselines: each line half a pixel or less off the grid, which
/// D-93 snaps to whole pixels.
fn fractional_baselines(sb: &mut SceneBuilder<'_>, f: &[Font], s: f64) {
    for (i, dy) in [0.0_f32, 0.2, 0.49, 0.51, 0.8].into_iter().enumerate() {
        let run = line(
            f,
            CANTARELL,
            "Baseline at y + fraction",
            8.0,
            20.0 + 22.0 * i as f32 + dy,
            15.0,
        );
        draw(
            sb,
            s,
            CANTARELL,
            15.0,
            Affine::IDENTITY,
            &ink(),
            &run,
            plain(),
        );
    }
}

/// Builds, renders and checks one case at device scale `s`.
fn render_case(
    build: fn(&mut SceneBuilder<'_>, &[Font], f64),
    s: u32,
    bypass: bool,
) -> Result<Image, String> {
    let fonts = registry();
    let (width, height) = (200 * s, 120 * s);
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        add_fonts(&mut sb);
        build(&mut sb, &fonts, f64::from(s));
        sb.finish().map_err(|e| format!("unbalanced scene: {e}"))?;
    }
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = support::background();
    params.fonts = Some(&fonts);
    params.bypass_caches = bypass;
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .map_err(|e| format!("render failed: {e}"))?;
    if stats.pipeline != Pipeline::U8 {
        return Err(format!("Auto chose {:?} for an sRGB scene", stats.pipeline));
    }
    if stats.glyphs_skipped != 0 {
        return Err(format!("{} glyphs skipped", stats.glyphs_skipped));
    }
    if stats.glyphs_cached + stats.glyphs_rasterized == 0 {
        return Err("no glyph drawn".into());
    }
    params.bypass_caches = false;
    support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())?;
    // The windows are checked once; bypassing the caches is not about them.
    if !bypass {
        support::tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)?;
    }
    Image::from_rgba8(width, height, pixmap.into_data()).map_err(|e| format!("{e}"))
}

/// Registers `case` at 1×, 2× and 3×.
macro_rules! scaled {
    ($suite:ident, $case:ident) => {{
        mod $case {
            use super::*;
            pub fn x1(bypass: bool) -> Result<Image, String> {
                render_case(super::$case, 1, bypass)
            }
            pub fn x2(bypass: bool) -> Result<Image, String> {
                render_case(super::$case, 2, bypass)
            }
            pub fn x3(bypass: bool) -> Result<Image, String> {
                render_case(super::$case, 3, bypass)
            }
        }
        $suite.register(GoldenCase::new(
            concat!("text_", stringify!($case), "_1x"),
            $case::x1,
        ));
        $suite.register(GoldenCase::new(
            concat!("text_", stringify!($case), "_2x"),
            $case::x2,
        ));
        $suite.register(GoldenCase::new(
            concat!("text_", stringify!($case), "_3x"),
            $case::x3,
        ));
    }};
}

#[test]
fn text_goldens_at_three_scales() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    scaled!(suite, size_ramp);
    scaled!(suite, paragraph);
    scaled!(suite, outline_formats);
    scaled!(suite, subpixel_phases);
    scaled!(suite, truetype_variations);
    scaled!(suite, cff2_variations);
    scaled!(suite, rotated);
    scaled!(suite, stretched_and_sheared);
    scaled!(suite, synthetic_styles);
    scaled!(suite, gradient_text);
    scaled!(suite, clipped_text);
    scaled!(suite, translucent_text);
    scaled!(suite, light_on_dark);
    scaled!(suite, large_glyphs);
    scaled!(suite, off_the_edges);
    scaled!(suite, repeated_glyphs);
    scaled!(suite, fractional_baselines);
    assert!(
        suite.len() >= 45,
        "T4.6 asks for at least 15 cases at three scales"
    );
    suite.run_or_panic();
}

/// Draws one text case at a scale, with the fonts it names.
type Draw = fn(&mut SceneBuilder<'_>, &[Font], f64);

/// The text cases, for the SVG round trip.
const CASES: [(&str, Draw); 17] = [
    ("size_ramp", size_ramp),
    ("paragraph", paragraph),
    ("outline_formats", outline_formats),
    ("subpixel_phases", subpixel_phases),
    ("truetype_variations", truetype_variations),
    ("cff2_variations", cff2_variations),
    ("rotated", rotated),
    ("stretched_and_sheared", stretched_and_sheared),
    ("synthetic_styles", synthetic_styles),
    ("gradient_text", gradient_text),
    ("clipped_text", clipped_text),
    ("translucent_text", translucent_text),
    ("light_on_dark", light_on_dark),
    ("large_glyphs", large_glyphs),
    ("off_the_edges", off_the_edges),
    ("repeated_glyphs", repeated_glyphs),
    ("fractional_baselines", fractional_baselines),
];

/// Every text golden at every scale, written to SVG as outlines and
/// rendered back, matches the scene within the parity tolerance
/// (`svg_round_trip`).
///
/// The reference is the scene with each glyph run drawn as its exact
/// outlines ([`svg_round_trip::outlined`]), not the glyph path's render:
/// that path snaps a glyph's position and shape to its cache grid (D-93),
/// which moves small text by up to half a pixel and by 30 to 180 codes
/// against the exact outlines. The SVG keeps the outlines exact, so the
/// snapping, not the SVG, is what the golden render adds.
#[test]
fn the_text_goldens_survive_svg() {
    let fonts = registry();
    let lent = svg_round_trip::Lent {
        fonts: Some(&fonts),
        ..Default::default()
    };
    for (name, build) in CASES {
        for s in 1..=3u32 {
            let scene = svg_round_trip::pixel_scene(|sb| {
                add_fonts(sb);
                build(sb, &fonts, f64::from(s));
            });
            let reference = svg_round_trip::outlined(&scene, &fonts);
            let lent = svg_round_trip::Lent {
                reference: Some(&reference),
                ..lent.clone()
            };
            match svg_round_trip::round_trip(&scene, 200 * s, 120 * s, &lent) {
                Ok(worst) => eprintln!("{name} {s}x: within {worst}"),
                Err(e) => panic!("{name} {s}x: {e}"),
            }
        }
    }
}
