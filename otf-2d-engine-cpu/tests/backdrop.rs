//! Drawing onto the pixels a target already holds (D-107): against Chrome's
//! Canvas on a photo, against one scene that draws everything, in tiles, and
//! that nothing not drawn on changes.

mod support;

use std::sync::LazyLock;

use otf_2d_engine_color::{BlendMode, Color, ColorSpace, linear_to_srgb, srgb_to_linear};
use otf_2d_engine_cpu::{
    Backdrop, CpuRenderer, ImageView, Pipeline, PixelFormat, Pixmap, RenderParams, Simd, TargetMut,
};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{
    BlendSpace, FillRule, ImageRef, LayerOptions, Paint, Sampling, Scene, SceneBuilder, SceneUnit,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, star, tiles};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 120;
const HEIGHT: u32 = 80;
const SPACES: [BlendSpace; 2] = [BlendSpace::LinearLight, BlendSpace::Srgb];

/// `tests/chrome/photo.png`, opaque RGBA.
static PHOTO: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let image = chrome("photo");
    pixels().flat_map(|(x, y)| image.pixel(x, y)).collect()
});

fn chrome(name: &str) -> Image {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
    let image = Image::read_png(format!("{dir}/{name}.png")).expect("the reference");
    assert_eq!((image.width(), image.height()), (WIDTH, HEIGHT));
    image
}

fn pixels() -> impl Iterator<Item = (u32, u32)> {
    (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(space).expect("space");
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

fn fill(sb: &mut SceneBuilder<'_>, color: Color, path: &otf_2d_engine_geom::Path) {
    let paint = Paint::Solid(color.into());
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, path)
        .expect("fill");
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_srgb8(r, g, b, 255)
}

fn all() -> otf_2d_engine_geom::Path {
    rect(0.0, 0.0, WIDTH as f64, HEIGHT as f64)
}

fn params(backdrop: Backdrop) -> RenderParams<'static> {
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.backdrop = backdrop;
    params
}

/// `scene` drawn onto `under`, which is as long as the target.
fn onto(scene: &Scene, under: &[u8], format: PixelFormat, pipeline: Pipeline) -> Vec<u8> {
    let mut params = params(Backdrop::Target);
    params.pipeline = pipeline;
    let mut data = under.to_vec();
    let mut target = TargetMut::new(&mut data, WIDTH, HEIGHT, format).expect("a target");
    CpuRenderer::new()
        .render(scene, &mut target, &params)
        .expect("render");
    data
}

/// The photo in `format`, as a render of it would be.
fn photo_in(format: PixelFormat) -> Vec<u8> {
    let photo = PHOTO.as_chunks::<4>().0.iter();
    match format {
        PixelFormat::Rgba8Premul => PHOTO.clone(),
        PixelFormat::Bgra8Premul => photo.flat_map(|&[r, g, b, a]| [b, g, r, a]).collect(),
        PixelFormat::Rgba32FPremul => photo
            .flat_map(|&[r, g, b, _]| {
                [r, g, b, 255].map(|v| srgb_to_linear(f32::from(v) / 255.0).to_ne_bytes())
            })
            .flatten()
            .collect(),
    }
}

fn floats(data: &[u8]) -> Vec<f32> {
    let chunks = data.as_chunks::<4>().0.iter();
    chunks.map(|&v| f32::from_ne_bytes(v)).collect()
}

fn worst(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    off.max().expect("pixels")
}

const MODES: [(Pipeline, PixelFormat); 5] = [
    (Pipeline::U8, PixelFormat::Rgba8Premul),
    (Pipeline::U8, PixelFormat::Bgra8Premul),
    (Pipeline::F32, PixelFormat::Rgba8Premul),
    (Pipeline::F32, PixelFormat::Bgra8Premul),
    (Pipeline::F32, PixelFormat::Rgba32FPremul),
];

// ---------------------------------------------------------- the photo

