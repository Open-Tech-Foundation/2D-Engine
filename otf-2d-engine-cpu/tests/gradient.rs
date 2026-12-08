//! Gradients end to end (T3.4).
//!
//! Each test states a value worked out on paper — the byte a pixel must hold —
//! and reads it back, rather than comparing against another renderer. The
//! interpolation rule is D-71: premultiplied, gamma-encoded sRGB, rounded to
//! the target byte, then composited in linear light.

mod support;

use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_raster::{Simd, ThreadPool};
use otf_2d_engine_scene::{ColorStop, Extend, FillRule, Paint, Scene, SceneBuilder, StrokeStyle};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::pool::ScopedPool;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const BLACK: Color = Color::BLACK;
const WHITE: Color = Color::WHITE;

fn srgb(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_srgb8(r, g, b, a)
}

/// A render of `build` at `width × height` over opaque white.
struct Render {
    width: u32,
    data: Vec<u8>,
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
    width: u32,
    height: u32,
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
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = WHITE;
    params.threads = threads;
    params.simd = simd;
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
        .expect("u8 and f32 agree");
    Render {
        width,
        data: pixmap.into_data(),
    }
}

fn render(width: u32, height: u32, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Render {
    render_with(width, height, None, Simd::detect(), build)
}

/// Fills the whole surface with a gradient whose stops are `stops`.
fn fill_with(
    sb: &mut SceneBuilder<'_>,
    width: f64,
    height: f64,
    stops: &[ColorStop],
    paint: impl FnOnce(otf_2d_engine_scene::StopsRef) -> Paint,
) {
    let stops = sb.intern_stops(stops).expect("stops");
    let rect = PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, width, height))
        .build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint(stops), &rect)
        .expect("fill");
}

fn linear(
    start: (f64, f64),
    end: (f64, f64),
    extend: Extend,
) -> impl FnOnce(otf_2d_engine_scene::StopsRef) -> Paint {
    move |stops| Paint::LinearGradient {
        start: Point::new(start.0, start.1),
        end: Point::new(end.0, end.1),
        stops,
        extend,
    }
}

fn black_to_white() -> [ColorStop; 2] {
    [ColorStop::new(0.0, BLACK), ColorStop::new(1.0, WHITE)]
}

#[test]
fn a_linear_gradient_interpolates_encoded_srgb_to_the_exact_byte() {
    // Across 256 columns, pixel x sits at t = (x + ½)/256, and an opaque
    // black-to-white gradient interpolated in encoded sRGB must hold exactly
    // round(255·t) there — the byte a browser writes. In linear light the
    // midpoint would be 188, not 128.
    let image = render(256, 4, |sb| {
        fill_with(
            sb,
            256.0,
            4.0,
            &black_to_white(),
            linear((0.0, 0.0), (256.0, 0.0), Extend::Pad),
        );
    });
    for x in 0..256u32 {
        let t = (x as f64 + 0.5) / 256.0;
        let expected = (255.0 * t).round() as u8;
        assert_eq!(
            image.at(x, 1),
            [expected, expected, expected, 255],
            "column {x}"
        );
    }
    assert_eq!(image.at(127, 0)[0], 127);
    assert_eq!(image.at(128, 0)[0], 128);
}

#[test]
fn interpolation_is_premultiplied_so_fading_out_leaves_no_fringe() {
    // Opaque red to fully transparent blue. Premultiplied, the transparent end
    // carries no blue at all, so halfway is half-strength pure red: over white
    // that is (255, 188, 188) — green and blue equal. Interpolating straight
    // colour would tint the middle purple.
    let stops = [
        ColorStop::new(0.0, srgb(255, 0, 0, 255)),
        ColorStop::new(1.0, srgb(0, 0, 255, 0)),
    ];
    let image = render(256, 2, |sb| {
        fill_with(
            sb,
            256.0,
            2.0,
            &stops,
            linear((0.0, 0.0), (256.0, 0.0), Extend::Pad),
        );
    });
    for x in [16u32, 64, 127, 128, 200, 250] {
        let [r, g, b, a] = image.at(x, 0);
        assert_eq!(r, 255, "column {x}");
        assert_eq!(g, b, "column {x} is tinted: {:?}", image.at(x, 0));
        assert_eq!(a, 255);
    }
    let [_, g, _, _] = image.at(128, 0);
    assert!(
        (186..=190).contains(&g),
        "the middle blends to {g}, wanted about 188"
    );
}

