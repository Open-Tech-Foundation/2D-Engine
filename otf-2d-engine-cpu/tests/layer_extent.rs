//! A layer's buffer holds what shows in it and no more (D-125): text and
//! images are measured, and measuring changes no pixel.
//!
//! The reference is the same layer with a transparent rectangle drawn over
//! the whole surface inside it: it paints nothing, and makes the layer as
//! large as its clip, as every layer with text or an image was before.

mod support;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, ImageView, Pipeline, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, DropShadow, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, ImageRef, Join,
    LayerOptions, MaskKind, Paint, Sampling, Scene, SceneBuilder, StrokeStyle, TextRenderMode,
    TextRun,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;

use support::{accent, ink, rect, star, tiles};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 260;
const HEIGHT: u32 = 150;

const LATIN: FontRef = FontRef::new(0);
const COLR: FontRef = FontRef::new(1);
const TAMIL: FontRef = FontRef::new(2);

fn registry() -> &'static Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        [fonts::TRUETYPE_VARIABLE, fonts::COLR, fonts::TAMIL]
            .into_iter()
            .map(|name| Font::from_bytes(fonts::bytes(name), 0).expect("font"))
            .collect()
    })
}

fn picture() -> Vec<u8> {
    (0..16 * 9u32)
        .flat_map(|i| [(i * 53 % 256) as u8, (i * 17 % 256) as u8, 90, 255])
        .collect()
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(space).expect("space");
    for (i, font) in registry().iter().enumerate() {
        let identity = FontIdentity::new(font.fingerprint(), font.index());
        sb.add_font(FontRef::new(i as u32), identity)
            .expect("a font");
    }
    // Something beneath, so a layer blends with more than one colour.
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &accent(),
        &star((130.0, 70.0), 90.0, 5),
    )
    .expect("fill");
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

fn word(font: FontRef, text: &str, advance: f32) -> Vec<Glyph> {
    let font = &registry()[font.get().expect("a handle")];
    text.chars()
        .zip(0u8..)
        .filter_map(|(ch, i)| {
            Some(Glyph {
                id: font.glyph_id(ch)?.0,
                x: f32::from(i) * advance,
                y: 0.0,
            })
        })
        .collect()
}