/// The shapes of `tests/chrome/backdrop.py`, each blended on its own as a
/// Canvas blends each draw.
fn shapes(sb: &mut SceneBuilder<'_>, mode: BlendMode) {
    let circle = PathBuilder::new()
        .circle(Point::new(90.0, 48.0), 22.0)
        .build();
    for (color, alpha, path) in [
        (rgb(230, 180, 40), 1.0, rect(8.0, 8.0, 52.0, 36.0)),
        (rgb(24, 42, 196), 0.6, rect(30.0, 24.0, 76.0, 60.0)),
        (rgb(200, 40, 120), 0.8, circle),
    ] {
        sb.push_layer(mode, alpha, Affine::IDENTITY, None)
            .expect("layer");
        fill(sb, color, &path);
        sb.pop_layer().expect("open");
    }
}

fn photo_under(format: PixelFormat) -> impl Fn(i32, i32) -> [u8; 16] {
    let data = photo_in(format);
    let bytes = format.bytes_per_pixel();
    move |x, y| {
        let mut out = [0x5a; 16];
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            let at = (y as usize * WIDTH as usize + x as usize) * bytes;
            out[..bytes].copy_from_slice(&data[at..at + bytes]);
        }
        out
    }
}

/// `scene` drawn onto the photo, checked in every pipeline and format and in
/// tiles of each.
fn on_the_photo(scene: &Scene) -> Result<Image, String> {
    let data = onto(scene, &PHOTO, PixelFormat::Rgba8Premul, Pipeline::U8);
    for (pipeline, format) in MODES {
        if !format.is_float() {
            let mut other = onto(scene, &photo_in(format), format, pipeline);
            if format == PixelFormat::Bgra8Premul {
                other
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(|p| p.swap(0, 2));
            }
            let off = worst(&data, &other);
            if off > support::PIPELINE_TOLERANCE {
                return Err(format!("{pipeline:?} {format:?} is {off} codes off"));
            }
        }
        let mut params = params(Backdrop::Target);
        params.pipeline = pipeline;
        let under = photo_under(format);
        tiles::tiles_match_onto(scene, &params, format, Some(&under))
            .map_err(|e| format!("{pipeline:?} {format:?}: {e}"))?;
    }
    Image::from_rgba8(WIDTH, HEIGHT, data).map_err(|e| e.to_string())
}

#[test]
fn golden_corpus_matches() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("backdrop_multiply", |_| {
        on_the_photo(&scene(BlendSpace::Srgb, |sb| {
            shapes(sb, BlendMode::Multiply)
        }))
    }));
    suite.register(GoldenCase::new("backdrop_screen", |_| {
        on_the_photo(&scene(BlendSpace::Srgb, |sb| shapes(sb, BlendMode::Screen)))
    }));
    suite.register(GoldenCase::new("backdrop_multiply_linear", |_| {
        on_the_photo(&scene(BlendSpace::LinearLight, |sb| {
            shapes(sb, BlendMode::Multiply);
        }))
    }));
    suite.register(GoldenCase::new("backdrop_screen_linear", |_| {
        on_the_photo(&scene(BlendSpace::LinearLight, |sb| {
            shapes(sb, BlendMode::Screen);
        }))
    }));
    suite.run_or_panic();
}

/// The same draws on the same photo, by `CanvasRenderingContext2D`. The
/// circle's edge, which each antialiases in its own way, on average.
#[test]
fn multiply_and_screen_match_chromes_canvas() {
    for (mode, name) in [
        (BlendMode::Multiply, "backdrop_multiply"),
        (BlendMode::Screen, "backdrop_screen"),
    ] {
        let scene = scene(BlendSpace::Srgb, |sb| shapes(sb, mode));
        let ours = onto(&scene, &PHOTO, PixelFormat::Rgba8Premul, Pipeline::U8);
        let theirs = chrome(name);
        let (mut edge, mut off_edge) = (0, 0);
        for ((x, y), a) in pixels().zip(ours.as_chunks::<4>().0) {
            let b = theirs.pixel(x, y);
            let off = worst(a, &b);
            let from_center = (f64::from(x) + 0.5 - 90.0).hypot(f64::from(y) + 0.5 - 48.0);
            if (from_center - 22.0).abs() < 1.0 {
                edge += 1;
                off_edge += u32::from(off);
            } else {
                assert!(off <= 2, "{name} ({x}, {y}): {a:?}, Chrome {b:?}");
            }
        }
        let mean = f64::from(off_edge) / f64::from(edge);
        assert!(mean < 8.0, "{name}: the edge is {mean} codes off");
    }
}

