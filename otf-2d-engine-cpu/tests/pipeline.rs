//! The `f32` pipeline and `Pipeline::Auto` (T3.8, D-87).
//!
//! That the two pipelines agree across the golden corpus is checked where
//! each golden is rendered (`support::pipelines_agree`); this file covers
//! what only the `f32` pipeline does: the float target, wide gamut kept
//! unclamped, `Auto`'s choice, and the invariants every pipeline owes.

mod support;

use otf_2d_engine_color::{BlendMode, Color, ColorSpace};
use otf_2d_engine_cpu::{
    CpuRenderer, ImageError, ImageView, Pipeline, PixelFormat, Pixmap, RenderError, RenderParams,
    RenderStats,
};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_raster::{Simd, ThreadPool};
use otf_2d_engine_scene::{
    ColorStop, Extend, FillRule, ImageRef, Paint, Sampling, Scene, SceneBuilder,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::pool::ScopedPool;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const SIZE: u32 = 32;

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> otf_2d_engine_geom::Path {
    PathBuilder::new().rect(Rect::new(x0, y0, x1, y1)).build()
}

fn fill(sb: &mut SceneBuilder<'_>, color: Color, x0: f64, y0: f64, x1: f64, y1: f64) {
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(color.into()),
        &square(x0, y0, x1, y1),
    )
    .expect("fill");
}

fn fill_all(sb: &mut SceneBuilder<'_>, color: Color) {
    fill(sb, color, 0.0, 0.0, SIZE as f64, SIZE as f64);
}

fn params(pipeline: Pipeline) -> RenderParams<'static> {
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    params.pipeline = pipeline;
    params
}

fn render(
    scene: &Scene,
    format: PixelFormat,
    params: &RenderParams<'_>,
) -> Result<(Pixmap, RenderStats), RenderError> {
    let mut pixmap = Pixmap::new(params.width, params.height, format);
    let stats = CpuRenderer::new().render(scene, &mut pixmap.as_target(), params)?;
    Ok((pixmap, stats))
}

/// Pure Display P3 green: well outside sRGB, so its red and blue go negative
/// in sRGB primaries.
fn p3_green() -> Color {
    Color::from_rgba_f32_in(0.0, 1.0, 0.0, 1.0, ColorSpace::DisplayP3)
}

fn close(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
}

// ------------------------------------------------------------------ Auto

#[test]
fn auto_runs_u8_for_srgb_scenes_translucency_and_layers_included() {
    let busy = scene(|sb| {
        fill_all(sb, Color::from_srgb8(10, 20, 30, 255));
        fill(sb, Color::from_srgb8(200, 0, 0, 128), 4.0, 4.0, 20.0, 20.0);
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap();
        fill(sb, Color::from_srgb8(0, 0, 200, 255), 8.0, 8.0, 28.0, 28.0);
        sb.pop_layer().unwrap();
    });
    let (_, stats) = render(&busy, PixelFormat::Rgba8Premul, &params(Pipeline::Auto)).unwrap();
    assert_eq!(stats.pipeline, Pipeline::U8);
    assert_eq!(stats.layers_composited, 1);
    let (_, stats) = render(
        &Scene::new(),
        PixelFormat::Bgra8Premul,
        &params(Pipeline::Auto),
    )
    .unwrap();
    assert_eq!(stats.pipeline, Pipeline::U8);
}

#[test]
fn auto_runs_f32_for_a_wide_gamut_paint_stop_or_base_colour() {
    let paint = scene(|sb| fill_all(sb, p3_green()));
    let stop = scene(|sb| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::BLACK),
                ColorStop::new(
                    1.0,
                    Color::from_rgba_f32_in(1.0, 0.0, 0.0, 1.0, ColorSpace::Rec2020),
                ),
            ])
            .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(SIZE as f64, 0.0),
                stops,
                extend: Extend::Pad,
            },
            &square(0.0, 0.0, SIZE as f64, SIZE as f64),
        )
        .unwrap();
    });
    for scene in [&paint, &stop] {
        let (_, stats) = render(scene, PixelFormat::Rgba8Premul, &params(Pipeline::Auto)).unwrap();
        assert_eq!(stats.pipeline, Pipeline::F32);
    }
    let mut base = params(Pipeline::Auto);
    base.base_color = p3_green();
    let (_, stats) = render(&Scene::new(), PixelFormat::Rgba8Premul, &base).unwrap();
    assert_eq!(stats.pipeline, Pipeline::F32);
}