type Draw = fn(&mut SceneBuilder<'_>, Affine);

fn text(sb: &mut SceneBuilder<'_>, at: Affine, font: FontRef, word: &[Glyph], o: GlyphOptions) {
    assert!(!word.is_empty());
    sb.draw_glyphs(font, 30.0, at, &ink(), word, o, None)
        .expect("text");
}

fn stroked(sb: &mut SceneBuilder<'_>, at: Affine, mode: TextRenderMode) {
    let style = StrokeStyle::new(5.0).with_join(Join::Miter { limit: 12.0 });
    sb.draw_text_run(&TextRun {
        transform: at,
        mode,
        stroke: Some((&style, &accent())),
        ..TextRun::new(LATIN, 30.0, &ink(), &word(LATIN, "tMA", 26.0))
    })
    .expect("text");
}

/// What a guessed box would cut.
const DRAWS: [(&str, Draw); 11] = [
    ("letters", |sb, at| {
        let word = word(LATIN, "Hamburg", 18.0);
        text(sb, at, LATIN, &word, GlyphOptions::default());
    }),
    // Every glyph the font has past its letters and digits: accents, marks
    // left of their origin, and symbols.
    ("marks and accents", |sb, at| {
        let count = registry()[0].info().glyph_count;
        let word: Vec<Glyph> = (count.saturating_sub(24)..count)
            .zip(0u8..)
            .map(|(id, i)| Glyph {
                id,
                x: f32::from(i % 8) * 20.0,
                y: f32::from(i / 8) * 30.0,
            })
            .collect();
        text(sb, at, LATIN, &word, GlyphOptions::default());
    }),
    ("glyphs reaching far past their advance", |sb, at| {
        let count = registry()[2].info().glyph_count;
        let word: Vec<Glyph> = (count / 2..count / 2 + 12)
            .zip(0u8..)
            .map(|(id, i)| Glyph {
                id,
                x: f32::from(i) * 13.0,
                y: 0.0,
            })
            .collect();
        text(sb, at, TAMIL, &word, GlyphOptions::default());
    }),
    ("synthetic bold and italic", |sb, at| {
        let options = GlyphOptions {
            synthetic_bold: 0.12,
            synthetic_skew: 0.5,
            ..GlyphOptions::default()
        };
        text(sb, at, LATIN, &word(LATIN, "fTb", 24.0), options);
    }),
    ("stroked", |sb, at| stroked(sb, at, TextRenderMode::Stroke)),
    ("filled and stroked", |sb, at| {
        stroked(sb, at, TextRenderMode::FillStroke);
    }),
    ("rotated", |sb, at| {
        let word = word(LATIN, "gust", 18.0);
        let at = Affine::rotate(0.6).then(at);
        text(sb, at, LATIN, &word, GlyphOptions::default());
    }),
    ("colour glyphs", |sb, at| {
        let word = word(COLR, "Habefg", 26.0);
        text(sb, at, COLR, &word, GlyphOptions::default());
    }),
    ("rotated colour glyphs", |sb, at| {
        let word = word(COLR, "imnosv", 26.0);
        let at = Affine::rotate(-0.4).then(at);
        text(sb, at, COLR, &word, GlyphOptions::default());
    }),
    ("an image", |sb, at| {
        let at = Affine::scale(3.3).then(at);
        sb.draw_image(ImageRef::new(0), at, Sampling::Bilinear, 1.0)
            .expect("image");
    }),
    ("a rotated image, text and a path", |sb, at| {
        let turned = Affine::scale(2.5).then(Affine::rotate(0.9)).then(at);
        sb.draw_image(ImageRef::new(0), turned, Sampling::Nearest, 0.7)
            .expect("image");
        let word = word(LATIN, "bone", 18.0);
        text(sb, at, LATIN, &word, GlyphOptions::default());
        sb.fill(
            FillRule::NonZero,
            at,
            &accent(),
            &rect(-9.5, 4.2, 60.0, 6.1),
        )
        .expect("fill");
    }),
];

/// Opens a layer that needs a buffer, for the first draw or two in it.
type Open = fn(&mut SceneBuilder<'_>, Affine);

const LAYERS: [(&str, Open); 5] = [
    ("faded", |sb, at| {
        sb.push_layer(BlendMode::SrcOver, 0.6, at, None)
            .expect("layer");
    }),
    ("blended", |sb, at| {
        sb.push_layer(BlendMode::Multiply, 1.0, at, None)
            .expect("layer");
    }),
    ("shadowed", |sb, at| {
        let shadows = [
            DropShadow {
                offset: Vec2::new(4.0, 6.0),
                sigma: 2.5,
                ..DropShadow::new(Color::from_srgb8(0, 0, 0, 160))
            },
            DropShadow {
                offset: Vec2::new(-30.0, 2.0),
                sigma: 0.0,
                ..DropShadow::new(Color::from_srgb8(0, 90, 0, 120))
            },
        ];
        sb.push_layer_with_shadows(&LayerOptions::default(), &shadows, at, None)
            .expect("layer");
    }),
    ("clipped and faded", |sb, _| {
        let clip = star((110.0, 80.0), 100.0, 7);
        sb.push_layer(BlendMode::SrcOver, 0.8, Affine::IDENTITY, Some(&clip))
            .expect("layer");
    }),
    ("isolated, in a group that blends", |sb, at| {
        let options = LayerOptions {
            isolated: true,
            blend: BlendMode::Difference,
            ..LayerOptions::default()
        };
        sb.push_layer_with(&options, at, None).expect("layer");
    }),
];

/// Paints nothing, everywhere.
fn cover(sb: &mut SceneBuilder<'_>) {
    let clear = Paint::Solid(Color::from_srgb8(0, 0, 0, 0).into());
    let everywhere = rect(-2000.0, -2000.0, 2000.0, 2000.0);
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &clear, &everywhere)
        .expect("cover");
}

fn with_params<T>(use_them: impl FnOnce(&mut RenderParams<'_>) -> T) -> T {
    let pixels = picture();
    let images = [ImageView::new(&pixels, 16, 9, PixelFormat::Rgba8Premul)];
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = support::background();
    params.fonts = Some(registry());
    params.images = Some(&images);
    use_them(&mut params)
}

fn render(scene: &Scene, params: &RenderParams<'_>) -> Vec<u8> {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), params)
        .expect("render");
    pixmap.into_data()
}

/// Where the draws stand: in the middle, and over two edges of the surface.
fn places() -> [Affine; 2] {
    [
        Affine::translate(Vec2::new(60.4, 80.7)),
        Affine::translate(Vec2::new(-13.6, 146.2)),
    ]
}

#[test]
fn a_measured_layer_draws_what_one_as_large_as_its_clip_does() {
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        for (layer, open) in LAYERS {
            for (what, draw) in DRAWS {
                for (i, at) in places().into_iter().enumerate() {
                    let build = |covered: bool| {
                        scene(space, |sb| {
                            open(sb, at);
                            if covered {
                                cover(sb);
                            }
                            draw(sb, at);
                            sb.pop_layer().expect("pop");
                        })
                    };
                    let (measured, reference) = (build(false), build(true));
                    with_params(|params| {
                        for (pipeline, bypass) in [
                            (Pipeline::Auto, false),
                            (Pipeline::Auto, true),
                            (Pipeline::F32, false),
                        ] {
                            params.pipeline = pipeline;
                            params.bypass_caches = bypass;
                            assert!(
                                render(&measured, params) == render(&reference, params),
                                "{what}, {layer}, place {i}, {space:?}, {pipeline:?}"
                            );
                        }
                    });
                }
            }
        }
    }
}

#[test]
fn a_measured_layer_is_the_same_in_tiles() {
    for (layer, open) in LAYERS {
        let scene = scene(BlendSpace::Srgb, |sb| {
            for (k, (_, draw)) in DRAWS.into_iter().enumerate() {
                let at = Vec2::new(8.0 + 70.0 * (k % 4) as f64, 30.0 + 45.0 * (k / 4) as f64);
                let at = Affine::translate(at);
                open(sb, at);
                draw(sb, at);
                sb.pop_layer().expect("pop");
            }
        });
        with_params(|params| {
            tiles::tiles_match(&scene, params, PixelFormat::Rgba8Premul)
                .unwrap_or_else(|error| panic!("{layer}: {error}"));
        });
    }
}

/// A mask, and a layer it masks, are measured each on its own, at any depth.
#[test]
fn text_masks_and_nested_layers_are_measured() {
    for kind in [MaskKind::Alpha, MaskKind::Luminosity] {
        let build = |covered: bool| {
            scene(BlendSpace::LinearLight, |sb| {
                let at = places()[0];
                let cover = |sb: &mut SceneBuilder<'_>| {
                    if covered {
                        cover(sb);
                    }
                };
                LAYERS[0].1(sb, at);
                cover(sb);
                LAYERS[2].1(sb, at);
                cover(sb);
                DRAWS[9].1(sb, at);
                sb.push_mask(kind).expect("mask");
                cover(sb);
                DRAWS[0].1(sb, at);
                sb.pop_layer().expect("mask");
                sb.pop_layer().expect("shadowed");
                DRAWS[4].1(sb, at);
                sb.pop_layer().expect("faded");
            })
        };
        let (measured, reference) = (build(false), build(true));
        with_params(|params| {
            assert!(
                render(&measured, params) == render(&reference, params),
                "{kind:?}"
            );
        });
    }
}

