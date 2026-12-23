//! Soft masks (D-109): against Chrome's `<mask>`, against resvg, in tiles,
//! and what a mask means with the layers and the target around it.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{Backdrop, CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderParams, Simd};
use otf_2d_engine_geom::{Affine, Path, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, FillRule, LayerOptions, MaskKind, Paint, Scene, SceneBuilder,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, render_case, star, tiles};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 120;
const HEIGHT: u32 = 80;
const KINDS: [MaskKind; 2] = [MaskKind::Alpha, MaskKind::Luminosity];
const SPACES: [BlendSpace; 2] = [BlendSpace::LinearLight, BlendSpace::Srgb];

// The page of `tests/chrome/masks.py`.
const COLUMNS: [[u8; 3]; 6] = [
    [255, 255, 255],
    [0, 0, 0],
    [128, 128, 128],
    [206, 68, 44],
    [24, 142, 96],
    [40, 60, 210],
];
const BARS: [([u8; 3], f32); 10] = [
    ([255, 255, 255], 1.0),
    ([0, 0, 0], 1.0),
    ([255, 0, 0], 1.0),
    ([0, 255, 0], 1.0),
    ([0, 0, 255], 1.0),
    ([128, 128, 128], 1.0),
    ([255, 255, 255], 0.5),
    ([230, 180, 40], 0.6),
    ([0, 0, 0], 0.3),
    ([90, 200, 160], 0.8),
];

fn color([r, g, b]: [u8; 3], alpha: f32) -> Color {
    Color::from_srgb8(r, g, b, (alpha * 255.0).round() as u8)
}

fn fill(sb: &mut SceneBuilder<'_>, c: Color, path: &Path) {
    let paint = Paint::Solid(c.into());
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, path)
        .expect("fill");
}

fn boxed(sb: &mut SceneBuilder<'_>, c: Color, x: f64, y: f64, w: f64, h: f64) {
    fill(sb, c, &rect(x, y, x + w, y + h));
}

fn push(sb: &mut SceneBuilder<'_>, mode: BlendMode, alpha: f32) {
    sb.push_layer(mode, alpha, Affine::IDENTITY, None)
        .expect("push");
}

fn columns(sb: &mut SceneBuilder<'_>) {
    for (i, column) in COLUMNS.into_iter().enumerate() {
        boxed(sb, color(column, 1.0), i as f64 * 20.0, 0.0, 20.0, 80.0);
    }
}

fn page(sb: &mut SceneBuilder<'_>, kind: MaskKind) {
    columns(sb);
    push(sb, BlendMode::SrcOver, 0.8);
    boxed(sb, color([230, 180, 40], 1.0), 5.0, 4.0, 110.0, 72.0);
    boxed(sb, color([24, 42, 196], 0.6), 20.0, 16.0, 80.0, 40.0);
    sb.push_mask(kind).expect("mask");
    for (i, (bar, alpha)) in BARS.into_iter().enumerate() {
        boxed(
            sb,
            color(bar, alpha),
            10.0 + i as f64 * 10.0,
            8.0,
            10.0,
            56.0,
        );
    }
    boxed(sb, color([255; 3], 0.5), 10.0, 30.0, 100.0, 12.0);
    sb.pop_layer().expect("the mask");
    sb.pop_layer().expect("the layer");
}

/// Masks with edges everywhere, faded, clipped, blended and nested, over
/// content that blends with what is beneath the masked layer.
fn busy(sb: &mut SceneBuilder<'_>) {
    masked_stars(sb, true);
}

