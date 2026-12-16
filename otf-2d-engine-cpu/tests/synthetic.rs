//! T4.5: variable fonts and synthetic styles (D-94).
//!
//! Synthetic slant is the outline sheared; synthetic bold widens every stem
//! by its value in em, half on each side. Both are part of the glyph cache
//! key, zero means none, and bypassing the cache changes no byte.

use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::otf_fonts_core::{Font, Variations};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder};
use otf_2d_engine_raster::GlyphOutlines;
use otf_2d_engine_scene::{
    FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, VariationsRef,
};
use otf_2d_engine_testing::fonts;

const SANS: FontRef = FontRef::new(0);

/// One registry for the whole test binary: the cache recognises a face by
/// its font, so every render must lend the same one.
fn registry() -> Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).unwrap()])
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

fn black() -> Paint {
    Paint::Solid(Color::from_srgb8(0, 0, 0, 255).into())
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    add_fonts(&mut sb);
    build(&mut sb);
    sb.finish().unwrap();
    scene
}

/// A word laid out with the font's default advances.
fn word(fonts: &[Font], text: &str, x: f32, y: f32, size: f32) -> Vec<Glyph> {
    let font = &fonts[0];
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

/// Renders over transparent, so alpha is the coverage.
fn render(renderer: &mut CpuRenderer, scene: &Scene, w: u32, h: u32, bypass: bool) -> Vec<u8> {
    let fonts = registry();
    let mut pixmap = Pixmap::new(w, h, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(w, h);
    params.fonts = Some(&fonts);
    params.bypass_caches = bypass;
    renderer
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    pixmap.into_data()
}

fn difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

fn run(run: &[Glyph], size: f32, options: GlyphOptions) -> impl FnOnce(&mut SceneBuilder<'_>) + '_ {
    move |sb| {
        sb.draw_glyphs(SANS, size, Affine::IDENTITY, &black(), run, options, None)
            .unwrap();
    }
}

fn options(bold: f32, skew: f32) -> GlyphOptions {
    GlyphOptions {
        synthetic_bold: bold,
        synthetic_skew: skew,
        ..GlyphOptions::default()
    }
}

/// The run as filled paths, each glyph sheared by `skew` and placed as D-93
/// places it, at the variation `coords`.
fn as_paths(fonts: &[Font], glyphs: &[Glyph], size: f32, skew: f64, coords: &[f32]) -> Scene {
    let outlines = GlyphOutlines::new(&fonts[0], coords).unwrap();
    let upem = f64::from(outlines.units_per_em());
    let size = f64::from(size);
    let snap = |v: f64| (v * 4.0).round() / 4.0 / upem;
    let linear = [snap(size), 0.0, snap(skew * size), snap(-size)];
    let mut path = PathBuilder::new();
    for glyph in glyphs {
        let x = (f64::from(glyph.x) * 4.0).round() / 4.0;
        let y = f64::from(glyph.y).round();
        let t = Affine::new([linear[0], linear[1], linear[2], linear[3], x, y]);
        outlines.outline(glyph.id, t, &mut path).unwrap();
    }
    let path = path.build();
    scene(|sb| {
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &black(), &path)
            .unwrap();
    })
}

#[test]
fn synthetic_slant_is_the_outline_sheared() {
    let fonts = registry();
    let glyphs = word(&fonts, "Hamburg", 6.25, 40.0, 28.0);
    for skew in [0.2_f32, -0.15, 0.35] {
        let text = render(
            &mut CpuRenderer::new(),
            &scene(run(&glyphs, 28.0, options(0.0, skew))),
            160,
            56,
            false,
        );
        let paths = render(
            &mut CpuRenderer::new(),
            &as_paths(&fonts, &glyphs, 28.0, f64::from(skew), &[]),
            160,
            56,
            false,
        );
        // Float rounding only, as for upright text: the glyph is rasterized
        // relative to its own pixel, the path at its place on the target.
        let diff = difference(&text, &paths);
        assert!(diff <= 2, "skew {skew}: differs by {diff}");
        let upright = render(
            &mut CpuRenderer::new(),
            &scene(run(&glyphs, 28.0, options(0.0, 0.0))),
            160,
            56,
            false,
        );
        assert!(
            difference(&text, &upright) > 100,
            "skew {skew} changed nothing"
        );
    }
}

/// The stem's width in pixels: total coverage across one row, from alpha.
fn row_coverage(pixels: &[u8], width: u32, row: u32) -> f64 {
    let start = (row * width) as usize * 4;
    pixels[start..start + width as usize * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f64::from(p[3]) / 255.0)
        .sum()
}

#[test]
fn synthetic_bold_widens_each_stem_by_its_value() {
    let fonts = registry();
    // 'H': above its crossbar a row crosses two vertical stems, so the
    // row's coverage grows by twice the widening.
    let size = 100.0_f32;
    let glyphs = word(&fonts, "H", 20.25, 100.0, size);
    assert_eq!(glyphs.len(), 1);
    let plain = render(
        &mut CpuRenderer::new(),
        &scene(run(&glyphs, size, options(0.0, 0.0))),
        120,
        120,
        false,
    );
    for bold in [0.01_f32, 0.03, 0.06] {
        let heavy = render(
            &mut CpuRenderer::new(),
            &scene(run(&glyphs, size, options(bold, 0.0))),
            120,
            120,
            false,
        );
        // A row between the cap top (about y = 29) and the crossbar.
        let row = 45;
        let widened = row_coverage(&heavy, 120, row) - row_coverage(&plain, 120, row);
        let expected = 2.0 * f64::from(bold * size);
        assert!(
            (widened - expected).abs() <= 2.0 * 0.125,
            "bold {bold}: two stems widened {widened:.3} px, expected {expected:.3} px"
        );
    }
}

#[test]
fn zero_and_negative_values_draw_no_synthesis() {
    let fonts = registry();
    let glyphs = word(&fonts, "Hamburgefonts", 4.0, 30.0, 22.0);
    let base = render(
        &mut CpuRenderer::new(),
        &scene(run(&glyphs, 22.0, GlyphOptions::default())),
        200,
        40,
        false,
    );
    for (bold, skew) in [(0.0, 0.0), (-0.0, -0.0), (-0.05, 0.0), (0.00001, 0.0)] {
        let other = render(
            &mut CpuRenderer::new(),
            &scene(run(&glyphs, 22.0, options(bold, skew))),
            200,
            40,
            false,
        );
        assert!(other == base, "bold {bold}, skew {skew}");
    }
}

#[test]
fn synthetic_styles_are_cached_apart_and_bypassing_changes_no_byte() {
    let fonts = registry();
    let g = word(&fonts, "e", 10.0, 30.0, 24.0);
    let mut renderer = CpuRenderer::new();
    let variants = [
        options(0.0, 0.0),
        options(0.04, 0.0),
        options(0.0, 0.2),
        options(0.04, 0.2),
    ];
    let mut images = Vec::new();
    for o in variants {
        images.push(render(
            &mut renderer,
            &scene(run(&g, 24.0, o)),
            48,
            40,
            false,
        ));
    }
    let stats = renderer.backend().cache_stats();
    assert_eq!((stats.glyph_misses, stats.glyph_hits), (4, 0), "{stats:?}");
    for i in 0..4 {
        for j in i + 1..4 {
            assert_ne!(images[i], images[j], "variants {i} and {j} drew the same");
        }
    }
    // Drawn again: all hits, same bytes; and the same with the caches
    // bypassed.
    for (o, image) in variants.into_iter().zip(&images) {
        assert!(&render(&mut renderer, &scene(run(&g, 24.0, o)), 48, 40, false) == image);
        assert!(
            &render(
                &mut CpuRenderer::new(),
                &scene(run(&g, 24.0, o)),
                48,
                40,
                true
            ) == image
        );
    }
    assert_eq!(renderer.backend().cache_stats().glyph_hits, 4);
}

#[test]
fn a_variable_font_renders_its_outlines_at_each_weight() {
    let fonts = registry();
    let glyphs = word(&fonts, "Hamburg", 4.0, 40.0, 30.0);
    let mut previous: Option<Vec<u8>> = None;
    for weight in [100.0_f32, 400.0, 650.0, 900.0] {
        let mut variations = VariationsRef::NONE;
        let text = scene(|sb| {
            variations = sb.intern_variations(&[weight]).unwrap();
            let o = GlyphOptions {
                variations,
                ..GlyphOptions::default()
            };
            sb.draw_glyphs(SANS, 30.0, Affine::IDENTITY, &black(), &glyphs, o, None)
                .unwrap();
        });
        let drawn = render(&mut CpuRenderer::new(), &text, 180, 56, false);
        let paths = render(
            &mut CpuRenderer::new(),
            &as_paths(&fonts, &glyphs, 30.0, 0.0, &[weight]),
            180,
            56,
            false,
        );
        let diff = difference(&drawn, &paths);
        assert!(diff <= 2, "wght {weight}: differs by {diff}");
        if let Some(previous) = previous {
            assert!(
                difference(&drawn, &previous) > 100,
                "wght {weight} looks like the last"
            );
        }
        previous = Some(drawn);
    }
}

#[test]
fn skewed_bold_text_is_never_out_of_bounds_or_a_panic() {
    let fonts = registry();
    let glyphs = word(&fonts, "gHg", 2.0, 30.0, 40.0);
    for (bold, skew) in [
        (1.0, 0.0),
        (0.5, 3.0),
        (0.2, -8.0),
        (1e9, 1e9),
        (0.1, f32::MAX),
        (f32::MAX, 0.0),
    ] {
        let text = scene(run(&glyphs, 40.0, options(bold, skew)));
        let _ = render(&mut CpuRenderer::new(), &text, 64, 48, false);
        let _ = render(&mut CpuRenderer::new(), &text, 64, 48, true);
    }
}
