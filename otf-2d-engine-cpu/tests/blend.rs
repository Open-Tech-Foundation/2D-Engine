//! Blend modes (D-103): against Chrome, mode by mode, and what a layer that
//! blends means when it is nested, clipped, faded or over nothing.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color, blend_premul};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams, Simd, ThreadPool};
use otf_2d_engine_geom::Affine;
use otf_2d_engine_scene::{BlendSpace, FillRule, Paint, Scene, SceneBuilder};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, render_case, star};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

// The page of `tests/chrome/blends.py`.
const COLUMNS: [[u8; 3]; 6] = [
    [255, 255, 255],
    [0, 0, 0],
    [128, 128, 128],
    [206, 68, 44],
    [24, 142, 96],
    [40, 60, 210],
];
/// Colour, alpha, and the layer's opacity.
const ROWS: [([u8; 3], f32, f32); 5] = [
    ([230, 180, 40], 1.0, 1.0),
    ([24, 42, 196], 1.0, 1.0),
    ([90, 200, 160], 0.6, 1.0),
    ([200, 40, 120], 1.0, 0.5),
    ([128, 128, 128], 0.8, 0.75),
];
const CELL: (u32, u32) = (20, 16);
const WIDTH: u32 = CELL.0 * 6;
const HEIGHT: u32 = CELL.1 * 5;

fn color([r, g, b]: [u8; 3], alpha: f32) -> Color {
    Color::from_srgb8(r, g, b, (alpha * 255.0).round() as u8)
}

fn fill(sb: &mut SceneBuilder<'_>, c: Color, x0: u32, y0: u32, x1: u32, y1: u32) {
    let path = rect(x0 as f64, y0 as f64, x1 as f64, y1 as f64);
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(c.into()),
        &path,
    )
    .expect("fill");
}

fn push(sb: &mut SceneBuilder<'_>, mode: BlendMode, alpha: f32) {
    sb.push_layer(mode, alpha, Affine::IDENTITY, None)
        .expect("push");
}

fn page(sb: &mut SceneBuilder<'_>, mode: BlendMode, space: BlendSpace) {
    sb.set_blend_space(space).expect("space");
    for (i, column) in COLUMNS.into_iter().enumerate() {
        let x = i as u32 * CELL.0;
        fill(sb, color(column, 1.0), x, 0, x + CELL.0, HEIGHT);
    }
    for (i, (source, alpha, opacity)) in ROWS.into_iter().enumerate() {
        let y = i as u32 * CELL.1;
        push(sb, mode, opacity);
        fill(sb, color(source, alpha), 0, y + 2, WIDTH, y + CELL.1 - 2);
        sb.pop_layer().expect("pop");
    }
}

fn name(mode: BlendMode) -> String {
    format!("blend_{}", mode.css_name().replace('-', "_"))
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(space).expect("space");
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

fn render_with(
    scene: &Scene,
    format: PixelFormat,
    base: Color,
    simd: Simd,
    threads: Option<&dyn ThreadPool>,
) -> Vec<u8> {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, format);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = base;
    params.simd = simd;
    params.threads = threads;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    pixmap.into_data()
}

fn render(scene: &Scene, base: Color) -> Vec<u8> {
    render_with(scene, PixelFormat::Rgba8Premul, base, Simd::detect(), None)
}

fn at(data: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * WIDTH + x) * 4) as usize;
    data[i..i + 4].try_into().unwrap()
}

// ----------------------------------------------------------------- goldens

