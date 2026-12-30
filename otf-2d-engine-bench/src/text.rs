//! Text benchmarks and the text corpus (T4.3).
//!
//! A 1080p page of text: a heading, a body of 16 px lines and a few coloured
//! labels, laid out with the font's own advances as a shaper would place
//! them, at fractional positions. Measured warm — every glyph from the
//! cache, the case UI text lives in — and with the caches bypassed, which is
//! the price of rasterizing every glyph.

use std::hint::black_box;

use criterion::Criterion;
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::otf_fonts_core::{Font, Variations};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Vec2};
use otf_2d_engine_scene::{
    DropShadow, FontIdentity, FontRef, Glyph, GlyphOptions, LayerOptions, Paint, Scene,
    SceneBuilder,
};
use otf_2d_engine_testing::fonts;

use crate::Registry;

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;

/// The corpus font: the variable TrueType test font.
pub fn font() -> Font {
    Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).expect("test font")
}

const WORDS: &[&str] = &[
    "Hamburgefonts",
    "gene",
    "bus",
    "tuba",
    "fragments",
    "Sofa",
    "Megabus",
    "nog",
    "stab",
    "frame",
    "Bonus",
    "tango",
    "rest",
    "fun",
    "neat",
    "gust",
    "manger",
    "bone",
    "Stage",
];

/// One line of words from `start` in the word list, at `size`, from `x`.
fn line(font: &Font, start: usize, words: usize, size: f32, x: f32, y: f32) -> Vec<Glyph> {
    let instance = font.instance(size, &Variations::new()).expect("instance");
    let space = font.glyph_id(' ');
    let mut pen = x;
    let mut glyphs = Vec::new();
    for w in 0..words {
        for ch in WORDS[(start + w) % WORDS.len()].chars() {
            // The test font is a subset: letters it lacks are left out.
            let Some(id) = font.glyph_id(ch) else {
                continue;
            };
            glyphs.push(Glyph {
                id: id.0,
                x: pen,
                y,
            });
            pen += instance.advance(id).unwrap_or(size * 0.5);
        }
        if let Some(space) = space {
            pen += instance.advance(space).unwrap_or(size * 0.25);
        }
    }
    glyphs
}

/// The page.
pub fn page(font: &Font) -> Scene {
    let ink = Paint::Solid(Color::from_srgb8(0x1c, 0x22, 0x30, 0xff).into());
    let accents = [
        Paint::Solid(Color::from_srgb8(0xc0, 0x30, 0x20, 0xff).into()),
        Paint::Solid(Color::from_srgb8(0x20, 0x80, 0x40, 0xff).into()),
        Paint::Solid(Color::from_srgb8(0x30, 0x40, 0xc0, 0xff).into()),
    ];
    let options = GlyphOptions::default;
    let face = FontRef::new(0);
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.add_font(face, FontIdentity::new(font.fingerprint(), font.index()))
            .expect("a font");
        let heading = line(font, 0, 4, 40.0, 48.0, 64.0);
        sb.draw_glyphs(
            face,
            40.0,
            Affine::IDENTITY,
            &ink,
            &heading,
            options(),
            None,
        )
        .expect("heading");
        // Two columns of body text.
        for column in 0..2 {
            let x = 48.0 + column as f32 * 930.0;
            for row in 0..44 {
                let y = 110.0 + row as f32 * 21.5;
                let glyphs = line(font, row * 3 + column, 9, 16.0, x + 0.3 * row as f32, y);
                sb.draw_glyphs(face, 16.0, Affine::IDENTITY, &ink, &glyphs, options(), None)
                    .expect("body");
            }
        }
        // Coloured labels, the same few words over and over.
        for (i, paint) in accents.iter().cycle().take(24).enumerate() {
            let at = Affine::translate(Vec2::new(
                60.0 + (i % 8) as f64 * 230.0,
                1040.0 - (i / 8) as f64 * 0.0,
            ));
            let glyphs = line(font, i % 5, 1, 13.0, 0.0, 0.0);
            sb.draw_glyphs(face, 13.0, at, paint, &glyphs, options(), None)
                .expect("label");
        }
        sb.finish().expect("balanced");
    }
    scene
}

/// Ten short labels, each its own layer with a text shadow, on a 1200 × 630
/// picture (D-125): a layer costs what it shows, not the picture.
fn labels(font: &Font) -> Scene {
    let ink = Paint::Solid(Color::from_srgb8(0x1c, 0x22, 0x30, 0xff).into());
    let shadow = DropShadow {
        offset: Vec2::new(0.0, 1.0),
        sigma: 1.5,
        ..DropShadow::new(Color::from_srgb8(0, 0, 0, 128))
    };
    let face = FontRef::new(0);
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.add_font(face, FontIdentity::new(font.fingerprint(), font.index()))
            .expect("a font");
        for i in 0..10u8 {
            let at = Affine::translate(Vec2::new(
                60.0 + f64::from(i % 5) * 220.0,
                160.0 + f64::from(i / 5) * 300.0,
            ));
            sb.push_layer_with_shadows(&LayerOptions::default(), &[shadow], at, None)
                .expect("layer");
            let glyphs = line(font, i.into(), 1, 16.0, 0.0, 0.0);
            sb.draw_glyphs(face, 16.0, at, &ink, &glyphs, GlyphOptions::default(), None)
                .expect("label");
            sb.pop_layer().expect("layer");
        }
        sb.finish().expect("balanced");
    }
    scene
}

/// Registers the group.
pub fn register(criterion: &mut Criterion, registry: &mut Registry) {
    let fonts = [font()];
    let (page, labels) = (page(&fonts[0]), labels(&fonts[0]));
    let mut group = criterion.benchmark_group("text");
    for (name, scene, (width, height), bypass) in [
        ("page_1080p", &page, (WIDTH, HEIGHT), false),
        ("page_uncached_1080p", &page, (WIDTH, HEIGHT), true),
        ("shadowed_labels_1200x630", &labels, (1200, 630), false),
    ] {
        let mut renderer = CpuRenderer::new();
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(width, height);
        params.base_color = Color::from_srgb8(255, 255, 255, 255);
        params.fonts = Some(&fonts);
        params.bypass_caches = bypass;
        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                let mut target = pixmap.as_target();
                let stats = renderer
                    .render(black_box(scene), &mut target, &params)
                    .expect("render");
                black_box(stats.draws_resolved)
            });
        });
        registry.record("text", name);
    }
    group.finish();
}
