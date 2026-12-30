//! Glyph runs through the glyph cache (T4.2, D-92).
//!
//! A glyph is rasterized once into A8 coverage and painted from it in any
//! colour, so the tests state what must hold: a cached glyph in three colours
//! rasterizes once, text renders exactly as the same outlines filled as
//! paths, bypassing the caches changes no byte, a missing font fails the
//! render before a pixel is written, and a steady-state frame allocates
//! nothing.

mod support;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{
    CpuRenderer, FontRegistry, GlyphError, PixelFormat, Pixmap, RenderError, RenderParams,
};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_raster::GlyphOutlines;
use otf_2d_engine_scene::{
    ColorStop, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene,
    SceneBuilder,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;

use support::background;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const SANS: FontRef = FontRef::new(0);
const CFF: FontRef = FontRef::new(1);

fn registry() -> Vec<Font> {
    [fonts::TRUETYPE_VARIABLE, fonts::CFF]
        .iter()
        .map(|name| Font::from_bytes(fonts::bytes(name), 0).expect("test font"))
        .collect()
}

fn solid(r: u8, g: u8, b: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(r, g, b, 0xff).into())
}

/// Which face `font` is, as a scene records it (D-97).
fn identity(font: &Font) -> FontIdentity {
    FontIdentity::new(font.fingerprint(), font.index())
}

/// A scene with the registry's fonts added under their handles.
fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for (i, font) in registry().iter().enumerate() {
            sb.add_font(FontRef::new(i as u32), identity(font))
                .expect("a font");
        }
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