#[test]
fn pad_repeat_and_reflect_extend_the_gradient_as_named() {
    // The gradient spans the first 64 of 256 columns, so t reaches 4 at the
    // far edge.
    let draw = |extend| {
        render(256, 1, move |sb| {
            fill_with(
                sb,
                256.0,
                1.0,
                &black_to_white(),
                linear((0.0, 0.0), (64.0, 0.0), extend),
            );
        })
    };
    let pad = draw(Extend::Pad);
    let repeat = draw(Extend::Repeat);
    let reflect = draw(Extend::Reflect);
    for x in 64..256u32 {
        assert_eq!(
            pad.at(x, 0),
            [255, 255, 255, 255],
            "pad holds the last stop at {x}"
        );
    }
    for x in 0..64u32 {
        // Repeat starts over every 64 columns…
        assert_eq!(repeat.at(x + 64, 0), repeat.at(x, 0), "repeat at {x}");
        assert_eq!(repeat.at(x + 192, 0), repeat.at(x, 0), "repeat at {x}");
        // …and reflect runs back the other way on alternate periods.
        assert_eq!(reflect.at(127 - x, 0), reflect.at(x, 0), "reflect at {x}");
        assert_eq!(reflect.at(x + 128, 0), reflect.at(x, 0), "reflect at {x}");
    }
}

#[test]
fn a_hard_stop_is_a_clean_edge() {
    let red = srgb(255, 0, 0, 255);
    let blue = srgb(0, 0, 255, 255);
    let stops = [
        ColorStop::new(0.0, red),
        ColorStop::new(0.5, red),
        ColorStop::new(0.5, blue),
        ColorStop::new(1.0, blue),
    ];
    let image = render(64, 1, |sb| {
        fill_with(
            sb,
            64.0,
            1.0,
            &stops,
            linear((0.0, 0.0), (64.0, 0.0), Extend::Pad),
        );
    });
    for x in 0..32u32 {
        assert_eq!(image.at(x, 0), [255, 0, 0, 255], "column {x}");
    }
    for x in 32..64u32 {
        assert_eq!(image.at(x, 0), [0, 0, 255, 255], "column {x}");
    }
}

#[test]
fn stops_out_of_order_are_raised_not_sorted() {
    // CSS: a stop behind the one before it moves up to it. So 0.8 then 0.2 is
    // a hard edge at 0.8, not a gradient between the two the other way round.
    let red = srgb(255, 0, 0, 255);
    let blue = srgb(0, 0, 255, 255);
    let stops = [ColorStop::new(0.8, red), ColorStop::new(0.2, blue)];
    let image = render(100, 1, |sb| {
        fill_with(
            sb,
            100.0,
            1.0,
            &stops,
            linear((0.0, 0.0), (100.0, 0.0), Extend::Pad),
        );
    });
    assert_eq!(image.at(79, 0), [255, 0, 0, 255]);
    assert_eq!(image.at(80, 0), [0, 0, 255, 255]);
}

#[test]
fn a_radial_gradient_runs_from_its_centre_to_its_circle() {
    // Centred on a pixel corner, so the four pixels about it are equally far
    // out and mirror pixels are exactly mirror distances.
    let image = render(64, 64, |sb| {
        fill_with(sb, 64.0, 64.0, &black_to_white(), |stops| {
            Paint::RadialGradient {
                center: Point::new(32.0, 32.0),
                radius: 24.0,
                focal: None,
                stops,
                extend: Extend::Pad,
            }
        });
    });
    // Pixel (32, 32) has its centre √½ from the centre: t = 0.0295.
    assert_eq!(
        image.at(32, 32)[0],
        (255.0 * (0.5f64.sqrt() / 24.0)).round() as u8
    );
    for (dx, dy) in [(3u32, 0u32), (7, 5), (12, 19)] {
        let reference = image.at(32 + dx, 32 + dy);
        assert_eq!(image.at(31 - dx, 32 + dy), reference);
        assert_eq!(image.at(32 + dx, 31 - dy), reference);
        assert_eq!(image.at(31 - dx, 31 - dy), reference);
    }
    // Past the radius, pad holds white.
    assert_eq!(image.at(60, 32), [255, 255, 255, 255]);
    assert_eq!(image.at(2, 2), [255, 255, 255, 255]);
}

#[test]
fn a_focal_point_moves_where_the_gradient_starts() {
    let image = render(64, 64, |sb| {
        fill_with(sb, 64.0, 64.0, &black_to_white(), |stops| {
            Paint::RadialGradient {
                center: Point::new(32.0, 32.0),
                radius: 24.0,
                focal: Some(Point::new(20.5, 32.5)),
                stops,
                extend: Extend::Pad,
            }
        });
    });
    // The focal point is a pixel centre: t = 0 exactly, so black.
    assert_eq!(image.at(20, 32), [0, 0, 0, 255]);
    // The circle is unmoved: a point just inside it on the far side is
    // nearly white, the same point on the near side too.
    assert!(image.at(55, 32)[0] > 240, "{:?}", image.at(55, 32));
    assert!(image.at(8, 32)[0] > 240, "{:?}", image.at(8, 32));
    // Halfway along each side differs: the near side is compressed.
    assert!(image.at(14, 32)[0] > image.at(26, 32)[0]);
}

