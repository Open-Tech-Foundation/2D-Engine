//! Path clipping end to end (T3.5).
//!
//! A rectangular clip folds into the geometry; anything else becomes a
//! coverage mask that stage 6 multiplies in. These tests check the
//! intersection against geometry worked out on paper, that rect clips never
//! build a mask, and that masks cost no allocation once warm.

mod support;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams, RenderStats};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_raster::{Simd, ThreadPool};
use otf_2d_engine_scene::{ColorStop, Extend, FillRule, Paint, Scene, SceneBuilder, StrokeStyle};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::pool::ScopedPool;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const SIZE: u32 = 96;
const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [206, 68, 44, 255];

fn red() -> Paint {
    Paint::Solid(Color::from_srgb8(206, 68, 44, 255).into())
}

struct Render {
    width: u32,
    data: Vec<u8>,
    stats: RenderStats,
}

impl Render {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.width + x) as usize * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
}

fn render_with(
    threads: Option<&dyn ThreadPool>,
    simd: Simd,
    build: impl FnOnce(&mut SceneBuilder<'_>),
) -> Render {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    params.threads = threads;
    params.simd = simd;
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
        .expect("u8 and f32 agree");
    Render {
        width: SIZE,
        data: pixmap.into_data(),
        stats,
    }
}

fn render(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Render {
    render_with(None, Simd::detect(), build)
}

fn circle(cx: f64, cy: f64, r: f64) -> Path {
    PathBuilder::new().circle(Point::new(cx, cy), r).build()
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    PathBuilder::new().rect(Rect::new(x0, y0, x1, y1)).build()
}

/// The same rectangle as four lines, which the resolver cannot recognise as
/// a rect and so must clip with a mask.
fn rect_as_polygon(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(Point::new(x0, y0));
    b.line_to(Point::new(x1, y0));
    b.line_to(Point::new(x1, y1));
    b.line_to(Point::new(x0, y1));
    b.close();
    b.build()
}

fn clip(sb: &mut SceneBuilder<'_>, path: &Path) {
    clip_under(sb, Affine::IDENTITY, path);
}

fn clip_under(sb: &mut SceneBuilder<'_>, transform: Affine, path: &Path) {
    sb.push_layer(BlendMode::SrcOver, 1.0, transform, Some(path))
        .expect("push");
}

fn fill_all(sb: &mut SceneBuilder<'_>) {
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &red(),
        &rect(0.0, 0.0, SIZE as f64, SIZE as f64),
    )
    .expect("fill");
}

/// Coverage of the red over white at a pixel, in `[0, 1]`, recovered in
/// linear light as the blend made it.
fn coverage(image: &Render, x: u32, y: u32) -> f64 {
    let decode = |byte: u8| otf_2d_engine_color::srgb8_to_linear(byte) as f64;
    let [r, g, _, _] = image.at(x, y);
    // Green separates red from white best: 68 against 255.
    let _ = r;
    (decode(255) - decode(g)) / (decode(255) - decode(RED[1]))
}

fn total_coverage(image: &Render) -> f64 {
    let mut sum = 0.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            sum += coverage(image, x, y);
        }
    }
    sum
}

#[test]
fn a_circle_clip_paints_the_circle() {
    let image = render(|sb| {
        clip(sb, &circle(48.0, 48.0, 30.0));
        fill_all(sb);
        sb.pop_layer().unwrap();
    });
    // Chords lie inside the arc, so the mask loses at most
    // (2/3)·perimeter·tolerance to flattening and never gains; its edge
    // antialiasing conserves the rest.
    let area = total_coverage(&image);
    let expected = core::f64::consts::PI * 900.0;
    let bound =
        (2.0 / 3.0) * core::f64::consts::TAU * 30.0 * otf_2d_engine_raster::DEFAULT_TOLERANCE;
    let deficit = expected - area;
    assert!(
        (-0.5..=bound).contains(&deficit),
        "clipped area {area}, circle {expected}, bound {bound}"
    );
    assert_eq!(image.at(48, 48), RED);
    assert_eq!(image.at(48, 19), RED, "just inside the top");
    assert_eq!(image.at(48, 16), WHITE, "just outside the top");
    assert_eq!(
        image.at(20, 20),
        WHITE,
        "the bounding box corner is outside"
    );
    assert_eq!(image.stats.clip_masks, 1);
    assert_eq!(image.stats.draws_masked, 1);
}