/// The glyphs of `text` in `font` at `size`, from `(x, y)`, each advanced
/// by the font's own advance: a stand-in for a shaper.
fn glyphs(fonts: &[Font], font: FontRef, text: &str, x: f32, y: f32, size: f32) -> Vec<Glyph> {
    let font = &fonts[font.get().unwrap()];
    let instance = font
        .instance(size, &otf_2d_engine_cpu::otf_fonts_core::Variations::new())
        .unwrap();
    let mut pen = x;
    // The test fonts are subsets: characters they lack are left out.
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

/// The same glyphs as filled paths: the reference a glyph run must match.
///
/// Each glyph is placed as D-93 places it: its origin, in device space,
/// snapped to a quarter pixel across and a whole pixel down, and its shape's
/// 2×2 matrix snapped to a quarter pixel per em. The points are transformed
/// before filling, as the glyph path transforms them, so both flatten the
/// same device-space curves: filled under a transform instead, the flattener
/// picks other chords within its tolerance and edge pixels differ by that
/// much.
fn as_paths(
    sb: &mut SceneBuilder<'_>,
    fonts: &[Font],
    font: FontRef,
    size: f32,
    transform: Affine,
    paint: &Paint,
    run: &[Glyph],
) {
    let outlines = GlyphOutlines::new(&fonts[font.get().unwrap()], &[]).unwrap();
    let upem = f64::from(outlines.units_per_em());
    let [a, b, c, d, _, _] = transform.as_coefficients();
    let size = f64::from(size);
    let snap = |v: f64| (v * size * 4.0).round() / 4.0 / upem;
    let linear = [snap(a), snap(b), snap(-c), snap(-d)];
    let mut path = PathBuilder::new();
    for glyph in run {
        let origin = transform * Point::new(f64::from(glyph.x), f64::from(glyph.y));
        let x = (origin.x * 4.0).round() / 4.0;
        let y = origin.y.round();
        let t = Affine::new([linear[0], linear[1], linear[2], linear[3], x, y]);
        outlines.outline(glyph.id, t, &mut path).unwrap();
    }
    sb.fill(FillRule::NonZero, Affine::IDENTITY, paint, &path.build())
        .unwrap();
}

struct Render {
    pixels: Vec<u8>,
    renderer: CpuRenderer,
}

fn render_with(
    renderer: &mut CpuRenderer,
    scene: &Scene,
    width: u32,
    height: u32,
    fonts: Option<&dyn FontRegistry>,
    bypass: bool,
) -> Result<Vec<u8>, RenderError> {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = background();
    params.fonts = fonts;
    params.bypass_caches = bypass;
    renderer.render(scene, &mut pixmap.as_target(), &params)?;
    Ok(pixmap.into_data())
}

fn render(scene: &Scene, width: u32, height: u32, fonts: &dyn FontRegistry) -> Render {
    let mut renderer = CpuRenderer::new();
    let pixels =
        render_with(&mut renderer, scene, width, height, Some(fonts), false).expect("render");
    let mut params = RenderParams::new(width, height);
    params.base_color = background();
    params.fonts = Some(fonts);
    support::pipelines_agree(scene, &params, PixelFormat::Rgba8Premul, &pixels)
        .expect("u8 and f32 agree");
    Render { pixels, renderer }
}

fn translate(x: f64, y: f64) -> Affine {
    Affine::translate(Vec2::new(x, y))
}

/// The largest difference in any channel.
fn difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

#[test]
fn one_cached_glyph_renders_in_three_colours_without_rerasterizing() {
    let fonts = registry();
    let g = fonts[0].glyph_id('g').unwrap().0;
    // The same glyph at the same subpixel position, three times, three colours.
    let run = |x: f32| [Glyph { id: g, x, y: 30.0 }];
    let colours = [
        solid(0xd0, 0x20, 0x20),
        solid(0x20, 0xa0, 0x30),
        solid(0x20, 0x40, 0xd0),
    ];
    let text = scene(|sb| {
        for (i, paint) in colours.iter().enumerate() {
            let shift = translate(40.0 * i as f64, 0.0);
            sb.draw_glyphs(
                SANS,
                28.0,
                shift,
                paint,
                &run(4.25),
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        }
    });
    let out = render(&text, 120, 40, &fonts);
    let stats = out.renderer.backend().cache_stats();
    assert_eq!(stats.glyph_misses, 1, "{stats:?}");
    assert_eq!(stats.glyph_hits, 2, "{stats:?}");
    assert!(stats.glyph_coverage_bytes > 0);

    // Each copy matches the glyph filled as a path in its colour.
    let paths = scene(|sb| {
        for (i, paint) in colours.iter().enumerate() {
            let shift = translate(40.0 * i as f64, 0.0);
            as_paths(sb, &fonts, SANS, 28.0, shift, paint, &run(4.25));
        }
    });
    let reference = render(&paths, 120, 40, &fonts).pixels;
    assert!(difference(&out.pixels, &reference) <= 1);
    assert_ne!(out.pixels, render(&scene(|_| {}), 120, 40, &fonts).pixels);

    // A second frame draws all three from the cache.
    let mut renderer = out.renderer;
    let again = render_with(&mut renderer, &text, 120, 40, Some(&fonts), false).unwrap();
    assert_eq!(again, out.pixels);
    let stats = renderer.backend().cache_stats();
    assert_eq!((stats.glyph_misses, stats.glyph_hits), (1, 5), "{stats:?}");
}

#[test]
fn text_matches_its_outlines_filled_as_paths() {
    let fonts = registry();
    for (font, text, size) in [(SANS, "Hamburgefonts", 22.0), (CFF, "abc", 30.0)] {
        let Some(_) = fonts[font.get().unwrap()].glyph_id(text.chars().next().unwrap()) else {
            continue;
        };
        let chars: String = text
            .chars()
            .filter(|&ch| fonts[font.get().unwrap()].glyph_id(ch).is_some())
            .collect();
        if chars.is_empty() {
            continue;
        }
        for transform in [
            Affine::IDENTITY,
            translate(0.3, 0.7),
            Affine::rotate(0.2).then(translate(10.0, -4.0)),
            Affine::scale_non_uniform(1.3, 0.8).then(Affine::skew(0.25, 0.0)),
        ] {
            let run = glyphs(&fonts, font, &chars, 6.0, 40.0, size);
            let ink = solid(0x10, 0x18, 0x30);
            let text_scene = scene(|sb| {
                sb.draw_glyphs(
                    font,
                    size,
                    transform,
                    &ink,
                    &run,
                    GlyphOptions::default(),
                    None,
                )
                .unwrap();
            });
            let path_scene = scene(|sb| as_paths(sb, &fonts, font, size, transform, &ink, &run));
            let text_pixels = render(&text_scene, 220, 64, &fonts).pixels;
            let path_pixels = render(&path_scene, 220, 64, &fonts).pixels;
            let diff = difference(&text_pixels, &path_pixels);
            assert!(diff <= 2, "{chars} at {transform:?}: differs by {diff}");
        }
    }
}

#[test]
fn bypassing_the_cache_changes_no_byte() {
    let fonts = registry();
    let run = glyphs(&fonts, SANS, "Text, cached", 3.4, 24.0, 20.0);
    let text = scene(|sb| {
        sb.draw_glyphs(
            SANS,
            20.0,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
        sb.draw_glyphs(
            SANS,
            20.0,
            translate(0.5, 18.25),
            &solid(200, 0, 0),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let cached = render_with(&mut CpuRenderer::new(), &text, 180, 48, Some(&fonts), false).unwrap();
    let mut bypassing = CpuRenderer::new();
    let bypassed = render_with(&mut bypassing, &text, 180, 48, Some(&fonts), true).unwrap();
    assert_eq!(cached, bypassed);
    assert_eq!(bypassing.backend().cache_stats().glyph_hits, 0);
    assert_eq!(bypassing.backend().cache_stats().glyph_coverage_bytes, 0);
}

#[test]
fn gradients_clips_and_large_glyphs_paint_text_as_they_paint_paths() {
    let fonts = registry();
    let stops = [
        ColorStop::new(0.0, Color::from_srgb8(255, 0, 0, 255)),
        ColorStop::new(1.0, Color::from_srgb8(0, 0, 255, 255)),
    ];
    let small = glyphs(&fonts, SANS, "Gradient", 4.0, 34.0, 26.0);
    let big = glyphs(&fonts, SANS, "Ag", 10.0, 190.0, 180.0);
    let clip = PathBuilder::new()
        .circle(Point::new(100.0, 110.0), 90.0)
        .build();
    for (size, run, clipped) in [
        (26.0, &small, false),
        (180.0, &big, false),
        (26.0, &small, true),
        (180.0, &big, true),
    ] {
        let build = |sb: &mut SceneBuilder<'_>, as_text: bool| {
            let gradient = Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(200.0, 0.0),
                stops: sb.intern_stops(&stops).unwrap(),
                extend: Extend::Pad,
            };
            if clipped {
                let edge = PathBuilder::new()
                    .rect(Rect::new(2.5, 0.5, 197.25, 199.75))
                    .build();
                sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&edge))
                    .unwrap();
                sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&clip))
                    .unwrap();
            }
            if as_text {
                sb.draw_glyphs(
                    SANS,
                    size,
                    Affine::IDENTITY,
                    &gradient,
                    run,
                    GlyphOptions::default(),
                    None,
                )
                .unwrap();
            } else {
                as_paths(sb, &fonts, SANS, size, Affine::IDENTITY, &gradient, run);
            }
            if clipped {
                sb.pop_layer().unwrap();
                sb.pop_layer().unwrap();
            }
        };
        let text = render(&scene(|sb| build(sb, true)), 200, 200, &fonts);
        let paths = render(&scene(|sb| build(sb, false)), 200, 200, &fonts);
        let diff = difference(&text.pixels, &paths.pixels);
        // Float rounding, as in `text_matches_its_outlines_filled_as_paths`:
        // the glyph is rasterized relative to its own pixel, the path at its
        // place on the target.
        assert!(
            diff <= 2,
            "size {size}, clipped {clipped}: differs by {diff}"
        );
        if size > 128.0 {
            // Large glyphs bypass the cache (Doc 03 §5).
            let stats = text.renderer.backend().cache_stats();
            assert_eq!(stats.glyph_coverage_bytes, 0, "{stats:?}");
            assert_eq!(stats.glyph_bypassed, run.len() as u64, "{stats:?}");
        }
    }
}

