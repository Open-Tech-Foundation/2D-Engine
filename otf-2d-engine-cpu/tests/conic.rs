//! Conic gradients (D-118) against Chrome, and against values worked out on
//! paper.
//!
//! `tests/chrome/conics.py` renders CSS's `conic-gradient` and
//! `repeating-conic-gradient` in headless Chrome; the same gradients here
//! must give the same bytes, within [`TOLERANCE`]. Chrome works the angle
//! out with a shorter polynomial and mixes stops in `f32`, so a byte may
//! round the other way; and beside an angle where the colour jumps, a pixel
//! centre near enough to it may fall on the other side.

mod support;

use otf_2d_engine_color::{BlendSpace, Color};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{ColorStop, Extend, FillRule, Paint, Scene, SceneBuilder, SceneUnit};
use otf_2d_engine_testing::image::Image;

const WIDTH: u32 = 120;
const HEIGHT: u32 = 80;

/// The most a colour byte may differ from Chrome's.
const TOLERANCE: u8 = 1;

const RED: (u8, u8, u8) = (206, 68, 44);
const YELLOW: (u8, u8, u8) = (250, 220, 90);
const GREEN: (u8, u8, u8) = (24, 142, 96);
const BLUE: (u8, u8, u8) = (24, 42, 196);

struct Conic {
    center: (f64, f64),
    from_degrees: f64,
    turns: (f64, f64),
    stops: Vec<(f32, (u8, u8, u8), u8)>,
    extend: Extend,
}

impl Conic {
    fn new(stops: &[(f32, (u8, u8, u8))]) -> Conic {
        Conic {
            center: (60.0, 40.0),
            from_degrees: 0.0,
            turns: (0.0, 1.0),
            stops: stops.iter().map(|&(at, c)| (at, c, 255)).collect(),
            extend: Extend::Pad,
        }
    }

    fn scene(&self) -> Scene {
        let mut scene = Scene::with_unit(SceneUnit::Pixel);
        let mut sb = SceneBuilder::new(&mut scene);
        sb.set_blend_space(BlendSpace::Srgb).unwrap();
        let stops: Vec<_> = self
            .stops
            .iter()
            .map(|&(at, (r, g, b), a)| ColorStop::new(at, Color::from_srgb8(r, g, b, a)))
            .collect();
        let paint = Paint::ConicGradient {
            center: Point::new(self.center.0, self.center.1),
            start_angle: self.from_degrees.to_radians(),
            turns: self.turns,
            stops: sb.intern_stops(&stops).unwrap(),
            extend: self.extend,
        };
        let page = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, WIDTH.into(), HEIGHT.into()))
            .build();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &page)
            .unwrap();
        sb.finish().unwrap();
        scene
    }

    /// Rendered over white; the `f32` pipeline has to agree.
    fn render(&self) -> Image {
        let scene = self.scene();
        let mut params = RenderParams::new(WIDTH, HEIGHT);
        params.base_color = Color::WHITE;
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .expect("render");
        support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
            .expect("u8 and f32 agree");
        Image::from_rgba8(WIDTH, HEIGHT, pixmap.data().to_vec()).unwrap()
    }
}

/// `chrome/conics.py`'s cases, each with how many pixels may lie on the
/// other side of a jump from Chrome's.
fn cases() -> Vec<(&'static str, Conic, usize)> {
    vec![
        (
            "conic_plain",
            Conic::new(&[(0.0, RED), (0.5, YELLOW), (1.0, BLUE)]),
            0,
        ),
        (
            "conic_from",
            Conic {
                center: (30.0, 50.0),
                from_degrees: 50.0,
                ..Conic::new(&[(0.0, RED), (0.3, GREEN), (0.8, BLUE)])
            },
            0,
        ),
        (
            "conic_pie",
            Conic::new(&[
                (0.0, RED),
                (0.25, RED),
                (0.25, YELLOW),
                (0.6, YELLOW),
                (0.6, BLUE),
            ]),
            0,
        ),
        (
            "conic_repeating",
            Conic {
                from_degrees: 20.0,
                turns: (10.0 / 360.0, 50.0 / 360.0),
                extend: Extend::Repeat,
                ..Conic::new(&[(0.0, RED), (1.0, YELLOW)])
            },
            // (16, 3) and (16, 76) lie five millionths of a radian from one.
            2,
        ),
        (
            "conic_outside",
            Conic {
                turns: (-0.25, 1.25),
                ..Conic::new(&[(0.0, RED), (1.0, BLUE)])
            },
            0,
        ),
        (
            "conic_alpha",
            Conic {
                center: (130.0, 90.0),
                turns: (0.7, 1.0),
                stops: vec![(0.0, RED, 0), (1.0, BLUE, 255)],
                ..Conic::new(&[])
            },
            0,
        ),
    ]
}