#[test]
fn auto_runs_f32_for_a_float_target() {
    let (_, stats) = render(
        &Scene::new(),
        PixelFormat::Rgba32FPremul,
        &params(Pipeline::Auto),
    )
    .unwrap();
    assert_eq!(stats.pipeline, Pipeline::F32);
}

#[test]
fn a_forced_pipeline_is_the_one_that_runs() {
    let plain = scene(|sb| fill_all(sb, Color::BLACK));
    let wide = scene(|sb| fill_all(sb, p3_green()));
    for scene in [&plain, &wide] {
        for pipeline in [Pipeline::U8, Pipeline::F32] {
            let (_, stats) = render(scene, PixelFormat::Rgba8Premul, &params(pipeline)).unwrap();
            assert_eq!(stats.pipeline, pipeline);
        }
    }
}

// ------------------------------------------------------------ the target

#[test]
fn the_u8_pipeline_refuses_a_float_target_and_leaves_it_untouched() {
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba32FPremul);
    let before = pixmap.data().to_vec();
    let result = CpuRenderer::new().render(
        &scene(|sb| fill_all(sb, Color::BLACK)),
        &mut pixmap.as_target(),
        &params(Pipeline::U8),
    );
    assert_eq!(
        result,
        Err(RenderError::PipelineTarget {
            pipeline: Pipeline::U8,
            format: PixelFormat::Rgba32FPremul,
        })
    );
    assert_eq!(pixmap.data(), &before[..]);
}

#[test]
fn a_float_target_holds_premultiplied_linear_light_exactly() {
    // Half-transparent black over white: linear 0.5 everywhere, which no
    // byte can hold but a float can.
    let half = scene(|sb| fill_all(sb, Color::from_rgba_f32(0.0, 0.0, 0.0, 0.5)));
    let (pixmap, _) = render(&half, PixelFormat::Rgba32FPremul, &params(Pipeline::F32)).unwrap();
    for (x, y) in [(0, 0), (13, 7), (SIZE - 1, SIZE - 1)] {
        assert_eq!(pixmap.pixel_f32(x, y), Some([0.5, 0.5, 0.5, 1.0]));
    }
    assert_eq!(
        pixmap.pixel(0, 0),
        None,
        "a float pixmap has no byte pixels"
    );
    assert_eq!(pixmap.pixel_f32(SIZE, 0), None);
}

#[test]
fn wide_gamut_survives_into_a_float_target_unclamped() {
    let green = scene(|sb| fill_all(sb, p3_green()));
    let (pixmap, _) = render(&green, PixelFormat::Rgba32FPremul, &params(Pipeline::Auto)).unwrap();
    let expected = p3_green().convert_to(ColorSpace::Srgb).to_premul();
    let pixel = pixmap.pixel_f32(5, 5).unwrap();
    assert!(close(pixel, expected), "{pixel:?} against {expected:?}");
    assert!(pixel[0] < 0.0 && pixel[2] < 0.0, "outside sRGB: {pixel:?}");
    assert!(pixel[1] > 1.0, "P3 green is greener than sRGB's: {pixel:?}");
}

#[test]
fn wide_gamut_gradient_stops_stay_wide_in_a_float_target() {
    let gradient = scene(|sb| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, p3_green()),
                ColorStop::new(1.0, p3_green()),
            ])
            .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(SIZE as f64, 0.0),
                stops,
                extend: Extend::Pad,
            },
            &square(0.0, 0.0, SIZE as f64, SIZE as f64),
        )
        .unwrap();
    });
    let (pixmap, _) = render(
        &gradient,
        PixelFormat::Rgba32FPremul,
        &params(Pipeline::F32),
    )
    .unwrap();
    let expected = p3_green().convert_to(ColorSpace::Srgb).to_premul();
    let pixel = pixmap.pixel_f32(16, 16).unwrap();
    assert!(
        pixel
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 1e-4),
        "{pixel:?} against {expected:?}"
    );
}