#[test]
fn four_nested_path_clips_intersect() {
    // Four discs of radius 30 about the corners of a 20-pixel square; the
    // pixels painted are exactly those inside all four.
    let centres = [(38.0, 38.0), (58.0, 38.0), (58.0, 58.0), (38.0, 58.0)];
    let image = render(|sb| {
        for &(cx, cy) in &centres {
            clip(sb, &circle(cx, cy, 30.0));
        }
        fill_all(sb);
        for _ in 0..4 {
            sb.pop_layer().unwrap();
        }
    });
    let mut inside = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            // Signed distance to the nearest disc edge, negative inside all.
            let worst = centres
                .iter()
                .map(|&(cx, cy)| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - 30.0)
                .fold(f64::MIN, f64::max);
            if worst < -1.0 {
                assert_eq!(image.at(x, y), RED, "({x}, {y}) is inside all four");
                inside += 1;
            } else if worst > 1.0 {
                assert_eq!(image.at(x, y), WHITE, "({x}, {y}) is outside one");
            }
        }
    }
    assert!(inside > 500, "the intersection is not empty: {inside}");
    assert_eq!(image.stats.clip_masks, 1, "one mask, all four paths in it");
}

#[test]
fn nested_clips_mix_rects_and_paths() {
    // A rect clip, a path clip, another rect clip, another path clip: the
    // rects narrow the mask's rectangle, the paths fill it.
    let image = render(|sb| {
        clip(sb, &rect(10.0, 10.0, 80.0, 80.0));
        clip(sb, &circle(48.0, 48.0, 36.0));
        clip(sb, &rect(0.0, 30.0, 96.0, 96.0));
        clip(sb, &rect_as_polygon(20.0, 0.0, 60.0, 96.0));
        fill_all(sb);
        for _ in 0..4 {
            sb.pop_layer().unwrap();
        }
    });
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            let in_circle = ((px - 48.0).powi(2) + (py - 48.0).powi(2)).sqrt();
            let inside = (10.0..80.0).contains(&px)
                && (30.0..80.0).contains(&py)
                && (20.0..60.0).contains(&px)
                && in_circle < 35.0;
            let outside = !(10.0..80.0).contains(&px)
                || !(30.0..80.0).contains(&py)
                || !(20.0..60.0).contains(&px)
                || in_circle > 37.0;
            if inside {
                assert_eq!(image.at(x, y), RED, "({x}, {y})");
            } else if outside {
                assert_eq!(image.at(x, y), WHITE, "({x}, {y})");
            }
        }
    }
}

#[test]
fn rect_clips_take_the_fast_path_and_build_no_mask() {
    let image = render(|sb| {
        clip(sb, &rect(12.0, 12.0, 72.0, 84.0));
        clip_under(sb, Affine::scale(0.5), &rect(48.0, 12.0, 168.0, 120.0));
        clip_under(
            sb,
            Affine::translate(Vec2::new(3.0, 0.0)),
            &rect(20.0, 6.0, 80.0, 60.0),
        );
        // A quarter turn keeps a rect a rect — written exactly, since
        // `cos(π/2)` is not zero in floating point.
        clip_under(
            sb,
            Affine::new([0.0, 1.0, -1.0, 0.0, 96.0, 0.0]),
            &rect(0.0, 0.0, 96.0, 96.0),
        );
        fill_all(sb);
        fill_all(sb);
        for _ in 0..4 {
            sb.pop_layer().unwrap();
        }
    });
    assert_eq!(image.stats.clip_masks, 0);
    assert_eq!(image.stats.draws_masked, 0);
    assert_eq!(image.stats.draws_resolved, 2);
    assert_eq!(image.at(30, 30), RED);
    assert_eq!(image.at(20, 30), WHITE);
}