#[test]
fn a_missing_or_unusable_font_fails_before_a_pixel_is_written() {
    let fonts = registry();
    let run = glyphs(&fonts, SANS, "H", 2.0, 20.0, 16.0);
    let paint = solid(0, 0, 0);
    let missing = scene(|sb| {
        // A face the registry does not have: a missing font, not a mismatch.
        sb.add_font(FontRef::new(7), identity(&fonts[0])).unwrap();
        sb.draw_glyphs(
            FontRef::new(7),
            16.0,
            Affine::IDENTITY,
            &paint,
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let too_many = scene(|sb| {
        let variations = sb.intern_variations(&[700.0, 90.0, 1.0]).unwrap();
        let options = GlyphOptions {
            variations,
            ..GlyphOptions::default()
        };
        sb.draw_glyphs(SANS, 16.0, Affine::IDENTITY, &paint, &run, options, None)
            .unwrap();
    });
    let cases: [(&Scene, Option<&dyn FontRegistry>, RenderError); 3] = [
        (
            &missing,
            Some(&fonts),
            RenderError::MissingFont(FontRef::new(7)),
        ),
        (&missing, None, RenderError::MissingFont(FontRef::new(7))),
        (
            &too_many,
            Some(&fonts),
            RenderError::InvalidFont {
                font: SANS,
                error: GlyphError::TooManyCoordinates { given: 3, axes: 2 },
            },
        ),
    ];
    for (scene, registry, expected) in cases {
        let mut pixmap = Pixmap::new(16, 16, PixelFormat::Rgba8Premul);
        let before = pixmap.data().to_vec();
        let mut params = RenderParams::new(16, 16);
        params.base_color = background();
        params.fonts = registry;
        let error = CpuRenderer::new()
            .render(scene, &mut pixmap.as_target(), &params)
            .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(pixmap.data(), &before[..], "the target was written");
    }
}

#[test]
fn glyphs_without_outlines_draw_nothing() {
    let fonts = registry();
    let count = fonts[1].info().glyph_count;
    let run = [
        Glyph {
            id: count + 5,
            x: 4.0,
            y: 20.0,
        },
        Glyph {
            id: u32::MAX,
            x: 9.0,
            y: 20.0,
        },
    ];
    let text = scene(|sb| {
        sb.draw_glyphs(
            CFF,
            16.0,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let mut renderer = CpuRenderer::new();
    let mut pixmap = Pixmap::new(32, 32, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(32, 32);
    params.base_color = background();
    params.fonts = Some(&fonts);
    let stats = renderer
        .render(&text, &mut pixmap.as_target(), &params)
        .unwrap();
    assert_eq!(stats.glyphs_skipped, 2);
    assert_eq!(
        pixmap.data(),
        &render(&scene(|_| {}), 32, 32, &fonts).pixels[..]
    );
}

/// A glyph whose origin is finite but far beyond any surface is off it:
/// drawn nowhere, counted as neither drawn nor skipped, never a panic. A
/// text box at `x = 1e30` reached `i64` overflow placing its glyphs.
#[test]
fn glyphs_beyond_any_surface_draw_nothing() {
    let fonts = registry();
    let id = fonts[0].glyph_id('H').expect("glyph").0;
    for (x, y, size, transform) in [
        (1e30, 20.0, 16.0, Affine::IDENTITY),
        (-1e30, 20.0, 16.0, Affine::IDENTITY),
        (4.0, 1e30, 16.0, Affine::IDENTITY),
        (4.0, -3e38, 16.0, Affine::IDENTITY),
        (4.0, 20.0, 16.0, translate(1e300, -1e300)),
        (9.3e18, 20.0, 1e30, Affine::IDENTITY),
        (4.0, 20.0, 3e38, Affine::IDENTITY),
    ] {
        let far = scene(|sb| {
            sb.draw_glyphs(
                SANS,
                size,
                transform,
                &solid(0, 0, 0),
                &[Glyph { id, x, y }],
                GlyphOptions {
                    synthetic_bold: 0.1,
                    ..GlyphOptions::default()
                },
                None,
            )
            .unwrap();
        });
        for bypass in [false, true] {
            let mut renderer = CpuRenderer::new();
            let pixels =
                render_with(&mut renderer, &far, 32, 32, Some(&fonts), bypass).expect("renders");
            let empty = render(&scene(|_| {}), 32, 32, &fonts).pixels;
            if size < 1e3 {
                assert_eq!(pixels, empty, "({x}, {y}) at {size}");
            }
        }
    }
}

/// A font collection is a registry: `FontRef::new(i)` is face `i`, so a
/// scene renders from the collection it was built with exactly as from its
/// fonts listed in face order, and a face it lacks is a missing font.
#[test]
fn a_font_collection_is_a_registry_by_face() {
    use otf_2d_engine_cpu::otf_fonts_core::{Collection, FaceId};
    let fonts = registry();
    let mut collection = Collection::new();
    for font in &fonts {
        collection.add(font.clone());
    }
    let text = |font: FontRef| {
        let run = glyphs(&fonts, font, "Hamburg", 2.0, 24.0, 18.0);
        scene(|sb| {
            sb.draw_glyphs(
                font,
                18.0,
                Affine::IDENTITY,
                &solid(0, 0, 0),
                &run,
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        })
    };
    for font in [SANS, CFF] {
        let scene = text(font);
        assert_eq!(
            render(&scene, 96, 32, &collection).pixels,
            render(&scene, 96, 32, &fonts).pixels
        );
    }
    let face = collection.font(FaceId(1)).expect("face");
    assert!(std::ptr::eq(face.data(), fonts[1].data()));

    let missing = scene(|sb| {
        sb.add_font(FontRef::new(2), identity(&fonts[0])).unwrap();
        sb.draw_glyphs(
            FontRef::new(2),
            18.0,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &[Glyph {
                id: 1,
                x: 2.0,
                y: 24.0,
            }],
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let mut renderer = CpuRenderer::new();
    assert_eq!(
        render_with(&mut renderer, &missing, 32, 32, Some(&collection), false),
        Err(RenderError::MissingFont(FontRef::new(2)))
    );
}

/// A font compiled into the program is used where it is, with no copy of its
/// own to be told by: it draws what the same file on the heap does, and its
/// glyphs are kept from frame to frame, and for its clones.
#[test]
fn a_static_font_draws_and_caches_as_one_on_the_heap() {
    let heap = registry();
    let fixed: &'static [u8] = fonts::bytes(fonts::TRUETYPE_VARIABLE).to_vec().leak();
    let fixed = vec![Font::from_static(fixed, 0).expect("test font")];
    let run = glyphs(&heap, SANS, "g", 4.25, 30.0, 28.0);
    let text = scene(|sb| {
        sb.draw_glyphs(
            SANS,
            28.0,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let expected = render(&text, 40, 40, &heap).pixels;
    let mut renderer = CpuRenderer::new();
    // Again from a clone, then the same file at another address.
    for (lent, misses) in [(&fixed, 1), (&fixed.clone(), 1), (&heap, 2)] {
        let pixels = render_with(&mut renderer, &text, 40, 40, Some(lent), false).unwrap();
        assert_eq!(pixels, expected);
        assert_eq!(renderer.backend().cache_stats().glyph_misses, misses);
    }
}

/// Each font lent is checked against the face the scene recorded for its
/// handle (D-97), from a list or a collection alike: a list in another
/// order, or another collection with enough faces, is refused before a
/// pixel is written, never drawn with the wrong glyphs.
#[test]
fn fonts_that_are_not_the_faces_the_scene_records_are_refused() {
    use otf_2d_engine_cpu::otf_fonts_core::Collection;
    let fonts = registry();
    let both = scene(|sb| {
        for (font, text) in [(SANS, "Hamburg"), (CFF, "Hamburg")] {
            let run = glyphs(&fonts, font, text, 2.0, 24.0, 18.0);
            sb.draw_glyphs(
                font,
                18.0,
                Affine::IDENTITY,
                &solid(0, 0, 0),
                &run,
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        }
    });
    let load = |name: &str| Font::from_bytes(fonts::bytes(name), 0).expect("test font");
    let collection = |list: &[Font]| {
        let mut collection = Collection::new();
        for font in list {
            collection.add(font.clone());
        }
        collection
    };
    let mismatch = |expected: &Font, found: &Font| RenderError::FontMismatch {
        font: SANS,
        expected: Some(identity(expected)),
        found: identity(found),
    };

    // The right fonts, in order, from a list, a fresh load or a collection.
    let reloaded = registry();
    let right = render(&both, 160, 32, &fonts).pixels;
    assert_eq!(render(&both, 160, 32, &reloaded).pixels, right);
    assert_eq!(render(&both, 160, 32, &collection(&fonts)).pixels, right);

    let swapped = vec![fonts[1].clone(), fonts[0].clone()];
    let other = vec![load(fonts::HEBREW), load(fonts::TAMIL)];
    let cases: [(&dyn FontRegistry, RenderError); 4] = [
        (&swapped, mismatch(&fonts[0], &fonts[1])),
        (&collection(&swapped), mismatch(&fonts[0], &fonts[1])),
        (&other, mismatch(&fonts[0], &other[0])),
        (&collection(&other), mismatch(&fonts[0], &other[0])),
    ];
    for (lent, error) in cases {
        let mut renderer = CpuRenderer::new();
        let mut pixmap = Pixmap::new(160, 32, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(160, 32);
        params.fonts = Some(lent);
        params.base_color = background();
        assert_eq!(
            renderer.render(&both, &mut pixmap.as_target(), &params),
            Err(error.clone())
        );
        assert!(
            pixmap.data().iter().all(|&byte| byte == 0),
            "{error}: nothing is written"
        );
    }

    // A run encoded without the builder names a font the scene does not
    // identify: refused the same way.
    let mut bare = Scene::new();
    let run = bare.encode_glyph_run(
        SANS,
        18.0,
        &glyphs(&fonts, SANS, "H", 2.0, 24.0, 18.0),
        &GlyphOptions::default(),
        None,
    );
    let _ = run;
    let mut renderer = CpuRenderer::new();
    assert_eq!(
        render_with(&mut renderer, &bare, 32, 32, Some(&fonts), false),
        Err(RenderError::FontMismatch {
            font: SANS,
            expected: None,
            found: identity(&fonts[0]),
        })
    );
}

#[test]
fn variations_change_the_glyphs_drawn() {
    let fonts = registry();
    let run = glyphs(&fonts, SANS, "wide", 4.0, 30.0, 24.0);
    let draw = |coords: &[f32]| {
        let coords = coords.to_vec();
        let run = run.clone();
        let text = scene(move |sb| {
            let variations = sb.intern_variations(&coords).unwrap();
            let options = GlyphOptions {
                variations,
                ..GlyphOptions::default()
            };
            sb.draw_glyphs(
                SANS,
                24.0,
                Affine::IDENTITY,
                &solid(0, 0, 0),
                &run,
                options,
                None,
            )
            .unwrap();
        });
        render(&text, 96, 40, &fonts).pixels
    };
    assert_eq!(draw(&[]), draw(&[400.0, 100.0]));
    assert_ne!(draw(&[]), draw(&[900.0]));
}

#[test]
fn a_steady_state_text_frame_allocates_nothing() {
    let fonts = registry();
    let run = glyphs(&fonts, SANS, "Steady state text", 2.0, 20.0, 18.0);
    let text = scene(|sb| {
        sb.draw_glyphs(
            SANS,
            18.0,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
        sb.draw_glyphs(
            SANS,
            18.0,
            translate(0.0, 22.0),
            &solid(0, 0, 200),
            &run,
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let mut renderer = CpuRenderer::new();
    let mut pixmap = Pixmap::new(200, 48, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(200, 48);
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
        "I-9: a steady-state text frame allocated ({second:?})"
    );
}

/// The sample every golden text case draws: two sizes, three paints, a
/// rotated line and a clip, on white.
fn sample(sb: &mut SceneBuilder<'_>, fonts: &[Font], scale: f64) {
    let line = |text: &str, size: f32, y: f32| glyphs(fonts, SANS, text, 6.0, y, size);
    let ink = solid(0x18, 0x2a, 0x60);
    let base = Affine::scale(scale);
    let options = GlyphOptions::default;
    sb.draw_glyphs(
        SANS,
        30.0,
        base,
        &ink,
        &line("Hamburgefonts", 30.0, 32.0),
        options(),
        None,
    )
    .unwrap();
    for (i, paint) in [
        solid(0xc0, 0x30, 0x20),
        solid(0x20, 0x90, 0x40),
        solid(0x30, 0x40, 0xc0),
    ]
    .iter()
    .enumerate()
    {
        let shift = translate(0.0, 22.0 * i as f64).then(base);
        sb.draw_glyphs(
            SANS,
            16.0,
            shift,
            paint,
            &line("glyph cache", 16.0, 58.0),
            options(),
            None,
        )
        .unwrap();
    }
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
            ColorStop::new(1.0, Color::from_srgb8(24, 42, 160, 255)),
        ])
        .unwrap();
    let gradient = Paint::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(180.0, 0.0),
        stops,
        extend: Extend::Pad,
    };
    let circle = PathBuilder::new()
        .circle(Point::new(150.0, 125.0), 32.0)
        .build();
    sb.push_layer(BlendMode::SrcOver, 1.0, base, Some(&circle))
        .unwrap();
    sb.draw_glyphs(
        SANS,
        40.0,
        base,
        &gradient,
        &line("Megafont", 40.0, 140.0),
        options(),
        None,
    )
    .unwrap();
    sb.pop_layer().unwrap();
    let tilt = Affine::rotate(-0.25)
        .then(translate(10.0, 150.0))
        .then(base);
    sb.draw_glyphs(
        SANS,
        14.0,
        tilt,
        &ink,
        &line("rotated text", 14.0, 0.0),
        options(),
        None,
    )
    .unwrap();
}

fn golden_sample(scale: f64, bypass: bool) -> Result<otf_2d_engine_testing::image::Image, String> {
    let fonts = registry();
    let size = (200.0 * scale) as u32;
    let text = scene(|sb| sample(sb, &fonts, scale));
    let pixels = render_with(
        &mut CpuRenderer::new(),
        &text,
        size,
        size,
        Some(&fonts),
        bypass,
    )
    .map_err(|e| format!("{e}"))?;
    let mut params = RenderParams::new(size, size);
    params.base_color = background();
    params.fonts = Some(&fonts);
    support::pipelines_agree(&text, &params, PixelFormat::Rgba8Premul, &pixels)?;
    if !bypass {
        support::tiles::tiles_match(&text, &params, PixelFormat::Rgba8Premul)?;
    }
    otf_2d_engine_testing::image::Image::from_rgba8(size, size, pixels).map_err(|e| format!("{e}"))
}

#[test]
fn golden_text() {
    use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
    fn text_sample_1x(bypass: bool) -> Result<otf_2d_engine_testing::image::Image, String> {
        golden_sample(1.0, bypass)
    }
    fn text_sample_2x(bypass: bool) -> Result<otf_2d_engine_testing::image::Image, String> {
        golden_sample(2.0, bypass)
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("text_sample_1x", text_sample_1x));
    suite.register(GoldenCase::new("text_sample_2x", text_sample_2x));
    suite.run_or_panic();
}

#[test]
fn threads_and_kernels_change_no_text_byte() {
    use otf_2d_engine_cpu::Simd;
    use otf_2d_engine_testing::pool::ScopedPool;
    let fonts = registry();
    let text = scene(|sb| sample(sb, &fonts, 1.5));
    let reference = render_with(
        &mut CpuRenderer::new(),
        &text,
        300,
        300,
        Some(&fonts),
        false,
    )
    .unwrap();
    for threads in [1, 3, 8] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let mut pixmap = Pixmap::new(300, 300, PixelFormat::Rgba8Premul);
            let mut params = RenderParams::new(300, 300);
            params.base_color = background();
            params.fonts = Some(&fonts);
            params.threads = Some(&pool);
            params.simd = simd;
            CpuRenderer::new()
                .render(&text, &mut pixmap.as_target(), &params)
                .unwrap();
            assert_eq!(pixmap.data(), &reference[..], "{threads} threads, {simd:?}");
        }
    }
}

/// Renders one glyph run of `glyph` placed at `(x, y)` at `size`.
fn one_glyph(
    fonts: &dyn FontRegistry,
    renderer: &mut CpuRenderer,
    glyph: u32,
    x: f32,
    y: f32,
    size: f32,
) -> Vec<u8> {
    let text = scene(|sb| {
        sb.draw_glyphs(
            SANS,
            size,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &[Glyph { id: glyph, x, y }],
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    render_with(renderer, &text, 40, 40, Some(fonts), false).unwrap()
}

#[test]
fn glyphs_snap_to_quarter_pixels_across_and_whole_pixels_down() {
    let fonts = registry();
    let g = fonts[0].glyph_id('e').unwrap().0;
    let mut renderer = CpuRenderer::new();
    let base = one_glyph(&fonts, &mut renderer, g, 10.0, 24.0, 18.0);
    // Within an eighth of a pixel across, or half a pixel down: same bytes,
    // from the same cached bitmap.
    for (x, y) in [
        (10.1, 24.0),
        (9.9, 24.0),
        (10.0, 24.4),
        (10.0, 23.6),
        (10.12, 24.49),
    ] {
        assert_eq!(
            one_glyph(&fonts, &mut renderer, g, x, y, 18.0),
            base,
            "({x}, {y})"
        );
    }
    let stats = renderer.backend().cache_stats();
    assert_eq!((stats.glyph_misses, stats.glyph_hits), (1, 5), "{stats:?}");
    // A quarter pixel across is another bucket; a whole pixel down is the
    // same bitmap, moved.
    assert_ne!(one_glyph(&fonts, &mut renderer, g, 10.25, 24.0, 18.0), base);
    assert_eq!(renderer.backend().cache_stats().glyph_misses, 2);
    let lower = one_glyph(&fonts, &mut renderer, g, 10.0, 25.0, 18.0);
    assert_eq!(&lower[40 * 4..], &base[..base.len() - 40 * 4]);
    assert_eq!(renderer.backend().cache_stats().glyph_misses, 2);
    // Sizes within an eighth of a pixel per em share a bitmap too.
    let before = renderer.backend().cache_stats().glyph_misses;
    one_glyph(&fonts, &mut renderer, g, 10.0, 24.0, 18.1);
    assert_eq!(renderer.backend().cache_stats().glyph_misses, before);
    one_glyph(&fonts, &mut renderer, g, 10.0, 24.0, 18.25);
    assert_eq!(renderer.backend().cache_stats().glyph_misses, before + 1);
}

/// T4.3: an atlas small enough that every frame evicts and compacts still
/// draws every frame exactly as a render with the caches bypassed does.
#[test]
fn eviction_and_compaction_never_change_a_byte() {
    let fonts = registry();
    let mut small = CpuRenderer::new();
    // Two 128² pages: a few dozen glyphs at these sizes.
    small
        .backend_mut()
        .set_glyph_atlas_pages(2 * 128 * 128, 128);
    let words = [
        "Hamburgefonts",
        "gene",
        "Megabust",
        "fragments",
        "tuba",
        "Sofa",
    ];
    for frame in 0..24 {
        let text = scene(|sb| {
            for line in 0..6 {
                let word = words[(frame + line) % words.len()];
                let size = 14.0 + ((frame * 7 + line * 5) % 30) as f32;
                let run = glyphs(
                    &fonts,
                    SANS,
                    word,
                    3.0 + line as f32 * 0.3,
                    20.0 + 26.0 * line as f32,
                    size,
                );
                sb.draw_glyphs(
                    SANS,
                    size,
                    Affine::IDENTITY,
                    &solid(0x20, 0x30, 0x60),
                    &run,
                    GlyphOptions::default(),
                    None,
                )
                .unwrap();
            }
        });
        let cached = render_with(&mut small, &text, 240, 170, Some(&fonts), false).unwrap();
        let bypassed =
            render_with(&mut CpuRenderer::new(), &text, 240, 170, Some(&fonts), true).unwrap();
        assert!(cached == bypassed, "frame {frame} differs");
    }
    let stats = small.backend().cache_stats();
    assert!(stats.evictions > 0 && stats.compactions > 0, "{stats:?}");
    assert!(stats.glyph_coverage_bytes <= 2 * 128 * 128, "{stats:?}");
}
