//! Layers end to end (T3.7, D-86).
//!
//! A layer with group opacity is drawn into a buffer sized to its own bounds
//! and composited down when it closes; at full opacity it needs no buffer.
//! The tests state what that must mean: the group fades as one (overlaps do
//! not show through each other), nested opacities multiply, a layer at full
//! opacity is byte-identical to no layer, a small layer on a large surface
//! allocates for its own size, and the buffer's position changes nothing a
//! draw inside it paints beyond rounding.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{
    CpuRenderer, ImageSource, ImageView, PixelFormat, Pixmap, RenderParams, RenderStats, Simd,
    ThreadPool,
};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    ColorStop, Extend, FillRule, ImageRef, Paint, Sampling, Scene, SceneBuilder, StrokeStyle,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{accent, ink, rect, render_case, star};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const SIZE: u32 = 96;

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

fn layer(sb: &mut SceneBuilder<'_>, alpha: f32, clip: Option<&otf_2d_engine_geom::Path>) {
    sb.push_layer(BlendMode::SrcOver, alpha, Affine::IDENTITY, clip)
        .expect("push");
}

fn pop(sb: &mut SceneBuilder<'_>) {
    sb.pop_layer().expect("pop");
}

fn fill(sb: &mut SceneBuilder<'_>, paint: &Paint, path: &otf_2d_engine_geom::Path) {
    sb.fill(FillRule::NonZero, Affine::IDENTITY, paint, path)
        .expect("fill");
}

fn solid(r: u8, g: u8, b: u8, a: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(r, g, b, a).into())
}

/// A 16×16 opaque picture for the cases that draw an image.
fn picture() -> Vec<u8> {
    let mut bytes = Vec::new();
    for y in 0..16u32 {
        for x in 0..16u32 {
            bytes.extend([(x * 16) as u8, (y * 16) as u8, 200, 255]);
        }
    }
    bytes
}

struct Render {
    width: u32,
    data: Vec<u8>,
    stats: RenderStats,
}

impl Render {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        self.data[i..i + 4].try_into().unwrap()
    }
}

fn render_with(
    width: u32,
    height: u32,
    base: Color,
    threads: Option<&dyn ThreadPool>,
    simd: Simd,
    scene: &Scene,
) -> Render {
    let bytes = picture();
    let views = [ImageView::new(&bytes, 16, 16, PixelFormat::Rgba8Premul)];
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = base;
    params.threads = threads;
    params.simd = simd;
    params.images = Some(&views as &dyn ImageSource);
    let stats = CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    Render {
        width,
        data: pixmap.into_data(),
        stats,
    }
}

fn render(scene: &Scene) -> Render {
    render_with(SIZE, SIZE, Color::WHITE, None, Simd::detect(), scene)
}

// ------------------------------------------------------------ group opacity

#[test]
fn a_group_fades_as_one_so_its_overlaps_do_not_show_through() {
    // Red, then blue over half of it, in one layer at half opacity, over
    // white. The overlap is blue at half strength — the red under it is
    // gone, because the group was composited once. In linear light half of
    // white is 188.
    let grouped = render(&scene(|sb| {
        layer(sb, 0.5, None);
        fill(sb, &solid(255, 0, 0, 255), &rect(10.0, 10.0, 50.0, 50.0));
        fill(sb, &solid(0, 0, 255, 255), &rect(30.0, 10.0, 70.0, 50.0));
        pop(sb);
    }));
    assert_eq!(grouped.at(20, 20), [255, 188, 188, 255], "red alone");
    assert_eq!(grouped.at(40, 20), [188, 188, 255, 255], "the overlap");
    assert_eq!(grouped.at(60, 20), [188, 188, 255, 255], "blue alone");
    assert_eq!(grouped.at(80, 20), [255; 4], "outside");
    assert_eq!(grouped.stats.layers_composited, 1);

    // Each at half opacity on its own, the red does show through.
    let separate = render(&scene(|sb| {
        fill(sb, &solid(255, 0, 0, 128), &rect(10.0, 10.0, 50.0, 50.0));
        fill(sb, &solid(0, 0, 255, 128), &rect(30.0, 10.0, 70.0, 50.0));
    }));
    assert_ne!(separate.at(40, 20), grouped.at(40, 20));
}