/// Every mode in sRGB, and all of them side by side in linear light, which
/// no browser draws. `render_case` also checks the `f32` pipeline and every
/// tiling of each.
#[test]
fn golden_corpus_matches() {
    macro_rules! goldens {
        ($suite:ident; $($name:literal = $mode:ident;)*) => {$(
            assert_eq!($name, name(BlendMode::$mode));
            $suite.register(GoldenCase::new($name, |_| {
                render_case(WIDTH, HEIGHT, |sb| page(sb, BlendMode::$mode, BlendSpace::Srgb))
            }));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    goldens! { suite;
        "blend_normal" = SrcOver;
        "blend_multiply" = Multiply;
        "blend_screen" = Screen;
        "blend_overlay" = Overlay;
        "blend_darken" = Darken;
        "blend_lighten" = Lighten;
        "blend_color_dodge" = ColorDodge;
        "blend_color_burn" = ColorBurn;
        "blend_hard_light" = HardLight;
        "blend_soft_light" = SoftLight;
        "blend_difference" = Difference;
        "blend_exclusion" = Exclusion;
        "blend_hue" = Hue;
        "blend_saturation" = Saturation;
        "blend_color" = Color;
        "blend_luminosity" = Luminosity;
    }
    assert_eq!(suite.len(), BlendMode::ALL.len());
    suite.register(GoldenCase::new("blend_modes_linear", |_| {
        render_case(WIDTH, 16 * 8, |sb| {
            for (i, column) in COLUMNS.into_iter().enumerate() {
                let x = i as u32 * CELL.0;
                fill(sb, color(column, 1.0), x, 0, x + CELL.0, 16 * 8);
            }
            for (i, mode) in BlendMode::ALL.into_iter().enumerate() {
                let y = i as u32 * 8;
                push(sb, mode, 0.9);
                fill(sb, color([230, 180, 40], 1.0), 0, y + 1, WIDTH, y + 7);
                sb.pop_layer().expect("pop");
            }
        })
    }));
    suite.run_or_panic();
}

/// The most a channel may differ from Chrome's. Both round to a byte
/// between the paint, the layer and the page.
const CHROME: u8 = 2;

fn chrome(mode: BlendMode) -> Image {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
    Image::read_png(format!("{dir}/{}.png", name(mode))).expect("the Chrome reference")
}

#[test]
fn every_mode_matches_chrome() {
    let mut failed = Vec::new();
    for mode in BlendMode::ALL {
        let ours = render(
            &scene(BlendSpace::Srgb, |sb| page(sb, mode, BlendSpace::Srgb)),
            Color::WHITE,
        );
        let chrome = chrome(mode);
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        let mut worst = (0, 0, 0);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (at(&ours, x, y), chrome.pixel(x, y));
                let off = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                worst = worst.max((off, x, y));
            }
        }
        let (off, x, y) = worst;
        if off > CHROME {
            failed.push(format!(
                "{mode:?} at ({x}, {y}): {:?}, Chrome {:?}",
                at(&ours, x, y),
                chrome.pixel(x, y)
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Written as SVG and drawn by resvg, each mode is what we draw — but for
/// colours that leave the gamut in the four modes built on luminosity,
/// which tiny-skia clips by other means than the specification's: there
/// resvg misses Chrome, and we do not (the test above).
#[test]
fn every_mode_written_to_svg_is_drawn_the_same_by_resvg() {
    for mode in BlendMode::ALL {
        let scene = svg_round_trip::pixel_scene(|sb| page(sb, mode, BlendSpace::Srgb));
        let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &svg_round_trip::Lent::default())
            .expect("write");
        svg_round_trip::check_document(&svg).expect("document");
        let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect("resvg");
        let ours = render(&scene, Color::WHITE);
        let chrome = chrome(mode);
        let by_luminosity = mode as u32 >= BlendMode::Hue as u32;
        let far = |a: [u8; 4], b: [u8; 4]| (0..4).any(|c| a[c].abs_diff(b[c]) > CHROME);
        let mut excused = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (at(&ours, x, y), at(&theirs, x, y));
                if far(a, b) {
                    assert!(
                        by_luminosity && far(b, chrome.pixel(x, y)),
                        "{mode:?} at ({x}, {y}): {a:?}, resvg {b:?}"
                    );
                    excused += 1;
                }
            }
        }
        assert!(excused < WIDTH * HEIGHT / 3, "{mode:?}: {excused} excused");
    }
}

// ----------------------------------------------------------------- nesting

fn back() -> Color {
    color([200, 120, 60], 1.0)
}

fn front() -> Color {
    color([90, 160, 220], 1.0)
}

/// A blend inside plain layers blends with everything beneath them, at any
/// depth, faded by each: as if the opacities were its own.
#[test]
fn a_blend_reaches_through_the_layers_around_it() {
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        for mode in BlendMode::ALL {
            let nested = |outer: f32, inner: f32| {
                render(
                    &scene(space, |sb| {
                        fill(sb, back(), 0, 0, WIDTH, HEIGHT);
                        push(sb, BlendMode::SrcOver, outer);
                        push(sb, BlendMode::SrcOver, inner);
                        push(sb, mode, 1.0);
                        fill(sb, front(), 10, 10, 60, 60);
                        sb.pop_layer().unwrap();
                        sb.pop_layer().unwrap();
                        sb.pop_layer().unwrap();
                    }),
                    Color::WHITE,
                )
            };
            let alone = |alpha: f32| {
                render(
                    &scene(space, |sb| {
                        fill(sb, back(), 0, 0, WIDTH, HEIGHT);
                        push(sb, mode, alpha);
                        fill(sb, front(), 10, 10, 60, 60);
                        sb.pop_layer().unwrap();
                    }),
                    Color::WHITE,
                )
            };
            assert!(nested(1.0, 1.0) == alone(1.0), "{space:?} {mode:?}");
            let (faded, own) = (nested(0.5, 0.8), alone(0.4));
            for (x, y) in [(30, 30), (5, 5)] {
                let (a, b) = (at(&faded, x, y), at(&own, x, y));
                for c in 0..4 {
                    // Each buffer rounds to a byte once, and one linear
                    // step in the dark is several sRGB codes.
                    assert!(
                        a[c].abs_diff(b[c]) <= 3,
                        "{space:?} {mode:?}: {a:?} against {b:?}"
                    );
                }
            }
        }
    }
}

/// Inside a faded group the blend sees the group's own content over what is
/// beneath the group.
#[test]
fn a_blend_sees_its_group_over_the_page() {
    let image = render(
        &scene(BlendSpace::Srgb, |sb| {
            push(sb, BlendMode::SrcOver, 0.5);
            fill(sb, color([255, 0, 0], 1.0), 0, 0, 40, 40);
            push(sb, BlendMode::Multiply, 1.0);
            fill(sb, color([128, 255, 255], 1.0), 20, 0, 60, 40);
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
        }),
        color([0, 255, 0], 1.0),
    );
    // Over the group's red: red × (½, 1, 1) = (128, 0, 0), then half of it
    // over green. Over the page alone: green × (½, 1, 1) = green.
    let near = |got: [u8; 4], want: [u8; 4]| {
        assert!(
            (0..4).all(|c| got[c].abs_diff(want[c]) <= 1),
            "{got:?} against {want:?}"
        );
    };
    near(at(&image, 10, 10), [128, 128, 0, 255]);
    near(at(&image, 30, 10), [64, 128, 0, 255]);
    near(at(&image, 50, 10), [0, 255, 0, 255]);
}

#[test]
fn over_nothing_every_mode_is_source_over() {
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        let draw = |mode| {
            render(
                &scene(space, |sb| {
                    push(sb, mode, 0.7);
                    fill(sb, front(), 10, 10, 60, 60);
                    sb.pop_layer().unwrap();
                }),
                Color::TRANSPARENT,
            )
        };
        let plain = draw(BlendMode::SrcOver);
        for mode in BlendMode::ALL {
            let got = draw(mode);
            let worst = got.iter().zip(&plain).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(1), "{space:?} {mode:?}: {worst:?}");
        }
    }
}