#[test]
fn into_an_8_bit_target_wide_gamut_clamps_once_at_the_end() {
    let green = scene(|sb| fill_all(sb, p3_green()));
    let (f32_render, stats) =
        render(&green, PixelFormat::Rgba8Premul, &params(Pipeline::Auto)).unwrap();
    assert_eq!(stats.pipeline, Pipeline::F32);
    let (u8_render, _) = render(&green, PixelFormat::Rgba8Premul, &params(Pipeline::U8)).unwrap();
    // Opaque, so both clamp the same colour into sRGB: pure green.
    assert_eq!(f32_render.pixel(3, 3), Some([0, 255, 0, 255]));
    assert_eq!(f32_render.data(), u8_render.data());
}

#[test]
fn bgra_targets_get_the_same_picture_from_the_f32_pipeline() {
    let busy = scene(|sb| {
        fill(
            sb,
            Color::from_srgb8(250, 120, 10, 255),
            2.0,
            2.0,
            30.0,
            18.5,
        );
        fill(
            sb,
            Color::from_srgb8(10, 90, 250, 140),
            9.3,
            6.0,
            25.0,
            30.0,
        );
    });
    let (rgba, _) = render(&busy, PixelFormat::Rgba8Premul, &params(Pipeline::F32)).unwrap();
    let (bgra, _) = render(&busy, PixelFormat::Bgra8Premul, &params(Pipeline::F32)).unwrap();
    for (a, b) in rgba.data().chunks(4).zip(bgra.data().chunks(4)) {
        assert_eq!([a[0], a[1], a[2], a[3]], [b[2], b[1], b[0], b[3]]);
    }
}

// --------------------------------------------------------------- layers

#[test]
fn nested_group_opacity_multiplies_exactly_in_f32() {
    // Black at half of half over white: exactly 0.75 linear, where the u8
    // pipeline rounds each layer to a byte.
    let nested = scene(|sb| {
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap();
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap();
        fill_all(sb, Color::BLACK);
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
    });
    let (pixmap, stats) =
        render(&nested, PixelFormat::Rgba32FPremul, &params(Pipeline::F32)).unwrap();
    assert_eq!(stats.layers_composited, 2);
    assert_eq!(pixmap.pixel_f32(10, 10), Some([0.75, 0.75, 0.75, 1.0]));
}

#[test]
fn f32_is_closer_to_exact_after_many_translucent_coats() {
    // Forty coats of 5% black: white × 0.95⁴⁰ in linear light. The u8
    // pipeline rounds every coat; the f32 one only the last.
    let coats = scene(|sb| {
        for _ in 0..40 {
            fill_all(sb, Color::from_rgba_f32(0.0, 0.0, 0.0, 0.05));
        }
    });
    let exact = 0.95f32.powi(40);
    let (float, _) = render(&coats, PixelFormat::Rgba32FPremul, &params(Pipeline::F32)).unwrap();
    let float_error = (float.pixel_f32(0, 0).unwrap()[0] - exact).abs();
    assert!(float_error < 1e-5, "f32 is off by {float_error}");
    let (bytes, _) = render(&coats, PixelFormat::Rgba8Premul, &params(Pipeline::U8)).unwrap();
    let u8_value = otf_2d_engine_color::srgb8_to_linear(bytes.pixel(0, 0).unwrap()[0]);
    assert!((u8_value - exact).abs() > float_error);
}

// --------------------------------------------------------------- images