#[test]
fn nested_opacities_multiply() {
    // White at 0.5 inside 0.5, over black: a quarter of the light, which is
    // sRGB 137. Each layer rounds to a byte once, so allow one code.
    let image = render_with(
        SIZE,
        SIZE,
        Color::BLACK,
        None,
        Simd::detect(),
        &scene(|sb| {
            layer(sb, 0.5, None);
            layer(sb, 0.5, None);
            fill(sb, &solid(255, 255, 255, 255), &rect(8.0, 8.0, 88.0, 88.0));
            pop(sb);
            pop(sb);
        }),
    );
    let pixel = image.at(48, 48);
    for channel in &pixel[..3] {
        assert!((*channel as i32 - 137).abs() <= 1, "{pixel:?}");
    }
    assert_eq!(pixel[3], 255);
    assert_eq!(image.stats.layers_composited, 2);
}

#[test]
fn a_layer_at_full_opacity_is_no_layer_at_all() {
    let content = |sb: &mut SceneBuilder<'_>| {
        fill(sb, &accent(), &star((48.0, 48.0), 40.0, 5));
        fill(sb, &solid(24, 42, 96, 160), &rect(20.5, 30.25, 80.0, 60.0));
    };
    let plain = render(&scene(content));
    let layered = render(&scene(|sb| {
        layer(sb, 1.0, None);
        content(sb);
        pop(sb);
    }));
    assert!(plain.data == layered.data);
    assert_eq!(layered.stats.layers_composited, 0);
}

#[test]
fn a_layer_faded_to_nothing_draws_nothing_inside_it() {
    let image = render(&scene(|sb| {
        fill(sb, &ink(), &rect(0.0, 0.0, 10.0, 10.0));
        layer(sb, 0.0, None);
        fill(sb, &accent(), &rect(0.0, 0.0, 96.0, 96.0));
        layer(sb, 0.5, None);
        fill(sb, &accent(), &rect(0.0, 0.0, 96.0, 96.0));
        pop(sb);
        pop(sb);
    }));
    assert_eq!(image.at(50, 50), [255; 4]);
    assert_eq!(image.at(5, 5), [24, 42, 96, 255]);
    assert_eq!(
        image.stats.draws_resolved, 1,
        "the faded draws were skipped"
    );
    assert_eq!(image.stats.layers_composited, 0);
}

#[test]
fn a_layer_with_nothing_inside_composites_nothing() {
    let image = render(&scene(|sb| {
        layer(sb, 0.5, None);
        pop(sb);
        layer(sb, 0.5, None);
        fill(sb, &accent(), &rect(200.0, 200.0, 300.0, 300.0));
        pop(sb);
    }));
    assert!(image.data.iter().all(|&byte| byte == 255));
    assert_eq!(image.stats.layers_composited, 0);
}

// ------------------------------------------------------------ the buffer's position

/// Every kind of draw inside a layer at `alpha`, and with `widen`, a speck
/// far off in the corner that stretches the layer's bounds — and so moves
/// the buffer's origin — without touching the pixels compared.
fn everything_inside(sb: &mut SceneBuilder<'_>, alpha: f32, widen: bool) {
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
            ColorStop::new(1.0, Color::from_srgb8(250, 220, 90, 200)),
        ])
        .expect("stops");
    layer(sb, alpha, None);
    if widen {
        fill(sb, &ink(), &rect(1.0, 1.0, 2.0, 2.0));
    }
    fill(sb, &accent(), &star((60.0, 60.0), 26.0, 5));
    let gradient = Paint::LinearGradient {
        start: Point::new(30.0, 30.0),
        end: Point::new(80.0, 70.0),
        stops,
        extend: Extend::Reflect,
    };
    sb.stroke(
        &StrokeStyle::new(5.0),
        Affine::rotate_about(0.3, Point::new(60.0, 60.0)),
        &gradient,
        &rect(36.5, 40.0, 84.0, 82.0),
    )
    .expect("stroke");
    sb.draw_image(
        ImageRef::new(0),
        Affine::scale(1.5).then(Affine::translate(Vec2::new(44.0, 52.0))),
        Sampling::Bilinear,
        0.8,
    )
    .expect("image");
    let disc = PathBuilder::new()
        .circle(Point::new(70.0, 70.0), 18.0)
        .build();
    layer(sb, 1.0, Some(&disc));
    fill(sb, &gradient, &rect(40.0, 40.0, 96.0, 96.0));
    pop(sb);
    pop(sb);
}