// ------------------------------------------------- the same as one scene

/// Draws of every kind of group, on whatever is beneath.
fn groups(sb: &mut SceneBuilder<'_>) {
    let blob = star((60.3, 40.2), 34.0, 5);
    fill(sb, Color::from_srgb8(20, 200, 90, 140), &blob);
    for (i, mode) in BlendMode::ALL.into_iter().enumerate() {
        let x = 7.4 * i as f64;
        for (y, isolated, knockout) in [
            (2.0, false, false),
            (22.3, true, false),
            (42.0, false, true),
            (61.6, true, true),
        ] {
            sb.push_layer_with(
                &LayerOptions {
                    alpha: 0.85,
                    isolated,
                    knockout,
                    ..LayerOptions::default()
                },
                Affine::IDENTITY,
                None,
            )
            .expect("group");
            fill(
                sb,
                Color::from_srgb8(250, 210, 30, 120),
                &rect(x, y, x + 5.5, y + 11.0),
            );
            sb.push_layer(mode, 0.9, Affine::IDENTITY, None)
                .expect("layer");
            fill(
                sb,
                Color::from_srgb8(200, 60, 160, 220),
                &rect(x + 1.0, y + 4.0, x + 7.0, y + 17.0),
            );
            sb.pop_layer().expect("open");
            sb.pop_layer().expect("open");
        }
    }
}

/// Drawing `first`, then `second` onto the result, is drawing both.
#[test]
fn drawing_onto_a_render_continues_it() {
    let first = |sb: &mut SceneBuilder<'_>| {
        // Translucent and bare pixels too.
        fill(
            sb,
            Color::from_srgb8(40, 90, 220, 160),
            &rect(0.0, 0.0, 70.5, 80.0),
        );
        shapes(sb, BlendMode::SrcOver);
    };
    for space in SPACES {
        let one = scene(space, first);
        let two = scene(space, groups);
        let both = scene(space, |sb| {
            first(sb);
            groups(sb);
        });
        for (pipeline, format) in MODES {
            let blank = vec![0; (WIDTH * HEIGHT) as usize * format.bytes_per_pixel()];
            let render = |scene: &Scene, under: &[u8]| onto(scene, under, format, pipeline);
            let continued = render(&two, &render(&one, &blank));
            let whole = render(&both, &blank);
            let name = format!("{space:?} {pipeline:?} {format:?}");
            if format.is_float() {
                // Exact in linear light; an sRGB picture is converted on
                // the way out and back in.
                let allowed = if space == BlendSpace::Srgb { 1e-4 } else { 0.0 };
                for (a, b) in floats(&continued).iter().zip(floats(&whole)) {
                    assert!((a - b).abs() <= allowed, "{name}: {a} {b}");
                }
            } else if pipeline == Pipeline::U8 {
                assert!(continued == whole, "{name}");
            } else {
                // Rounded to bytes in between, which a blend that divides
                // by a small alpha or value can enlarge.
                let off = continued
                    .iter()
                    .zip(&whole)
                    .filter(|(a, b)| a.abs_diff(**b) > 2);
                let count = off.count();
                assert!(count * 200 < whole.len(), "{name}: {count} channels apart");
            }
        }
    }
}