/// Over a translucent page the mix is weighted by how much is there, as the
/// shared formula says.
#[test]
fn over_a_translucent_page_the_mix_is_weighted_by_its_alpha() {
    let (back, front) = (color([200, 120, 60], 0.5), color([90, 160, 220], 0.8));
    for mode in BlendMode::ALL {
        let data = render_with(
            &scene(BlendSpace::Srgb, |sb| {
                push(sb, mode, 1.0);
                fill(sb, front, 0, 0, 40, 40);
                sb.pop_layer().unwrap();
            }),
            PixelFormat::Rgba8Premul,
            back,
            Simd::detect(),
            None,
        );
        let space = BlendSpace::Srgb;
        let want = blend_premul(mode, space.premul(front), space.premul(back));
        let got = at(&data, 20, 20);
        for c in 0..4 {
            let want = want[c] * 255.0;
            assert!(
                (got[c] as f32 - want).abs() <= 1.6,
                "{mode:?}: {got:?} channel {c}, want {want}"
            );
        }
    }
}

#[test]
fn a_clip_bounds_the_blend_and_nothing_outside_changes() {
    let disc = star((48.0, 40.0), 30.0, 5);
    let draw = |mode| {
        render(
            &scene(BlendSpace::Srgb, |sb| {
                fill(sb, back(), 0, 0, WIDTH, HEIGHT);
                sb.push_layer(mode, 1.0, Affine::IDENTITY, Some(&disc))
                    .unwrap();
                fill(sb, front(), 0, 0, WIDTH, HEIGHT);
                sb.pop_layer().unwrap();
            }),
            Color::WHITE,
        )
    };
    let image = draw(BlendMode::Multiply);
    assert_eq!(at(&image, 1, 1), [200, 120, 60, 255], "outside");
    let inside = at(&image, 48, 40);
    for (c, want) in [(0, 71), (1, 75), (2, 52)] {
        assert!(inside[c].abs_diff(want) <= 1, "{inside:?}");
    }
}

// --------------------------------------------------------- the invariants

fn busy(sb: &mut SceneBuilder<'_>) {
    fill(sb, back(), 0, 0, WIDTH, HEIGHT / 2);
    for (i, mode) in BlendMode::ALL.into_iter().enumerate() {
        let x = i as u32 * 6;
        push(sb, BlendMode::SrcOver, 0.9);
        fill(sb, color([20, 200, 90], 0.6), x, 4, x + 30, 60);
        push(sb, mode, 0.8);
        fill(sb, front(), x + 3, 10, x + 24, 72);
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
    }
}

#[test]
fn kernels_threads_and_formats_agree() {
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        let scene = scene(space, busy);
        for format in [
            PixelFormat::Rgba8Premul,
            PixelFormat::Bgra8Premul,
            PixelFormat::Rgba32FPremul,
        ] {
            let draw = |simd, threads| render_with(&scene, format, Color::WHITE, simd, threads);
            let reference = draw(Simd::Scalar, None);
            assert!(reference == draw(Simd::detect(), None), "{format:?}");
            let pool = ScopedPool::new(4);
            assert!(
                reference == draw(Simd::detect(), Some(&pool)),
                "{format:?} threaded"
            );
        }
        let draw = |format| render_with(&scene, format, Color::WHITE, Simd::detect(), None);
        let mut swapped = draw(PixelFormat::Bgra8Premul);
        for pixel in swapped.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        assert!(draw(PixelFormat::Rgba8Premul) == swapped);
    }
}

#[test]
fn a_steady_state_blended_frame_allocates_nothing() {
    let scene = scene(BlendSpace::Srgb, busy);
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let params = RenderParams::new(WIDTH, HEIGHT);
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