#[test]
fn where_the_buffer_starts_changes_nothing_beyond_rounding() {
    // Moving the buffer moves every coordinate inside it by whole pixels;
    // the only difference left is how a coordinate rounds to f32 at its new
    // magnitude, which is far below a code in all but a few edge pixels.
    let tight = render(&scene(|sb| everything_inside(sb, 0.6, false)));
    let wide = render(&scene(|sb| everything_inside(sb, 0.6, true)));
    let mut differing = 0;
    for y in 4..SIZE {
        for x in 4..SIZE {
            let (a, b) = (tight.at(x, y), wide.at(x, y));
            for channel in 0..4 {
                let difference = (a[channel] as i32 - b[channel] as i32).abs();
                assert!(difference <= 2, "({x}, {y}): {a:?} against {b:?}");
                if difference > 0 {
                    differing += 1;
                }
            }
        }
    }
    assert!(differing < 40, "{differing} channels differ");
    assert_eq!(
        tight.stats.clip_masks, 1,
        "the clip's mask is built in the buffer"
    );
}

#[test]
fn a_faded_layer_matches_fading_each_paint_within_a_code() {
    // One opaque draw in a layer at 0.6 against the same draw with the
    // opacity in its paint: the layer rounds to a byte once more, so the
    // two agree within a code or two — and an origin mistake would move
    // whole shapes.
    let shapes = [
        star((48.0, 48.0), 40.0, 5),
        PathBuilder::new()
            .circle(Point::new(50.25, 45.5), 30.0)
            .build(),
    ];
    for shape in &shapes {
        let layered = render(&scene(|sb| {
            layer(sb, 0.6, None);
            fill(sb, &solid(206, 68, 44, 255), shape);
            pop(sb);
        }));
        let direct = render(&scene(|sb| {
            fill(sb, &solid(206, 68, 44, 153), shape);
        }));
        for (a, b) in layered.data.iter().zip(&direct.data) {
            assert!((*a as i32 - *b as i32).abs() <= 2, "{a} against {b}");
        }
    }
    let image = |sb: &mut SceneBuilder<'_>, alpha| {
        sb.draw_image(
            ImageRef::new(0),
            Affine::scale(4.0)
                .then(Affine::rotate_about(0.4, Point::new(32.0, 32.0)))
                .then(Affine::translate(Vec2::new(14.0, 14.0))),
            Sampling::Bilinear,
            alpha,
        )
        .expect("image");
    };
    let layered = render(&scene(|sb| {
        layer(sb, 0.6, None);
        image(sb, 1.0);
        pop(sb);
    }));
    let direct = render(&scene(|sb| image(sb, 0.6)));
    for (a, b) in layered.data.iter().zip(&direct.data) {
        assert!((*a as i32 - *b as i32).abs() <= 2, "{a} against {b}");
    }
}

#[test]
fn a_layer_running_off_the_surface_is_cut_to_it() {
    let image = render(&scene(|sb| {
        layer(sb, 0.5, None);
        fill(sb, &solid(0, 0, 0, 255), &rect(-50.0, 60.0, 200.0, 300.0));
        pop(sb);
    }));
    assert_eq!(image.at(0, 95), [188, 188, 188, 255]);
    assert_eq!(image.at(95, 60), [188, 188, 188, 255]);
    assert_eq!(image.at(50, 59), [255; 4]);
}

#[test]
fn damage_redraws_a_layer_only_where_asked() {
    let layered = scene(|sb| {
        layer(sb, 0.5, None);
        fill(sb, &solid(0, 0, 0, 255), &rect(10.0, 10.0, 86.0, 86.0));
        pop(sb);
    });
    let full = render(&layered);
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    params.damage = Some(Rect::new(40.0, 40.0, 60.0, 60.0));
    let stats = CpuRenderer::new()
        .render(&layered, &mut pixmap.as_target(), &params)
        .expect("render");
    assert_eq!(stats.layers_composited, 1);
    for y in 40..60 {
        for x in 40..60 {
            assert_eq!(pixmap.pixel(x, y).unwrap(), full.at(x, y));
        }
    }
    assert_eq!(
        pixmap.pixel(20, 20).unwrap(),
        [255; 4],
        "outside the damage"
    );
}

// ------------------------------------------------------------ resources