/// [`busy`], with or without the masks inside masks. With them five buffers
/// are open at once, each rounding to a byte in the `u8` pipeline, which is
/// more than the `f32` one is held to in a golden.
fn masked_stars(sb: &mut SceneBuilder<'_>, nested: bool) {
    columns(sb);
    for (i, kind) in KINDS.into_iter().enumerate() {
        let x = 60.0 * i as f64;
        let clip = star((x + 30.0, 40.3), 38.0, 5);
        sb.push_layer(BlendMode::SrcOver, 0.9, Affine::IDENTITY, Some(&clip))
            .expect("layer");
        boxed(sb, color([240, 200, 60], 0.7), x + 3.3, 6.2, 50.0, 60.0);
        push(sb, BlendMode::Multiply, 1.0);
        boxed(sb, color([80, 220, 200], 1.0), x + 12.5, 20.5, 40.0, 30.0);
        sb.pop_layer().expect("the blend");
        if nested {
            // A masked layer inside, whose mask is masked in turn.
            push(sb, BlendMode::Screen, 0.8);
            boxed(sb, color([200, 60, 160], 1.0), x + 8.0, 30.0, 44.0, 40.0);
            sb.push_mask(kind).expect("inner mask");
            push(sb, BlendMode::SrcOver, 1.0);
            fill(sb, color([255; 3], 0.9), &star((x + 28.0, 46.0), 24.0, 7));
            sb.push_mask(MaskKind::Alpha).expect("a mask's mask");
            boxed(sb, color([0; 3], 0.75), x + 10.4, 33.3, 30.0, 25.0);
            for _ in 0..4 {
                sb.pop_layer().expect("open");
            }
        }
        sb.push_mask(kind).expect("mask");
        let inside = star((x + 30.2, 38.7), 30.0, 5);
        sb.push_layer(BlendMode::SrcOver, 0.95, Affine::IDENTITY, Some(&inside))
            .expect("a clip in the mask");
        boxed(sb, color([250, 240, 200], 1.0), x, 0.0, 30.6, 80.0);
        boxed(sb, color([120, 160, 90], 0.8), x + 30.6, 0.0, 30.0, 80.0);
        for _ in 0..3 {
            sb.pop_layer().expect("open");
        }
    }
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    svg_round_trip::pixel_scene(|sb| {
        sb.set_blend_space(space).expect("space");
        build(sb);
    })
}

fn render(scene: &Scene, base: Color) -> Vec<u8> {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = base;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    pixmap.into_data()
}

fn at(data: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * WIDTH + x) * 4) as usize;
    data[i..i + 4].try_into().unwrap()
}

fn far(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap()
}

/// `render_case` checks the `f32` pipeline and every tiling of each too.
#[test]
fn golden_corpus_matches() {
    fn case(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<Image, String> {
        render_case(WIDTH, HEIGHT, |sb| {
            sb.set_blend_space(space).expect("space");
            build(sb);
        })
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("mask_alpha", |_| {
        case(BlendSpace::Srgb, |sb| page(sb, MaskKind::Alpha))
    }));
    suite.register(GoldenCase::new("mask_luminosity", |_| {
        case(BlendSpace::Srgb, |sb| page(sb, MaskKind::Luminosity))
    }));
    suite.register(GoldenCase::new("mask_luminosity_linear", |_| {
        case(BlendSpace::LinearLight, |sb| page(sb, MaskKind::Luminosity))
    }));
    suite.register(GoldenCase::new("mask_clipped", |_| {
        case(BlendSpace::Srgb, |sb| masked_stars(sb, false))
    }));
    suite.run_or_panic();
}

#[test]
fn masks_match_chrome() {
    for (kind, name) in [
        (MaskKind::Alpha, "mask_alpha"),
        (MaskKind::Luminosity, "mask_luminosity"),
    ] {
        let ours = render(&scene(BlendSpace::Srgb, |sb| page(sb, kind)), Color::WHITE);
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
        let chrome = Image::read_png(format!("{dir}/{name}.png")).expect("the reference");
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (at(&ours, x, y), chrome.pixel(x, y));
                assert!(far(a, b) <= 2, "{name} ({x}, {y}): {a:?}, Chrome {b:?}");
            }
        }
    }
}

/// Written as `<mask>`, read back and rendered here; and, in sRGB, drawn by
/// resvg itself.
#[test]
fn masks_survive_svg() {
    for kind in KINDS {
        for space in SPACES {
            let scene = scene(space, |sb| page(sb, kind));
            svg_round_trip::round_trip(&scene, WIDTH, HEIGHT, &Default::default())
                .unwrap_or_else(|e| panic!("{kind:?} {space:?}: {e}"));
        }
        let scene = scene(BlendSpace::Srgb, |sb| page(sb, kind));
        let svg = svg_round_trip::write(&scene, WIDTH, HEIGHT, &Default::default()).unwrap();
        let theirs = svg_round_trip::viewer(&svg, WIDTH, HEIGHT).expect("resvg");
        let ours = render(&scene, Color::WHITE);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (at(&ours, x, y), at(&theirs, x, y));
                assert!(far(a, b) <= 2, "{kind:?} ({x}, {y}): {a:?}, resvg {b:?}");
            }
        }
    }
}