#[test]
fn a_rotated_rect_clip_needs_a_mask_and_keeps_its_area() {
    let image = render(|sb| {
        clip_under(
            sb,
            Affine::rotate_about(0.5, Point::new(48.0, 48.0)),
            &rect(28.0, 33.0, 68.0, 63.0),
        );
        fill_all(sb);
        sb.pop_layer().unwrap();
    });
    assert_eq!(image.stats.clip_masks, 1);
    let area = total_coverage(&image);
    assert!(
        (area - 1200.0).abs() < 1.5,
        "rotated 40×30 clip covers {area}"
    );
}

#[test]
fn a_path_clip_matches_the_rect_clip_it_draws() {
    // A rectangle spelled as lines goes through the mask, the same rectangle
    // as a rect through the geometry. Fractional edges make both antialias,
    // and for a draw that covers the whole clip they must agree to the byte.
    let draw = |path: Path| {
        render(move |sb| {
            clip(sb, &path);
            fill_all(sb);
            sb.pop_layer().unwrap();
        })
    };
    let fast = draw(rect(10.25, 20.5, 70.75, 61.125));
    let masked = draw(rect_as_polygon(10.25, 20.5, 70.75, 61.125));
    assert_eq!(fast.stats.clip_masks, 0);
    assert_eq!(masked.stats.clip_masks, 1);
    assert!(
        fast.data == masked.data,
        "the mask antialiases its edge differently"
    );
}

#[test]
fn clip_paths_fill_non_zero() {
    // A pentagram wound one way: non-zero keeps the centre, even-odd would
    // punch it out.
    let mut b = PathBuilder::new();
    for index in 0..5 {
        let angle =
            (index * 2) as f64 * core::f64::consts::TAU / 5.0 - core::f64::consts::FRAC_PI_2;
        let p = Point::new(48.0 + 40.0 * angle.cos(), 48.0 + 40.0 * angle.sin());
        if index == 0 {
            b.move_to(p);
        } else {
            b.line_to(p);
        }
    }
    b.close();
    let star = b.build();
    let image = render(|sb| {
        clip(sb, &star);
        fill_all(sb);
        sb.pop_layer().unwrap();
    });
    assert_eq!(
        image.at(48, 48),
        RED,
        "the centre of the star is clipped in"
    );
    assert_eq!(image.at(48, 12), RED, "the top point");
    assert_eq!(image.at(10, 10), WHITE);
}

#[test]
fn draws_under_one_clip_share_its_mask_and_siblings_get_their_own() {
    let image = render(|sb| {
        clip(sb, &circle(30.0, 30.0, 20.0));
        fill_all(sb);
        fill_all(sb);
        fill_all(sb);
        sb.pop_layer().unwrap();
        clip(sb, &circle(66.0, 66.0, 20.0));
        fill_all(sb);
        sb.pop_layer().unwrap();
        // Unclipped again: no mask.
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &red(),
            &rect(0.0, 90.0, 4.0, 96.0),
        )
        .unwrap();
    });
    assert_eq!(image.stats.clip_masks, 2);
    assert_eq!(image.stats.draws_masked, 4);
    assert_eq!(image.stats.draws_resolved, 5);
    assert_eq!(image.at(30, 30), RED);
    assert_eq!(image.at(66, 66), RED);
    assert_eq!(image.at(66, 30), WHITE);
    assert_eq!(image.at(1, 93), RED);
}

#[test]
fn a_clip_follows_its_layer_transform_and_the_draw_its_own() {
    // The clip is a disc of radius 10 scaled by three about the centre; the
    // draw is a bar under a different transform. The result is their
    // intersection in device space.
    let image = render(|sb| {
        clip_under(
            sb,
            Affine::translate(Vec2::new(-16.0, -16.0)).then(Affine::scale(3.0)),
            &circle(16.0 + 16.0, 16.0 + 16.0, 10.0),
        );
        sb.fill(
            FillRule::NonZero,
            Affine::translate(Vec2::new(0.0, 40.0)),
            &red(),
            &rect(0.0, 0.0, 96.0, 16.0),
        )
        .unwrap();
        sb.pop_layer().unwrap();
    });
    // The disc is at (48, 48), radius 30; the bar spans y 40..56.
    assert_eq!(image.at(48, 45), RED);
    assert_eq!(image.at(20, 50), RED);
    assert_eq!(image.at(15, 50), WHITE, "left of the disc");
    assert_eq!(image.at(48, 30), WHITE, "above the bar");
}