#[test]
fn a_small_layer_on_a_4k_surface_allocates_for_its_own_size() {
    // T3.7's criterion: buffers are sized to the layer's resolved bounds,
    // never the surface. The 20×10 layer needs 800 bytes; the surface is
    // 33 million.
    const W: u32 = 3840;
    const H: u32 = 2160;
    let at = |alpha: f32| {
        scene(move |sb| {
            layer(sb, alpha, None);
            fill(sb, &ink(), &rect(1000.0, 700.0, 1020.0, 710.0));
            pop(sb);
        })
    };
    let first_frame_bytes = |scene: &Scene| {
        let mut pixmap = Pixmap::new(W, H, PixelFormat::Rgba8Premul);
        let params = RenderParams::new(W, H);
        let mut renderer = CpuRenderer::new();
        let (_, counters) = measure(|| {
            renderer
                .render(scene, &mut pixmap.as_target(), &params)
                .unwrap()
        });
        counters.bytes
    };
    let buffered = first_frame_bytes(&at(0.5));
    let unbuffered = first_frame_bytes(&at(1.0));
    eprintln!("first frame: {buffered} bytes with the buffer, {unbuffered} without");
    // Drawing into the buffer bins over its 20×10 pixels rather than the
    // surface, which saves more than the buffer costs; either way the
    // frame never pays for anything surface-sized.
    assert!(
        buffered <= unbuffered + 800 + 256,
        "the layer cost {} bytes more than drawing straight",
        buffered.saturating_sub(unbuffered)
    );
    assert!(
        buffered < (W as u64 * H as u64 * 4) / 100,
        "the frame allocated {buffered} bytes"
    );
}

/// Layers of every kind, nested, with clips and paints of every kind.
fn busy_scene(sb: &mut SceneBuilder<'_>) {
    fill(sb, &ink(), &rect(0.0, 40.0, 220.0, 80.0));
    for index in 0..3 {
        let x = 10.0 + index as f64 * 70.0;
        layer(sb, 0.35 + index as f32 * 0.2, None);
        fill(sb, &accent(), &star((x + 30.0, 50.0), 34.0, 5));
        sb.draw_image(
            ImageRef::new(0),
            Affine::scale(2.5).then(Affine::translate(Vec2::new(x + 6.0, 60.0))),
            Sampling::Nearest,
            1.0,
        )
        .expect("image");
        let disc = PathBuilder::new()
            .circle(Point::new(x + 30.0, 90.0), 24.0)
            .build();
        layer(sb, 1.0, Some(&disc));
        layer(sb, 0.5, None);
        fill(
            sb,
            &solid(30, 160, 90, 255),
            &rect(x, 70.0, x + 60.0, 120.0),
        );
        pop(sb);
        pop(sb);
        pop(sb);
    }
}

#[test]
fn threads_and_simd_choices_do_not_change_a_byte() {
    let busy = scene(busy_scene);
    let reference = render_with(220, 128, Color::WHITE, None, Simd::Scalar, &busy);
    for threads in [1usize, 2, 4, 8] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let image = render_with(220, 128, Color::WHITE, Some(&pool), simd, &busy);
            assert!(
                image.data == reference.data,
                "{threads} threads with {simd:?} differs from one thread scalar"
            );
        }
    }
    assert_eq!(reference.stats.layers_composited, 6);
}