/// A light mask is lighter in the space the scene blends in: half grey lets
/// half through in sRGB, and its light, about a fifth, in linear light.
#[test]
fn luminosity_is_measured_in_the_scenes_space() {
    for (space, want) in [(BlendSpace::Srgb, 128), (BlendSpace::LinearLight, 55)] {
        let image = render(
            &scene(space, |sb| {
                push(sb, BlendMode::SrcOver, 1.0);
                boxed(sb, Color::BLACK, 0.0, 0.0, 120.0, 80.0);
                sb.push_mask(MaskKind::Luminosity).unwrap();
                boxed(sb, color([128; 3], 1.0), 0.0, 0.0, 60.0, 80.0);
                sb.pop_layer().unwrap();
                sb.pop_layer().unwrap();
            }),
            Color::TRANSPARENT,
        );
        assert!(
            at(&image, 10, 10)[3].abs_diff(want) <= 1,
            "{space:?}: {:?}",
            at(&image, 10, 10)
        );
        assert_eq!(at(&image, 90, 10), [0; 4], "nothing masks it in");
    }
}

/// A mask with nothing in it, or with nothing on the layer, hides it all.
#[test]
fn an_empty_or_distant_mask_hides_the_layer() {
    for kind in KINDS {
        for (x, w) in [(0.0, 0.0), (500.0, 20.0), (90.0, 20.0)] {
            let image = render(
                &scene(BlendSpace::Srgb, |sb| {
                    push(sb, BlendMode::SrcOver, 1.0);
                    boxed(sb, Color::BLACK, 10.0, 10.0, 50.0, 50.0);
                    sb.push_mask(kind).unwrap();
                    if w > 0.0 {
                        boxed(sb, Color::WHITE, x, 0.0, w, 80.0);
                    }
                    sb.pop_layer().unwrap();
                    sb.pop_layer().unwrap();
                }),
                Color::WHITE,
            );
            assert!(image.iter().all(|&v| v == 255), "{kind:?} at {x}");
        }
    }
}

/// An opaque white mask over the whole layer changes no byte, though the
/// layer then blends as one that is buffered.
#[test]
fn a_mask_that_shows_all_changes_nothing() {
    for space in SPACES {
        let draw = |mask: Option<MaskKind>| {
            render(
                &scene(space, |sb| {
                    columns(sb);
                    push(sb, BlendMode::SrcOver, 0.7);
                    fill(sb, color([200, 60, 160], 0.8), &star((50.3, 40.2), 34.0, 5));
                    push(sb, BlendMode::Multiply, 0.9);
                    boxed(sb, color([90, 200, 60], 1.0), 30.5, 12.5, 60.0, 40.0);
                    sb.pop_layer().unwrap();
                    if let Some(kind) = mask {
                        sb.push_mask(kind).unwrap();
                        boxed(sb, Color::WHITE, -10.0, -10.0, 200.0, 200.0);
                        sb.pop_layer().unwrap();
                    }
                    sb.pop_layer().unwrap();
                }),
                Color::WHITE,
            )
        };
        let plain = draw(None);
        for kind in KINDS {
            assert!(draw(Some(kind)) == plain, "{space:?} {kind:?}");
        }
    }
}