/// An opaque picture lent as the target is the same picture drawn first.
#[test]
fn the_backdrop_is_the_photo_drawn_first() {
    for space in SPACES {
        let drawn = scene(space, |sb| {
            sb.draw_image(ImageRef::new(0), Affine::IDENTITY, Sampling::Nearest, 1.0)
                .expect("image");
            groups(sb);
        });
        let views = [ImageView::new(
            &PHOTO,
            WIDTH,
            HEIGHT,
            PixelFormat::Rgba8Premul,
        )];
        for pipeline in [Pipeline::U8, Pipeline::F32] {
            let mut params = params(Backdrop::BaseColor);
            params.pipeline = pipeline;
            params.images = Some(&views);
            let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
            CpuRenderer::new()
                .render(&drawn, &mut pixmap.as_target(), &params)
                .expect("render");
            let ours = onto(
                &scene(space, groups),
                &PHOTO,
                PixelFormat::Rgba8Premul,
                pipeline,
            );
            assert!(ours == pixmap.data(), "{space:?} {pipeline:?}");
        }
    }
}

/// A blend in an isolated group finds nothing beneath it; the same group
/// without the flag blends with the photo.
#[test]
fn an_isolated_group_does_not_see_the_backdrop() {
    let group = |isolated, mode| {
        scene(BlendSpace::Srgb, |sb| {
            let options = LayerOptions {
                isolated,
                ..LayerOptions::default()
            };
            sb.push_layer_with(&options, Affine::IDENTITY, None)
                .expect("group");
            sb.push_layer(mode, 1.0, Affine::IDENTITY, None)
                .expect("layer");
            fill(sb, rgb(200, 60, 160), &all());
            sb.pop_layer().expect("open");
            sb.pop_layer().expect("open");
        })
    };
    let draw = |scene: &Scene| onto(scene, &PHOTO, PixelFormat::Rgba8Premul, Pipeline::U8);
    let plain = draw(&group(true, BlendMode::SrcOver));
    assert!(draw(&group(true, BlendMode::Multiply)) == plain);
    assert!(draw(&group(false, BlendMode::Multiply)) != plain);
}

/// Each element of a knockout group is composited with the photo, not with
/// the elements before it.
#[test]
fn a_knockout_group_knocks_out_to_the_backdrop() {
    let over = Color::from_srgb8(250, 210, 30, 128);
    let knocked = scene(BlendSpace::Srgb, |sb| {
        let options = LayerOptions {
            knockout: true,
            ..LayerOptions::default()
        };
        sb.push_layer_with(&options, Affine::IDENTITY, None)
            .expect("group");
        fill(sb, rgb(0, 0, 0), &all());
        fill(sb, over, &all());
        sb.pop_layer().expect("open");
    });
    let alone = scene(BlendSpace::Srgb, |sb| fill(sb, over, &all()));
    let draw = |scene: &Scene| onto(scene, &PHOTO, PixelFormat::Rgba8Premul, Pipeline::U8);
    assert!(worst(&draw(&knocked), &draw(&alone)) <= 1);
}

// ---------------------------------------------- how the bytes are read

/// 60% white over an opaque grey, and multiply by grey, worked out by hand
/// in each space and format.
#[test]
fn the_backdrop_is_read_in_the_scenes_space() {
    let grey = 100.0f32 / 255.0;
    for space in SPACES {
        // The value a scene in `space` mixes, and back to encoded.
        let (value, encoded): (f32, fn(f32) -> f32) = match space {
            BlendSpace::Srgb => (grey, |v| v),
            BlendSpace::LinearLight => (srgb_to_linear(grey), linear_to_srgb),
        };
        for (mode, alpha, want) in [
            (BlendMode::SrcOver, 0.6, 0.6 + 0.4 * value),
            (BlendMode::Multiply, 1.0, value),
        ] {
            let scene = scene(space, |sb| {
                sb.push_layer(mode, alpha, Affine::IDENTITY, None)
                    .expect("layer");
                fill(sb, Color::WHITE, &all());
                sb.pop_layer().expect("open");
            });
            for (pipeline, format) in MODES {
                let count = (WIDTH * HEIGHT) as usize;
                let name = format!("{space:?} {mode:?} {pipeline:?} {format:?}");
                if format.is_float() {
                    // Linear light whatever the space (D-87).
                    let linear = srgb_to_linear(grey);
                    let under = [linear, linear, linear, 1.0].map(f32::to_ne_bytes);
                    let out = onto(&scene, &under.concat().repeat(count), format, pipeline);
                    let got = linear_to_srgb(floats(&out)[0]);
                    assert!((got - encoded(want)).abs() < 1e-3, "{name}: {got}");
                } else {
                    let out = onto(
                        &scene,
                        &[100, 100, 100, 255].repeat(count),
                        format,
                        pipeline,
                    );
                    let want = (encoded(want) * 255.0).round() as u8;
                    assert!(out[0].abs_diff(want) <= 1, "{name}: {} {want}", out[0]);
                    assert_eq!(out[3], 255, "{name}");
                }
            }
        }
    }
}