#[test]
fn a_steady_state_layered_frame_allocates_nothing() {
    let busy = scene(busy_scene);
    let bytes = picture();
    let views = [ImageView::new(&bytes, 16, 16, PixelFormat::Rgba8Premul)];
    let mut pixmap = Pixmap::new(220, 128, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(220, 128);
    params.images = Some(&views);
    let mut renderer = CpuRenderer::new();
    let (_, first) = measure(|| {
        renderer
            .render(&busy, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let (_, second) = measure(|| {
        renderer
            .render(&busy, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert_eq!(
        second.acquisitions(),
        0,
        "a steady-state layered frame allocated"
    );
    assert!(renderer.memory_usage() > 0);
}

#[test]
fn bypassing_caches_changes_no_byte() {
    let busy = scene(busy_scene);
    let bytes = picture();
    let views = [ImageView::new(&bytes, 16, 16, PixelFormat::Rgba8Premul)];
    let outputs: Vec<Vec<u8>> = [false, true]
        .into_iter()
        .map(|bypass| {
            let mut pixmap = Pixmap::new(220, 128, PixelFormat::Rgba8Premul);
            let mut params = RenderParams::new(220, 128);
            params.bypass_caches = bypass;
            params.images = Some(&views);
            CpuRenderer::new()
                .render(&busy, &mut pixmap.as_target(), &params)
                .unwrap();
            pixmap.into_data()
        })
        .collect();
    assert!(outputs[0] == outputs[1]);
}

// ------------------------------------------------------------ golden cases

/// A case's name and builder, kept so the SVG round trip can read it.
type Case = (&'static str, fn(&mut SceneBuilder<'_>));

macro_rules! golden_cases {
    ($suite:expr, $cases:expr; $( $name:ident = $build:expr; )*) => {
        $(
            fn $name(_bypass_caches: bool) -> Result<Image, String> {
                render_case(SIZE, SIZE, $build)
            }
            $suite.register(GoldenCase::new(stringify!($name), $name));
            let build: fn(&mut SceneBuilder<'_>) = $build;
            $cases.push((stringify!($name), build));
        )*
    };
}

fn corpus() -> (GoldenSuite, Vec<Case>) {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    let mut cases: Vec<Case> = Vec::new();
    golden_cases! { suite, cases;
        layer_group_opacity = |sb: &mut SceneBuilder<'_>| {
            fill(sb, &ink(), &rect(0.0, 40.0, 96.0, 56.0));
            layer(sb, 0.55, None);
            fill(sb, &accent(), &star((40.0, 48.0), 34.0, 5));
            fill(sb, &solid(30, 160, 90, 255), &PathBuilder::new().circle(Point::new(62.0, 52.0), 24.0).build());
            pop(sb);
        };
        layer_nested_opacity = |sb: &mut SceneBuilder<'_>| {
            fill(sb, &ink(), &rect(0.0, 0.0, 48.0, 96.0));
            layer(sb, 0.8, None);
            fill(sb, &accent(), &rect(12.0, 12.0, 84.0, 84.0));
            layer(sb, 0.5, None);
            fill(sb, &solid(250, 220, 90, 255), &rect(24.0, 24.0, 72.0, 72.0));
            layer(sb, 0.5, None);
            fill(sb, &solid(30, 160, 90, 255), &rect(36.0, 36.0, 60.0, 60.0));
            pop(sb);
            pop(sb);
            pop(sb);
        };
        layer_opacity_under_a_path_clip = |sb: &mut SceneBuilder<'_>| {
            fill(sb, &ink(), &rect(0.0, 0.0, 96.0, 30.0));
            layer(sb, 0.6, Some(&star((48.0, 50.0), 44.0, 5)));
            fill(sb, &accent(), &rect(0.0, 0.0, 96.0, 96.0));
            fill(sb, &solid(30, 160, 90, 255), &rect(20.0, 40.0, 76.0, 60.0));
            pop(sb);
        };
        layer_opacity_inside_a_clip = |sb: &mut SceneBuilder<'_>| {
            let disc = PathBuilder::new().circle(Point::new(48.0, 48.0), 40.0).build();
            layer(sb, 1.0, Some(&disc));
            fill(sb, &ink(), &rect(0.0, 0.0, 96.0, 48.0));
            layer(sb, 0.5, None);
            fill(sb, &accent(), &rect(20.5, 20.5, 75.5, 75.5));
            pop(sb);
            pop(sb);
        };
        layer_opacity_with_a_transformed_stroke = |sb: &mut SceneBuilder<'_>| {
            fill(sb, &ink(), &rect(0.0, 60.0, 96.0, 96.0));
            sb.push_layer(BlendMode::SrcOver, 0.45, Affine::rotate_about(0.4, Point::new(48.0, 48.0)), None)
                .expect("push");
            sb.stroke(&StrokeStyle::new(9.0), Affine::rotate_about(0.4, Point::new(48.0, 48.0)), &accent(),
                &rect(18.0, 18.0, 78.0, 78.0)).expect("stroke");
            pop(sb);
        };
        layer_running_off_the_surface = |sb: &mut SceneBuilder<'_>| {
            fill(sb, &ink(), &rect(0.0, 0.0, 96.0, 48.0));
            layer(sb, 0.5, None);
            fill(sb, &accent(), &PathBuilder::new().circle(Point::new(90.0, 90.0), 50.0).build());
            pop(sb);
        };
    }
    (suite, cases)
}

#[test]
fn layer_golden_corpus() {
    let (suite, _) = corpus();
    assert_eq!(suite.len(), 6);
    suite.run_or_panic();
}

/// Every layer golden, written to SVG and rendered back, matches its own
/// render within the parity tolerance (`svg_round_trip`).
#[test]
fn the_layer_goldens_survive_svg() {
    let (_, cases) = corpus();
    for (name, build) in cases {
        let scene = svg_round_trip::pixel_scene(build);
        svg_round_trip::round_trip(&scene, SIZE, SIZE, &Default::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}