/// The mask itself never sees what is beneath; the content it masks does,
/// the target's own pixels included (D-107).
#[test]
fn masked_content_blends_with_the_target_and_the_mask_does_not() {
    let scene = scene(BlendSpace::Srgb, |sb| {
        push(sb, BlendMode::SrcOver, 1.0);
        push(sb, BlendMode::Multiply, 1.0);
        boxed(sb, color([255, 128, 0], 1.0), 0.0, 0.0, 120.0, 80.0);
        sb.pop_layer().unwrap();
        sb.push_mask(MaskKind::Luminosity).unwrap();
        // Over the target this would be dark; over nothing it is white.
        push(sb, BlendMode::Multiply, 1.0);
        boxed(sb, Color::WHITE, 0.0, 0.0, 60.0, 80.0);
        for _ in 0..3 {
            sb.pop_layer().unwrap();
        }
    });
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut target = pixmap.as_target();
    for y in 0..HEIGHT {
        for pixel in target.row_mut(y).unwrap().as_chunks_mut::<4>().0 {
            *pixel = [100, 100, 100, 255];
        }
    }
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.backdrop = Backdrop::Target;
    CpuRenderer::new()
        .render(&scene, &mut target, &params)
        .unwrap();
    let data = pixmap.into_data();
    assert!(far(at(&data, 30, 40), [100, 50, 0, 255]) <= 1);
    assert_eq!(at(&data, 90, 40), [100, 100, 100, 255], "masked out");
}

/// A mask is opacity, not shape: in a knockout group a masked element still
/// removes the one below wherever it was drawn.
#[test]
fn a_masked_element_knocks_out_by_its_shape() {
    let image = render(
        &scene(BlendSpace::Srgb, |sb| {
            let options = LayerOptions {
                knockout: true,
                ..LayerOptions::default()
            };
            sb.push_layer_with(&options, Affine::IDENTITY, None)
                .unwrap();
            boxed(sb, color([255, 0, 0], 1.0), 0.0, 0.0, 120.0, 80.0);
            push(sb, BlendMode::SrcOver, 1.0);
            boxed(sb, color([0, 0, 255], 1.0), 20.0, 20.0, 60.0, 40.0);
            sb.push_mask(MaskKind::Alpha).unwrap();
            boxed(sb, color([0; 3], 0.5), 20.0, 20.0, 30.0, 40.0);
            for _ in 0..3 {
                sb.pop_layer().unwrap();
            }
        }),
        Color::WHITE,
    );
    assert_eq!(at(&image, 5, 5), [255, 0, 0, 255]);
    // Half blue on the page, not on the red it replaced.
    assert!(far(at(&image, 30, 30), [127, 127, 255, 255]) <= 1);
    assert_eq!(at(&image, 70, 30), [255; 4]);
}

/// Tiles, threads, kernels and `Backdrop::Target`, over any bytes, in every
/// pipeline and format.
#[test]
fn masked_scenes_tile_onto_existing_pixels() {
    for space in SPACES {
        let scene = scene(space, busy);
        for (pipeline, format) in [
            (Pipeline::U8, PixelFormat::Rgba8Premul),
            (Pipeline::U8, PixelFormat::Bgra8Premul),
            (Pipeline::F32, PixelFormat::Rgba8Premul),
            (Pipeline::F32, PixelFormat::Rgba32FPremul),
        ] {
            let mut params = RenderParams::new(WIDTH, HEIGHT);
            params.backdrop = Backdrop::Target;
            params.pipeline = pipeline;
            let under = move |x: i32, y: i32| -> [u8; 16] {
                let v = (x * 7 + y * 13).rem_euclid(200) as u8;
                if format.is_float() {
                    let f = f32::from(v) / 255.0;
                    let mut out = [0; 16];
                    for (i, v) in [f, 0.2, 0.7 * f, 1.0f32].into_iter().enumerate() {
                        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
                    }
                    out
                } else {
                    let mut out = [0; 16];
                    out[..4].copy_from_slice(&[v, 60, v / 2, 255]);
                    out
                }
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

#[test]
fn a_mask_moves_with_the_view() {
    let scene = scene(BlendSpace::Srgb, |sb| page(sb, MaskKind::Alpha));
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.transform = Affine::translate(Vec2::new(10.0, 5.0));
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .unwrap();
    let (moved, still) = (pixmap.into_data(), render(&scene, Color::WHITE));
    for y in 5..HEIGHT {
        for x in 10..WIDTH {
            assert_eq!(at(&moved, x, y), at(&still, x - 10, y - 5));
        }
    }
}

#[test]
fn a_steady_state_masked_frame_allocates_nothing() {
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
    assert_eq!(frame(), 0);
}