/// An element of a knockout group replaces what is beneath its own shape,
/// however large its buffer: by itself, and as a layer.
#[test]
fn text_in_a_knockout_group_is_measured() {
    let group = |sb: &mut SceneBuilder<'_>, draw: Draw, layered: bool| {
        let options = LayerOptions {
            knockout: true,
            ..LayerOptions::default()
        };
        sb.push_layer_with(&options, Affine::IDENTITY, None)
            .expect("group");
        for at in places() {
            if layered {
                sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, None)
                    .expect("element");
            }
            draw(sb, at);
            if layered {
                sb.pop_layer().expect("element");
            }
        }
        sb.pop_layer().expect("group");
    };
    with_params(|params| {
        for (what, draw) in DRAWS {
            let [bare, layered] = [false, true].map(|layered| {
                let scene = scene(BlendSpace::Srgb, |sb| group(sb, draw, layered));
                tiles::tiles_match(&scene, params, PixelFormat::Rgba8Premul)
                    .unwrap_or_else(|error| panic!("{what}, layered {layered}: {error}"));
                render(&scene, params)
            });
            // One draw as a layer of its own is the draw. The last case is
            // three draws: three elements, or one.
            if what != "a rotated image, text and a path" {
                assert!(bare == layered, "{what}");
            }
        }
    });
}

fn labels(sb: &mut SceneBuilder<'_>) {
    for k in 0..6u32 {
        let at = Affine::translate(Vec2::new(
            10.0 + 80.0 * f64::from(k % 3),
            40.0 + 60.0 * f64::from(k / 3),
        ));
        LAYERS[2].1(sb, at);
        sb.draw_glyphs(
            LATIN,
            11.0,
            at,
            &ink(),
            &word(LATIN, "tuba", 7.0),
            GlyphOptions::default(),
            None,
        )
        .expect("label");
        sb.pop_layer().expect("pop");
    }
}

/// The point of it: a small label's layer is small, however large the
/// surface.
#[test]
fn a_small_label_needs_a_small_buffer() {
    let scene = scene(BlendSpace::Srgb, labels);
    let held = |width: u32, height: u32| {
        with_params(|params| {
            params.width = width;
            params.height = height;
            let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
            let stats = CpuRenderer::new()
                .render(&scene, &mut pixmap.as_target(), params)
                .expect("render");
            assert_eq!(stats.layers_composited, 6);
            stats.peak_memory
        })
    };
    let (small, large) = (held(WIDTH, HEIGHT), held(WIDTH * 8, HEIGHT * 8));
    assert!(large < small + 100_000, "{small} bytes, then {large}");
}

#[test]
fn a_steady_state_frame_of_labels_allocates_nothing() {
    let scene = scene(BlendSpace::Srgb, labels);
    with_params(|params| {
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        let mut renderer = CpuRenderer::new();
        let mut frame = || {
            measure(|| {
                renderer
                    .render(&scene, &mut pixmap.as_target(), params)
                    .expect("render");
            })
            .1
            .acquisitions()
        };
        assert!(frame() > 0, "the counting allocator is not installed");
        frame();
        assert_eq!(frame(), 0);
    });
}