#[test]
fn conic_gradients_match_chrome() {
    let mut failures = Vec::new();
    for (name, conic, jumps) in cases() {
        let ours = conic.render();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome/");
        let chrome = Image::read_png(format!("{path}{name}.png")).expect("the Chrome reference");
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        let mut far = Vec::new();
        let mut most = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (ours.pixel(x, y), chrome.pixel(x, y));
                let apart = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                if apart > TOLERANCE {
                    far.push((x, y, a, b));
                } else {
                    most = most.max(apart);
                }
            }
        }
        println!(
            "{name}: {} past {TOLERANCE}, the rest within {most}",
            far.len()
        );
        if far.len() > jumps {
            far.truncate(4);
            failures.push(format!("{name}: {far:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_conic_gradient_starts_at_the_top_and_runs_clockwise() {
    // Four quarters of one colour each, no two alike.
    let quarters = [RED, YELLOW, GREEN, BLUE];
    let mut stops = Vec::new();
    for (i, &color) in quarters.iter().enumerate() {
        stops.push((i as f32 / 4.0, color));
        stops.push(((i + 1) as f32 / 4.0, color));
    }
    let rgba = |(r, g, b): (u8, u8, u8)| [r, g, b, 255];
    let image = Conic::new(&stops).render();
    let around = |image: &Image| {
        // Top right, bottom right, bottom left, top left; beside the centre
        // and far out.
        let [near, far] = [0u32, 25].map(|d| {
            [
                image.pixel(60 + d, 39 - d),
                image.pixel(60 + d, 40 + d),
                image.pixel(59 - d, 40 + d),
                image.pixel(59 - d, 39 - d),
            ]
        });
        assert_eq!(near, far);
        near
    };
    assert_eq!(around(&image), quarters.map(rgba));
    // Turned by a quarter, each colour is one quarter on.
    let turned = Conic {
        from_degrees: 90.0,
        ..Conic::new(&stops)
    }
    .render();
    assert_eq!(around(&turned), [BLUE, RED, YELLOW, GREEN].map(rgba));
    // A turn and a quarter is the same, and so is three quarters back.
    for from_degrees in [450.0, -270.0] {
        let same = Conic {
            from_degrees,
            ..Conic::new(&stops)
        };
        assert_eq!(same.render(), turned, "{from_degrees}");
    }
}

#[test]
fn a_pixel_on_the_seam_takes_the_first_stop() {
    // From 45°, the seam runs through the centres of a diagonal of pixels:
    // each is at offset 0, and the pixel before it nearly at 1.
    let image = Conic {
        from_degrees: 45.0,
        ..Conic::new(&[(0.0, RED), (1.0, BLUE)])
    }
    .render();
    for d in 0..40 {
        assert_eq!(image.pixel(60 + d, 39 - d), [206, 68, 44, 255], "{d}");
    }
    assert_eq!(image.pixel(90, 8), [24, 42, 196, 255]);
}

#[test]
fn stops_at_one_angle_split_the_circle() {
    let stops = [(0.0, RED), (1.0, BLUE)];
    let split = Conic {
        turns: (0.5, 0.5),
        ..Conic::new(&stops)
    };
    let image = split.render();
    assert_eq!(image.pixel(100, 10), [206, 68, 44, 255], "before the angle");
    assert_eq!(image.pixel(20, 10), [24, 42, 196, 255], "after it");
    // Nothing to repeat: the last stop, as for a linear one with no length.
    let repeated = Conic {
        extend: Extend::Repeat,
        turns: (0.5, 0.5),
        ..Conic::new(&stops)
    };
    let image = repeated.render();
    assert_eq!(image.pixel(100, 10), [24, 42, 196, 255]);
    assert_eq!(image.pixel(20, 10), [24, 42, 196, 255]);
}