#[test]
fn clips_apply_to_strokes_and_gradients() {
    let image = render(|sb| {
        clip(sb, &circle(48.0, 48.0, 24.0));
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(0, 0, 0, 255)),
                ColorStop::new(1.0, Color::from_srgb8(0, 0, 0, 255)),
            ])
            .unwrap();
        let paint = Paint::LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(96.0, 0.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 48.0, 96.0),
        )
        .unwrap();
        let mut line = PathBuilder::new();
        line.move_to(Point::new(0.0, 70.0));
        line.line_to(Point::new(96.0, 70.0));
        sb.stroke(
            &StrokeStyle::new(4.0),
            Affine::IDENTITY,
            &red(),
            &line.build(),
        )
        .unwrap();
        sb.pop_layer().unwrap();
    });
    assert_eq!(image.stats.draws_masked, 2);
    assert_eq!(image.at(40, 48), [0, 0, 0, 255], "gradient inside");
    assert_eq!(image.at(10, 48), WHITE, "gradient clipped");
    assert_eq!(image.at(48, 70), RED, "stroke inside");
    assert_eq!(image.at(10, 70), WHITE, "stroke clipped");
}

#[test]
fn an_empty_or_offscreen_clip_paints_nothing() {
    let mut line = PathBuilder::new();
    line.move_to(Point::new(10.0, 10.0));
    line.line_to(Point::new(80.0, 80.0));
    let line = line.build();
    for path in [line, circle(300.0, 300.0, 20.0), circle(48.0, 48.0, 0.0)] {
        let image = render(|sb| {
            clip(sb, &path);
            fill_all(sb);
            sb.pop_layer().unwrap();
        });
        assert!(
            image.data.chunks(4).all(|p| p == WHITE),
            "{path:?} let paint through"
        );
    }
}

fn busy_scene(sb: &mut SceneBuilder<'_>) {
    clip_under(
        sb,
        Affine::rotate_about(0.4, Point::new(48.0, 48.0)),
        &rect(14.0, 20.0, 82.0, 76.0),
    );
    clip(sb, &circle(52.0, 44.0, 34.0));
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
            ColorStop::new(1.0, Color::from_srgb8(24, 42, 96, 180)),
        ])
        .unwrap();
    let paint = Paint::RadialGradient {
        center: Point::new(40.0, 40.0),
        radius: 30.0,
        focal: None,
        stops,
        extend: Extend::Reflect,
    };
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &paint,
        &circle(48.0, 48.0, 44.0),
    )
    .unwrap();
    let mut wave = PathBuilder::new();
    wave.move_to(Point::new(0.0, 60.0));
    wave.curve_to(
        Point::new(30.0, 20.0),
        Point::new(60.0, 100.0),
        Point::new(96.0, 40.0),
    );
    sb.stroke(
        &StrokeStyle::new(7.0),
        Affine::IDENTITY,
        &Paint::Solid(Color::from_srgb8(250, 220, 90, 200).into()),
        &wave.build(),
    )
    .unwrap();
    sb.pop_layer().unwrap();
    sb.pop_layer().unwrap();
}

#[test]
fn threads_and_simd_choices_do_not_change_a_masked_byte() {
    let reference = render_with(None, Simd::Scalar, busy_scene);
    assert_eq!(reference.stats.draws_masked, 2);
    for threads in [1usize, 2, 4, 8] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let image = render_with(Some(&pool), simd, busy_scene);
            assert!(
                image.data == reference.data,
                "{threads} threads with {simd:?} differs from one thread scalar"
            );
        }
    }
}

#[test]
fn a_steady_state_clipped_frame_allocates_nothing() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        busy_scene(&mut sb);
        sb.finish().unwrap();
    }
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    let mut renderer = CpuRenderer::new();

    let (_, first) = measure(|| {
        renderer
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let (stats, second) = measure(|| {
        renderer
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert_eq!(stats.clip_masks, 1);
    assert_eq!(
        second.acquisitions(),
        0,
        "I-9: a steady-state clipped frame allocated ({second:?})"
    );
}