/// A translucent backdrop's bytes are premultiplied sRGB in an sRGB scene.
#[test]
fn a_translucent_backdrop_is_premultiplied() {
    // 50% red, under 50% blue.
    let scene = scene(BlendSpace::Srgb, |sb| {
        fill(sb, Color::from_srgb8(0, 0, 255, 128), &all());
    });
    let under = [128, 0, 0, 128].repeat((WIDTH * HEIGHT) as usize);
    for pipeline in [Pipeline::U8, Pipeline::F32] {
        let out = onto(&scene, &under, PixelFormat::Rgba8Premul, pipeline);
        assert!(
            worst(&out[..4], &[64, 0, 128, 192]) <= 1,
            "{pipeline:?}: {:?}",
            &out[..4]
        );
    }
}

// --------------------------------------------------- what stays as it was

/// Bytes of every kind, premultiplied or not; for a float target any bit
/// pattern, NaN and infinities among them.
fn arbitrary(format: PixelFormat) -> Vec<u8> {
    let mut state = 0x2545_f491u32;
    let len = (WIDTH * HEIGHT) as usize * format.bytes_per_pixel();
    let mut out: Vec<u8> = (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 11) as u8
        })
        .collect();
    if format.is_float() {
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0, 1e30, 7.5];
        for (pixel, value) in out
            .as_chunks_mut::<16>()
            .0
            .iter_mut()
            .zip(odd.into_iter().cycle())
        {
            pixel[4..8].copy_from_slice(&value.to_ne_bytes());
        }
    }
    out
}

#[test]
fn a_pixel_not_drawn_on_keeps_its_bytes() {
    // The right half is drawn on, faded and blended.
    let half = |space| {
        scene(space, |sb| {
            sb.push_layer(BlendMode::Overlay, 0.5, Affine::IDENTITY, None)
                .expect("layer");
            fill(sb, rgb(90, 200, 30), &rect(60.0, 0.0, 120.0, 80.0));
            sb.pop_layer().expect("open");
        })
    };
    for space in SPACES {
        for (pipeline, format) in MODES {
            let under = arbitrary(format);
            let name = format!("{space:?} {pipeline:?} {format:?}");
            let nothing = scene(space, |_| {});
            assert!(onto(&nothing, &under, format, pipeline) == under, "{name}");

            let out = onto(&half(space), &under, format, pipeline);
            let row = WIDTH as usize * format.bytes_per_pixel();
            for (a, b) in out.chunks_exact(row).zip(under.chunks_exact(row)) {
                assert!(a[..row / 2] == b[..row / 2], "{name}");
            }
            assert!(out != under, "{name}: nothing was drawn");
        }
    }
}

/// Every kernel reads any bytes, premultiplied or not, the same way (I-5).
#[test]
fn every_kernel_draws_the_same_onto_any_bytes() {
    let under = arbitrary(PixelFormat::Rgba8Premul);
    for space in SPACES {
        let scene = scene(space, groups);
        let render = |simd| {
            let mut params = params(Backdrop::Target);
            params.simd = simd;
            let mut data = under.clone();
            let mut target =
                TargetMut::new(&mut data, WIDTH, HEIGHT, PixelFormat::Rgba8Premul).expect("target");
            CpuRenderer::new()
                .render(&scene, &mut target, &params)
                .expect("render");
            data
        };
        assert!(render(Simd::Scalar) == render(Simd::detect()), "{space:?}");
    }
}