#[test]
fn a_gradient_with_no_extent_paints_its_last_stop() {
    let stops = [
        ColorStop::new(0.0, srgb(255, 0, 0, 255)),
        ColorStop::new(1.0, srgb(0, 128, 0, 255)),
    ];
    let linear_image = render(16, 16, |sb| {
        fill_with(
            sb,
            16.0,
            16.0,
            &stops,
            linear((5.0, 5.0), (5.0, 5.0), Extend::Repeat),
        );
    });
    let radial_image = render(16, 16, |sb| {
        fill_with(sb, 16.0, 16.0, &stops, |stops| Paint::RadialGradient {
            center: Point::new(8.0, 8.0),
            radius: 0.0,
            focal: None,
            stops,
            extend: Extend::Pad,
        });
    });
    for image in [&linear_image, &radial_image] {
        assert_eq!(image.at(0, 0), [0, 128, 0, 255]);
        assert_eq!(image.at(15, 15), [0, 128, 0, 255]);
    }
}

#[test]
fn the_gradient_is_carried_by_the_draw_transform() {
    // A gradient over 0..16 drawn scaled by four is the gradient over 0..64
    // drawn plainly. Four is a power of two, so the inverse is exact and the
    // two must agree to the byte.
    let scaled = render(64, 4, |sb| {
        let stops = sb.intern_stops(&black_to_white()).unwrap();
        let rect = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 16.0, 1.0))
            .build();
        let paint = linear((0.0, 0.0), (16.0, 0.0), Extend::Pad)(stops);
        sb.fill(FillRule::NonZero, Affine::scale(4.0), &paint, &rect)
            .unwrap();
    });
    let plain = render(64, 4, |sb| {
        fill_with(
            sb,
            64.0,
            4.0,
            &black_to_white(),
            linear((0.0, 0.0), (64.0, 0.0), Extend::Pad),
        );
    });
    for x in 0..64u32 {
        assert_eq!(scaled.at(x, 1), plain.at(x, 1), "column {x}");
    }
}

#[test]
fn a_stroke_takes_a_gradient_too() {
    let image = render(64, 16, |sb| {
        let stops = sb.intern_stops(&black_to_white()).unwrap();
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, 8.0));
        b.line_to(Point::new(64.0, 8.0));
        let paint = linear((0.0, 0.0), (64.0, 0.0), Extend::Pad)(stops);
        sb.stroke(&StrokeStyle::new(4.0), Affine::IDENTITY, &paint, &b.build())
            .unwrap();
    });
    assert_eq!(image.at(0, 8)[0], 2);
    assert_eq!(image.at(63, 8)[0], 253);
    assert_eq!(image.at(32, 0), [255, 255, 255, 255], "outside the stroke");
}

fn busy_scene(sb: &mut SceneBuilder<'_>) {
    let stops = sb
        .intern_stops(&[
            ColorStop::new(0.0, srgb(206, 68, 44, 255)),
            ColorStop::new(0.4, srgb(24, 42, 96, 200)),
            ColorStop::new(1.0, srgb(250, 220, 90, 255)),
        ])
        .unwrap();
    for (index, extend) in [Extend::Pad, Extend::Repeat, Extend::Reflect]
        .into_iter()
        .enumerate()
    {
        let x = 10.0 + index as f64 * 70.0;
        let circle = PathBuilder::new()
            .circle(Point::new(x + 30.0, 60.0), 34.0)
            .build();
        let paint = Paint::RadialGradient {
            center: Point::new(x + 30.0, 60.0),
            radius: 12.0,
            focal: Some(Point::new(x + 24.0, 54.0)),
            stops,
            extend,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::rotate_about(0.3, Point::new(110.0, 60.0)),
            &paint,
            &circle,
        )
        .unwrap();
        let bar = PathBuilder::new()
            .rect(Rect::new(x, 100.0, x + 60.0, 116.0))
            .build();
        let paint = linear((x, 0.0), (x + 17.0, 9.0), extend)(stops);
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &bar)
            .unwrap();
    }
}

#[test]
fn threads_and_simd_choices_do_not_change_a_byte() {
    let reference = render_with(220, 128, None, Simd::Scalar, busy_scene);
    for threads in [1usize, 2, 4, 8] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let image = render_with(220, 128, Some(&pool), simd, busy_scene);
            assert!(
                image.data == reference.data,
                "{threads} threads with {simd:?} differs from one thread scalar"
            );
        }
    }
}

#[test]
fn a_steady_state_gradient_frame_allocates_nothing() {
    // I-9, and T3.4's own criterion: no intermediate gradient buffer. The
    // first frame grows the workspaces; the second must not touch the heap.
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        busy_scene(&mut sb);
        sb.finish().unwrap();
    }
    let mut pixmap = Pixmap::new(220, 128, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(220, 128);
    params.base_color = WHITE;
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
    let (_, second) = measure(|| {
        renderer
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert_eq!(
        second.acquisitions(),
        0,
        "a steady-state gradient frame allocated ({second:?})"
    );
}