#[test]
fn images_draw_into_a_float_target_and_a_float_pixmap_is_not_an_image() {
    let texels: Vec<u8> = [[255, 0, 0, 255], [0, 0, 255, 255]].concat();
    let views = [ImageView::new(&texels, 2, 1, PixelFormat::Rgba8Premul)];
    let image = scene(|sb| {
        sb.draw_image(
            ImageRef::new(0),
            Affine::scale(16.0),
            Sampling::Nearest,
            1.0,
        )
        .unwrap();
    });
    let mut setup = params(Pipeline::F32);
    setup.images = Some(&views);
    let (pixmap, _) = render(&image, PixelFormat::Rgba32FPremul, &setup).unwrap();
    assert_eq!(pixmap.pixel_f32(4, 4), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(pixmap.pixel_f32(20, 4), Some([0.0, 0.0, 1.0, 1.0]));

    let float = Pixmap::new(2, 1, PixelFormat::Rgba32FPremul);
    let views = [float.as_image()];
    setup.images = Some(&views);
    assert_eq!(
        render(&image, PixelFormat::Rgba8Premul, &setup).err(),
        Some(RenderError::InvalidImage {
            image: ImageRef::new(0),
            error: ImageError::FloatFormat,
        })
    );
}

// ------------------------------------------------------------ invariants

fn busy_scene() -> Scene {
    scene(|sb| {
        fill_all(sb, p3_green());
        for i in 0..6 {
            let at = i as f64 * 4.0;
            fill(
                sb,
                Color::from_srgb8(40 * i, 200 - 30 * i, 90, 160),
                at,
                at * 0.5,
                at + 9.7,
                at + 13.3,
            );
        }
        sb.push_layer(
            BlendMode::SrcOver,
            0.6,
            Affine::IDENTITY,
            Some(
                &PathBuilder::new()
                    .circle(Point::new(16.0, 16.0), 11.0)
                    .build(),
            ),
        )
        .unwrap();
        fill(sb, Color::BLACK, 3.0, 3.0, 29.0, 29.0);
        sb.pop_layer().unwrap();
    })
}

#[test]
fn threads_and_kernels_do_not_change_an_f32_render() {
    let busy = busy_scene();
    for format in [PixelFormat::Rgba8Premul, PixelFormat::Rgba32FPremul] {
        let mut reference = params(Pipeline::F32);
        reference.simd = Simd::Scalar;
        let (reference, _) = render(&busy, format, &reference).unwrap();
        for threads in [1usize, 2, 4, 8] {
            let pool = ScopedPool::new(threads);
            for simd in [Simd::Scalar, Simd::detect()] {
                let mut setup = params(Pipeline::F32);
                setup.simd = simd;
                setup.threads = Some(&pool as &dyn ThreadPool);
                let (image, _) = render(&busy, format, &setup).unwrap();
                assert!(
                    image.data() == reference.data(),
                    "{format:?}: {threads} threads with {simd:?} differ"
                );
            }
        }
    }
}

#[test]
fn a_steady_state_f32_frame_allocates_nothing() {
    let busy = busy_scene();
    for format in [PixelFormat::Rgba8Premul, PixelFormat::Rgba32FPremul] {
        let mut pixmap = Pixmap::new(SIZE, SIZE, format);
        let setup = params(Pipeline::F32);
        let mut renderer = CpuRenderer::new();
        renderer
            .render(&busy, &mut pixmap.as_target(), &setup)
            .unwrap();
        let (_, counters) = measure(|| {
            renderer
                .render(&busy, &mut pixmap.as_target(), &setup)
                .unwrap()
        });
        assert_eq!(
            counters.allocations, 0,
            "{format:?} allocated in steady state"
        );
    }
}

#[test]
fn a_float_target_clears_to_the_unclamped_base_colour() {
    let mut setup = params(Pipeline::F32);
    setup.base_color = p3_green();
    let (pixmap, _) = render(&Scene::new(), PixelFormat::Rgba32FPremul, &setup).unwrap();
    let expected = p3_green().convert_to(ColorSpace::Srgb).to_premul();
    assert!(close(pixmap.pixel_f32(0, 0).unwrap(), expected));
}

#[test]
fn the_backend_reports_the_f32_pipeline() {
    use otf_2d_engine_cpu::RasterBackend;
    assert!(
        otf_2d_engine_cpu::CpuBackend::new()
            .capabilities()
            .f32_pipeline
    );
}

#[test]
fn bad_inputs_do_not_panic_the_f32_pipeline() {
    // Colours as far out as a finite f32 goes, and nothing at all. A NaN
    // colour never gets this far: the scene refuses to encode it.
    let hostile = scene(|sb| {
        fill_all(sb, Color::from_rgba_f32(f32::MAX, -f32::MAX, 1e-30, 0.5));
        fill_all(
            sb,
            Color::from_rgba_f32_in(4.0, -3.0, 0.0, 1.0, ColorSpace::Rec2020),
        );
    });
    for format in [PixelFormat::Rgba8Premul, PixelFormat::Rgba32FPremul] {
        let _ = render(&hostile, format, &params(Pipeline::F32));
    }
    let _ = render(
        &Scene::new(),
        PixelFormat::Rgba32FPremul,
        &params(Pipeline::F32),
    );
    // An f32 render into 8 bits is a well-formed 8-bit picture.
    let (pixmap, _) = render(&hostile, PixelFormat::Rgba8Premul, &params(Pipeline::F32)).unwrap();
    for pixel in pixmap.data().chunks(4) {
        assert!(pixel[..3].iter().all(|&c| c <= pixel[3]) || pixel[3] == 255);
    }
}