#[test]
fn damage_and_row_padding_are_left_alone() {
    let scene = scene(BlendSpace::Srgb, |sb| fill(sb, rgb(255, 0, 0), &all()));
    let (width, stride) = (WIDTH as usize, WIDTH as usize * 4 + 12);
    for pipeline in [Pipeline::U8, Pipeline::F32] {
        let mut params = params(Backdrop::Target);
        params.pipeline = pipeline;
        params.damage = Some(Rect::new(10.0, 5.0, 30.0, 25.0));
        let mut data = vec![77; stride * HEIGHT as usize];
        let format = PixelFormat::Rgba8Premul;
        let mut target =
            TargetMut::with_stride(&mut data, WIDTH, HEIGHT, stride, format).expect("target");
        CpuRenderer::new()
            .render(&scene, &mut target, &params)
            .expect("render");
        for (y, row) in data.chunks_exact(stride).enumerate() {
            for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                let drawn = (10..30).contains(&x) && (5..25).contains(&y) && x < width;
                let want = if drawn { [255, 0, 0, 255] } else { [77; 4] };
                assert_eq!(*pixel, want, "{pipeline:?} ({x}, {y})");
            }
        }
    }
}

// ---------------------------------------------------------- the parameter

#[test]
fn a_target_is_cleared_by_default() {
    assert_eq!(RenderParams::new(1, 1).backdrop, Backdrop::BaseColor);
    let scene = scene(BlendSpace::Srgb, groups);
    for (pipeline, format) in MODES {
        let render = |mut pixmap: Pixmap| {
            let mut params = params(Backdrop::default());
            params.pipeline = pipeline;
            params.base_color = Color::WHITE;
            CpuRenderer::new()
                .render(&scene, &mut pixmap.as_target(), &params)
                .expect("render");
            pixmap.into_data()
        };
        let mut dirty = Pixmap::new(WIDTH, HEIGHT, format);
        dirty.as_target().rows_mut().fill(63);
        assert!(render(dirty) == render(Pixmap::new(WIDTH, HEIGHT, format)));
    }
}

/// The base colour is not used, so it neither shows nor picks the pipeline.
#[test]
fn the_base_colour_has_no_say_over_a_kept_target() {
    let scene = scene(BlendSpace::Srgb, groups);
    let mut params = params(Backdrop::Target);
    params.base_color = Color::from_rgba_f32_in(0.0, 1.0, 0.0, 1.0, ColorSpace::DisplayP3);
    let mut data = PHOTO.clone();
    let mut target =
        TargetMut::new(&mut data, WIDTH, HEIGHT, PixelFormat::Rgba8Premul).expect("target");
    let stats = CpuRenderer::new()
        .render(&scene, &mut target, &params)
        .expect("render");
    assert_eq!(stats.pipeline, Pipeline::U8);
    assert!(data == onto(&scene, &PHOTO, PixelFormat::Rgba8Premul, Pipeline::U8));
}

/// Threads change no byte (I-4), and a steady frame allocates nothing (I-9).
#[test]
fn threads_change_nothing_and_a_steady_frame_allocates_nothing() {
    let scene = scene(BlendSpace::Srgb, groups);
    let pool = ScopedPool::new(3);
    for (pipeline, format) in MODES {
        let under = photo_in(format);
        let mut params = params(Backdrop::Target);
        params.pipeline = pipeline;
        let mut renderer = CpuRenderer::new();
        let mut data = under.clone();
        let mut render = |params: &RenderParams<'_>| {
            data.copy_from_slice(&under);
            let mut target = TargetMut::new(&mut data, WIDTH, HEIGHT, format).expect("target");
            renderer
                .render(&scene, &mut target, params)
                .expect("render");
        };
        render(&params);
        render(&params);
        let cost = measure(|| render(&params)).1;
        assert_eq!(cost.acquisitions(), 0, "{pipeline:?} {format:?}: {cost:?}");
        params.threads = Some(&pool);
        render(&params);
        assert!(data == onto(&scene, &under, format, pipeline));
    }
}
