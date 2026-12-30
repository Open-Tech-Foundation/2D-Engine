//! Box shadows (D-99) against Chrome.
//!
//! `tests/chrome/shadows.py` renders each case in headless Chrome: one box
//! with no background on a transparent page, so the screenshot's alpha is
//! the shadow alone. Here the same case renders onto a transparent target
//! and the alpha channels are compared. Alpha composites the same way in
//! any blend space, so this compares the shadow's shape and density
//! without depending on how colours mix.
//!
//! The engine evaluates CSS's Gaussian (σ = blur / 2) exactly. Chrome does
//! not, in two ways, so each case carries its own bounds:
//!
//! - **Away from the box's edge**, Chrome blurs with three box filters of
//!   width d = ⌊σ·3√(2π)/4 + ½⌋, whose σ is √((d² − 1)/4): 4.47 where CSS
//!   asks for 5, 5.48 for 6. Its shadow is a little narrower and denser. At
//!   Tailwind's 10% black that is at most 3 codes; a dense shadow shows more.
//! - **On the box's antialiased edge**, both renderers approximate the
//!   rounded box: the engine with chords at the flattening tolerance, Chrome
//!   with a clip whose edge along a large corner sits further out still. On
//!   a 40-pixel corner under a dense shadow that is tens of codes; it is the
//!   clip, not the shadow, so it is bounded separately. A shadow with no
//!   blur has such an edge of its own.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, CornerRadii, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{BlendSpace, BoxShadow, EncodeError, Scene, SceneBuilder};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

/// The most an alpha code may differ from Chrome's: more than a pixel and a
/// half from the box's edge, and on it.
#[derive(Clone, Copy)]
struct Bounds {
    interior: u8,
    edge: u8,
}

/// Tailwind's shadows: 10% black at most, so Chrome's narrower blur costs
/// at most 3 codes, and the edge 6.
const TAILWIND: Bounds = Bounds {
    interior: 3,
    edge: 6,
};

/// One shadow, as CSS writes it.
#[derive(Clone, Copy)]
struct Css {
    x: f64,
    y: f64,
    blur: f64,
    spread: f64,
    rgba: (u8, u8, u8, f32),
    inset: bool,
}

const fn css(x: f64, y: f64, blur: f64, spread: f64, alpha: f32) -> Css {
    Css {
        x,
        y,
        blur,
        spread,
        rgba: (0, 0, 0, alpha),
        inset: false,
    }
}

const fn inset(shadow: Css) -> Css {
    Css {
        inset: true,
        ..shadow
    }
}

/// A case: its canvas, its box, the box's radii (top-left, top-right,
/// bottom-right, bottom-left) and its shadow list. These must match
/// `tests/chrome/shadows.py`.
struct Case {
    name: &'static str,
    canvas: (u32, u32),
    rect: Rect,
    radii: CornerRadii,
    shadows: Vec<Css>,
    bounds: Bounds,
}

fn cases() -> Vec<Case> {
    let card = Rect::new(80.0, 56.0, 176.0, 120.0);
    let tailwind = |name, shadows: &[Css]| Case {
        name,
        canvas: (256, 224),
        rect: card,
        radii: 12.0.into(),
        shadows: shadows.to_vec(),
        bounds: TAILWIND,
    };
    vec![
        // Tailwind v4's shadow-sm to shadow-2xl and inset-shadow-sm.
        tailwind(
            "shadow_sm",
            &[css(0.0, 1.0, 3.0, 0.0, 0.1), css(0.0, 1.0, 2.0, -1.0, 0.1)],
        ),
        tailwind(
            "shadow_md",
            &[css(0.0, 4.0, 6.0, -1.0, 0.1), css(0.0, 2.0, 4.0, -2.0, 0.1)],
        ),
        tailwind(
            "shadow_lg",
            &[
                css(0.0, 10.0, 15.0, -3.0, 0.1),
                css(0.0, 4.0, 6.0, -4.0, 0.1),
            ],
        ),
        tailwind(
            "shadow_xl",
            &[
                css(0.0, 20.0, 25.0, -5.0, 0.1),
                css(0.0, 8.0, 10.0, -6.0, 0.1),
            ],
        ),
        tailwind("shadow_2xl", &[css(0.0, 25.0, 50.0, -12.0, 0.25)]),
        tailwind("inset_shadow_sm", &[inset(css(0.0, 2.0, 4.0, 0.0, 0.05))]),
        // 70% black: the blur 4 codes; the 16-pixel corners 32.
        Case {
            radii: 16.0.into(),
            bounds: Bounds {
                interior: 4,
                edge: 32,
            },
            ..tailwind("inset_strong", &[inset(css(0.0, 6.0, 16.0, 4.0, 0.7))])
        },
        // 80% blue, σ 4.47 against 5: the blur 8 codes; the 40-pixel corner,
        // where the clips part most, 62.
        Case {
            radii: RectRadii::new(4.0, 24.0, 40.0, 0.0).into(),
            bounds: Bounds {
                interior: 8,
                edge: 62,
            },
            ..tailwind(
                "spread",
                &[Css {
                    rgba: (30, 60, 200, 0.8),
                    ..css(0.0, 4.0, 10.0, 8.0, 0.8)
                }],
            )
        },
        Case {
            name: "large_blur",
            canvas: (400, 360),
            rect: Rect::new(140.0, 120.0, 260.0, 200.0),
            radii: 20.0.into(),
            shadows: vec![css(0.0, 12.0, 80.0, 0.0, 0.9)],
            // 90% black at σ 40: the blur 5 codes, the 20-pixel corners 17.
            bounds: Bounds {
                interior: 5,
                edge: 17,
            },
        },
        // Elliptical corners (D-119), at least 60% black: the blur as the circular
        // cases have it, and the clip along corners up to 130 pixels long.
        ellipse(
            "ellipse_outer",
            Rect::new(50.0, 60.0, 270.0, 120.0),
            None,
            css(0.0, 8.0, 14.0, 0.0, 0.8),
            (4, 50),
        ),
        ellipse(
            "ellipse_spread",
            Rect::new(60.0, 70.0, 240.0, 120.0),
            None,
            css(4.0, 4.0, 6.0, 24.0, 0.8),
            (8, 68),
        ),
        ellipse(
            "ellipse_negative",
            Rect::new(30.0, 30.0, 290.0, 140.0),
            None,
            css(0.0, 30.0, 8.0, -12.0, 0.8),
            (6, 60),
        ),
        ellipse(
            "ellipse_inset",
            Rect::new(30.0, 40.0, 290.0, 140.0),
            None,
            inset(css(6.0, 10.0, 12.0, 5.0, 0.6)),
            (5, 56),
        ),
        ellipse(
            "ellipse_corners",
            Rect::new(60.0, 50.0, 240.0, 140.0),
            Some([90.0, 30.0, 20.0, 50.0, 60.0, 12.0, 0.0, 40.0]),
            css(-6.0, 10.0, 9.0, 14.0, 0.8),
            (6, 56),
        ),
        // No blur (D-120). Every pixel of a square one is Chrome's, with its
        // edges on whole pixels or not. Along a curve the two antialias
        // differently, each about 11 codes from the exact coverage on
        // average, and everywhere else they are the same. The ellipses do not
        // cross their box: resvg multiplies the two coverages there, which
        // leaves a rim.
        Case {
            radii: 0.0.into(),
            bounds: Bounds {
                interior: 0,
                edge: 0,
            },
            ..tailwind("sharp_offset", &[css(12.0, 9.0, 0.0, 0.0, 0.8)])
        },
        Case {
            radii: 0.0.into(),
            bounds: Bounds {
                interior: 0,
                edge: 0,
            },
            ..tailwind(
                "sharp_spread",
                &[
                    Css {
                        rgba: (200, 30, 40, 0.6),
                        ..css(0.0, 0.0, 0.0, 7.0, 0.6)
                    },
                    css(-20.0, 14.0, 0.0, -5.0, 0.8),
                ],
            )
        },
        Case {
            radii: 0.0.into(),
            bounds: Bounds {
                interior: 0,
                edge: 0,
            },
            ..tailwind("sharp_inset", &[inset(css(6.0, -4.0, 0.0, 3.0, 0.8))])
        },
        Case {
            radii: 0.0.into(),
            bounds: Bounds {
                interior: 0,
                edge: 0,
            },
            ..tailwind("sharp_fraction", &[css(10.5, 6.25, 0.0, 0.0, 0.8)])
        },
        Case {
            radii: 16.0.into(),
            bounds: Bounds {
                interior: 0,
                edge: 60,
            },
            ..tailwind("sharp_round", &[css(10.0, 12.0, 0.0, 4.0, 0.8)])
        },
        ellipse(
            "sharp_ellipse",
            Rect::new(50.0, 60.0, 270.0, 120.0),
            None,
            css(4.0, 6.0, 0.0, 14.0, 0.8),
            (0, 84),
        ),
        ellipse(
            "sharp_ellipse_inset",
            Rect::new(50.0, 60.0, 270.0, 120.0),
            None,
            inset(css(4.0, 3.0, 0.0, 8.0, 0.8)),
            (0, 84),
        ),
        Case {
            name: "zero_size",
            canvas: (256, 224),
            rect: Rect::new(128.0, 112.0, 128.0, 112.0),
            radii: 0.0.into(),
            shadows: vec![css(0.0, 0.0, 12.0, 10.0, 0.8)],
            // No box to clip: all blur. Chrome's σ is 5.48 for 6, so its
            // peak is 177 against 166.
            bounds: Bounds {
                interior: 11,
                edge: 11,
            },
        },
    ]
}

/// A wide box under one shadow: `border-radius: 50%` unless `radii` says
/// otherwise, each corner's across then down.
fn ellipse(
    name: &'static str,
    rect: Rect,
    radii: Option<[f64; 8]>,
    shadow: Css,
    (interior, edge): (u8, u8),
) -> Case {
    let half = Vec2::new(rect.width() / 2.0, rect.height() / 2.0);
    Case {
        name,
        canvas: (320, 200),
        rect,
        radii: radii.map_or(CornerRadii::uniform(half), CornerRadii::from_array),
        shadows: vec![shadow],
        bounds: Bounds { interior, edge },
    }
}

/// How far `(x, y)` is from the outline of a rounded rectangle: less than
/// zero inside it. Exact for a circular corner, and near an elliptical one.
fn outside(r: Rect, radii: CornerRadii, x: f64, y: f64) -> f64 {
    let radii = radii.clamped_to(r);
    let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    let radius = match (x < cx, y < cy) {
        (true, true) => radii.top_left,
        (false, true) => radii.top_right,
        (false, false) => radii.bottom_right,
        (true, false) => radii.bottom_left,
    };
    let ex = (x - cx).abs() - r.width() / 2.0;
    let ey = (y - cy).abs() - r.height() / 2.0;
    let (qx, qy) = (ex + radius.x, ey + radius.y);
    if radius.y > 0.0 && qx > 0.0 && qy > 0.0 {
        let level = (qx / radius.x).hypot(qy / radius.y);
        let slope = (qx / radius.x.powi(2)).hypot(qy / radius.y.powi(2));
        return level * (level - 1.0) / slope;
    }
    ex.max(0.0).hypot(ey.max(0.0)) + ex.max(ey).min(0.0)
}

impl Case {
    /// Draws the box's shadows as CSS paints them: the first in the list
    /// on top, so last first.
    fn build(&self, sb: &mut SceneBuilder<'_>) -> Result<(), EncodeError> {
        for (item, color) in self.items() {
            sb.box_shadow(&item, Affine::IDENTITY, color.into())?;
        }
        Ok(())
    }

    /// How far `(x, y)` is from the rounded box's outline: less than zero
    /// inside it.
    fn outside_box(&self, x: f64, y: f64) -> f64 {
        outside(self.rect, self.radii, x, y)
    }

    /// Whether `(x, y)` is on an antialiased edge: the box's, or that of a
    /// shadow with no blur, which has one of its own.
    fn on_an_edge(&self, x: f64, y: f64) -> bool {
        self.distance_to_box(x, y) <= 1.5
            || self.items().any(|(shadow, _)| {
                shadow.is_sharp()
                    && shadow
                        .shadow_shape()
                        .is_some_and(|(rect, radii)| outside(rect, radii, x, y).abs() <= 1.5)
            })
    }

    /// The shadows as the scene takes them, the last in CSS's list first.
    fn items(&self) -> impl Iterator<Item = (BoxShadow, Color)> {
        self.shadows.iter().rev().map(|shadow| {
            let (r, g, b, a) = shadow.rgba;
            let item = BoxShadow {
                offset: Vec2::new(shadow.x, shadow.y),
                blur: shadow.blur,
                spread: shadow.spread,
                inset: shadow.inset,
                ..BoxShadow::new(self.rect, self.radii)
            };
            (item, Color::from_srgb8(r, g, b, (a * 255.0).round() as u8))
        })
    }

    fn distance_to_box(&self, x: f64, y: f64) -> f64 {
        self.outside_box(x, y).abs()
    }

    /// Whether `(x, y)` is inside the rounded box.
    fn inside_box(&self, x: f64, y: f64) -> bool {
        self.outside_box(x, y) < 0.0
    }

    fn scene(&self) -> Scene {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        self.build(&mut sb).expect("a valid shadow");
        sb.finish().expect("balanced");
        scene
    }

    fn params(&self) -> RenderParams<'static> {
        let mut params = RenderParams::new(self.canvas.0, self.canvas.1);
        params.base_color = Color::TRANSPARENT;
        params
    }
}

fn reference(name: &str) -> Image {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome/");
    Image::read_png(format!("{path}{name}.png")).expect("the Chrome reference")
}

#[test]
fn shadows_match_chrome_in_alpha() {
    let mut failures = Vec::new();
    for case in cases() {
        let scene = case.scene();
        let (width, height) = case.canvas;
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &case.params())
            .expect("render");
        if let Ok(dir) = std::env::var("OTF_SHADOW_DUMP") {
            Image::from_rgba8(width, height, pixmap.data().to_vec())
                .unwrap()
                .write_png(format!("{dir}/{}.png", case.name))
                .unwrap();
        }
        let chrome = reference(case.name);
        assert_eq!((chrome.width(), chrome.height()), (width, height));

        let mut shown = false;
        let mut most = [0u8; 2];
        for y in 0..height {
            for x in 0..width {
                let ours = pixmap.data()[((y * width + x) * 4 + 3) as usize];
                let theirs = chrome.pixel(x, y)[3];
                shown |= ours > 0;
                let edge = case.on_an_edge(x as f64 + 0.5, y as f64 + 0.5);
                let bound = if edge {
                    case.bounds.edge
                } else {
                    case.bounds.interior
                };
                let seen = &mut most[usize::from(edge)];
                *seen = ours.abs_diff(theirs).max(*seen);
                if ours.abs_diff(theirs) > bound {
                    failures.push(format!(
                        "{}: alpha {ours} at ({x}, {y}), Chrome {theirs}, bound {bound}",
                        case.name
                    ));
                }
            }
        }
        println!(
            "{}: {} away from the box's edge, {} at it",
            case.name, most[0], most[1]
        );
        if !shown {
            failures.push(format!("{}: drew nothing", case.name));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn shadows_in_tiles_equal_the_whole_render() {
    for case in cases() {
        let scene = case.scene();
        for format in [PixelFormat::Rgba8Premul, PixelFormat::Rgba32FPremul] {
            support::tiles::tiles_match(&scene, &case.params(), format)
                .unwrap_or_else(|e| panic!("{} in {format:?}: {e}", case.name));
        }
    }
}

#[test]
fn the_pipelines_agree_on_shadows() {
    for case in cases() {
        let scene = case.scene();
        let params = case.params();
        let (width, height) = case.canvas;
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .expect("render");
        support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
    }
}

/// A shadow with no blur on whole pixels: each pixel is the whole colour or
/// none of it (D-120), in both pipelines, whichever way the transform faces.
#[test]
fn a_shadow_with_no_blur_has_a_hard_edge() {
    let boxed = BoxShadow {
        offset: Vec2::new(3.0, 2.0),
        spread: 1.0,
        ..BoxShadow::new(Rect::new(10.0, 8.0, 30.0, 20.0), 0.0)
    };
    // In local units: what an outer shadow covers, and an inset one.
    let outer = |x: f64, y: f64| {
        (12.0..34.0).contains(&x)
            && (9.0..23.0).contains(&y)
            && !((10.0..30.0).contains(&x) && (8.0..20.0).contains(&y))
    };
    let inner = |x: f64, y: f64| {
        (10.0..30.0).contains(&x)
            && (8.0..20.0).contains(&y)
            && !((14.0..32.0).contains(&x) && (11.0..21.0).contains(&y))
    };
    let transforms = [
        Affine::IDENTITY,
        Affine::translate(Vec2::new(5.0, 7.0)),
        Affine::scale(2.0),
        // Mirrored, and turned a quarter.
        Affine::new([-1.0, 0.0, 0.0, 1.0, 48.0, 0.0]),
        Affine::new([0.0, 1.0, -1.0, 0.0, 48.0, 0.0]),
    ];
    for inset in [false, true] {
        let shadow = BoxShadow { inset, ..boxed };
        for transform in transforms {
            let mut scene = Scene::new();
            let mut sb = SceneBuilder::new(&mut scene);
            let color = Color::from_srgb8(255, 0, 0, 255);
            sb.box_shadow(&shadow, transform, color.into()).unwrap();
            sb.finish().unwrap();
            let mut pixmap = Pixmap::new(80, 60, PixelFormat::Rgba8Premul);
            let mut params = RenderParams::new(80, 60);
            params.base_color = Color::TRANSPARENT;
            CpuRenderer::new()
                .render(&scene, &mut pixmap.as_target(), &params)
                .unwrap();
            support::pipelines_agree(&scene, &params, PixelFormat::Rgba8Premul, pixmap.data())
                .unwrap();
            let back = transform.inverse().unwrap();
            let mut covered = 0;
            for (i, pixel) in pixmap.data().as_chunks::<4>().0.iter().enumerate() {
                let at = Point::new((i % 80) as f64 + 0.5, (i / 80) as f64 + 0.5);
                let p = back.transform_point(at);
                let shown = if inset {
                    inner(p.x, p.y)
                } else {
                    outer(p.x, p.y)
                };
                let want = if shown { [255, 0, 0, 255] } else { [0; 4] };
                assert_eq!(*pixel, want, "{at:?}, inset {inset}, {transform:?}");
                covered += usize::from(shown);
            }
            assert!(covered > 50);
        }
    }
}

/// Neither moved, spread nor blurred, a shadow is wholly behind its box, and
/// an inset one wholly outside its hole: not even a rim shows.
#[test]
fn a_shadow_that_is_its_box_draws_nothing() {
    for inset in [false, true] {
        let shadow = BoxShadow {
            inset,
            ..BoxShadow::new(Rect::new(4.3, 5.7, 30.1, 21.9), 6.5)
        };
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        sb.box_shadow(&shadow, Affine::rotate(0.1), Color::BLACK.into())
            .unwrap();
        sb.finish().unwrap();
        let mut pixmap = Pixmap::new(40, 30, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(40, 30);
        params.base_color = Color::TRANSPARENT;
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap();
        assert!(pixmap.data().iter().all(|&byte| byte == 0), "inset {inset}");
    }
}

#[test]
fn a_shadow_under_a_transform_follows_it() {
    // Scaled by two, the shadow equals one drawn at twice the size with
    // twice the blur, offset and spread.
    let small = BoxShadow {
        offset: Vec2::new(2.0, 3.0),
        blur: 6.0,
        spread: 1.5,
        ..BoxShadow::new(Rect::new(20.0, 16.0, 60.0, 40.0), RectRadii::uniform(6.0))
    };
    let large = BoxShadow {
        offset: Vec2::new(4.0, 6.0),
        blur: 12.0,
        spread: 3.0,
        ..BoxShadow::new(Rect::new(40.0, 32.0, 120.0, 80.0), RectRadii::uniform(12.0))
    };
    let render = |shadow: &BoxShadow, transform: Affine| {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        let color = Color::from_srgb8(0, 0, 0, 200);
        sb.box_shadow(shadow, transform, color.into()).unwrap();
        sb.finish().unwrap();
        let mut pixmap = Pixmap::new(160, 128, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(160, 128);
        params.base_color = Color::TRANSPARENT;
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap();
        pixmap.into_data()
    };
    let a = render(&small, Affine::scale(2.0));
    let b = render(&large, Affine::IDENTITY);
    // The box edge is flattened in a different space, so allow a code.
    let worst = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max();
    assert!(worst <= Some(1), "worst difference {worst:?}");
}

#[test]
fn invalid_shadows_are_build_errors() {
    let good = BoxShadow::new(Rect::new(0.0, 0.0, 10.0, 10.0), RectRadii::uniform(2.0));
    let bad = [
        BoxShadow { blur: -1.0, ..good },
        BoxShadow {
            blur: f64::NAN,
            ..good
        },
        BoxShadow {
            spread: f64::INFINITY,
            ..good
        },
        BoxShadow {
            offset: Vec2::new(f64::NAN, 0.0),
            ..good
        },
        BoxShadow {
            radii: RectRadii::new(1.0, -1.0, 0.0, 0.0).into(),
            ..good
        },
        BoxShadow {
            rect: Rect::new(10.0, 0.0, 0.0, 10.0),
            ..good
        },
    ];
    let black = Color::from_srgb8(0, 0, 0, 255).into();
    for shadow in bad {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        assert_eq!(
            sb.box_shadow(&shadow, Affine::IDENTITY, black),
            Err(EncodeError::InvalidShadow),
            "{shadow:?}"
        );
        sb.finish().unwrap();
        assert!(scene.tags().is_empty(), "a refused shadow left a draw");
    }
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    assert_eq!(
        sb.box_shadow(&good, Affine::scale(f64::NAN), black),
        Err(EncodeError::NonFiniteCoordinate)
    );
    sb.box_shadow(&good, Affine::IDENTITY, black).unwrap();
}

/// Each case written as SVG, rendered by resvg, and held to the engine's
/// render by the round trip's parity check, in alpha: `feGaussianBlur` at
/// CSS's σ under the box's clip draws the shadow the engine does.
#[test]
fn shadows_round_trip_through_svg() {
    use resvg::{tiny_skia, usvg};
    for case in cases() {
        let (width, height) = case.canvas;
        let scene = svg_round_trip::pixel_scene(|sb| case.build(sb).expect("a valid shadow"));
        let lent = svg_round_trip::Lent::default();
        let svg = svg_round_trip::write(&scene, width, height, &lent).expect("written");
        assert_eq!(
            svg_round_trip::write(&scene, width, height, &lent).unwrap(),
            svg,
            "{}: two writes differ",
            case.name
        );
        svg_round_trip::check_document(&svg).unwrap_or_else(|e| panic!("{}: {e}", case.name));

        let tree =
            usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .expect("usvg reads it");
        let mut theirs = tiny_skia::Pixmap::new(width, height).unwrap();
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut theirs.as_mut(),
        );

        let mut ours = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut ours.as_target(), &case.params())
            .expect("render");

        let alpha = |rgba: &[u8]| -> Vec<u8> {
            rgba.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[3]; 4])
                .collect()
        };
        let (a, b) = (alpha(ours.data()), alpha(theirs.data()));
        for (one, two, which) in [(&a, &b, "engine"), (&b, &a, "resvg")] {
            svg_round_trip::parity(one, two, width, height)
                .unwrap_or_else(|e| panic!("{}, {which} render: {e}", case.name));
        }
    }
}

/// The case called `name`, drawn on the corpus's white background through
/// the golden path: both pipelines, and tiles, must agree.
fn golden(name: &str) -> Result<Image, String> {
    let case = cases()
        .into_iter()
        .find(|case| case.name == name)
        .ok_or_else(|| format!("no case {name}"))?;
    let (width, height) = case.canvas;
    let mut result = Ok(());
    let image = support::render_case(width, height, |sb| result = case.build(sb))?;
    result.map_err(|e| format!("{name}: {e}"))?;
    Ok(image)
}

/// The engine's own render of each case, kept byte for byte, so a change
/// to how shadows are drawn shows up even where Chrome's bounds would let
/// it pass.
#[test]
fn shadow_goldens() {
    macro_rules! goldens {
        ($suite:expr; $( $file:ident = $case:literal; )*) => {
            $(
                fn $file(_bypass_caches: bool) -> Result<Image, String> {
                    golden($case)
                }
                $suite.register(GoldenCase::new(stringify!($file), $file));
            )*
        };
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    goldens! { suite;
        box_shadow_sm = "shadow_sm";
        box_shadow_md = "shadow_md";
        box_shadow_lg = "shadow_lg";
        box_shadow_xl = "shadow_xl";
        box_shadow_2xl = "shadow_2xl";
        box_shadow_inset_sm = "inset_shadow_sm";
        box_shadow_inset_strong = "inset_strong";
        box_shadow_spread = "spread";
        box_shadow_large_blur = "large_blur";
        box_shadow_zero_size = "zero_size";
        box_shadow_sharp_offset = "sharp_offset";
        box_shadow_sharp_spread = "sharp_spread";
        box_shadow_sharp_inset = "sharp_inset";
        box_shadow_sharp_fraction = "sharp_fraction";
        box_shadow_sharp_round = "sharp_round";
        box_shadow_sharp_ellipse = "sharp_ellipse";
        box_shadow_sharp_ellipse_inset = "sharp_ellipse_inset";
        box_shadow_ellipse_outer = "ellipse_outer";
        box_shadow_ellipse_spread = "ellipse_spread";
        box_shadow_ellipse_negative = "ellipse_negative";
        box_shadow_ellipse_inset = "ellipse_inset";
        box_shadow_ellipse_corners = "ellipse_corners";
    }
    assert_eq!(suite.len(), cases().len());
    suite.run_or_panic();
}

/// The raster helper's mask, for vector front-ends (D-99), is the shadow
/// the renderer draws: at one mask pixel per unit, where these cases' mask
/// pixels fall on the canvas's, the mask's density times the colour's alpha
/// is the render's alpha, away from the box's antialiased edge.
#[test]
fn the_shadow_mask_is_the_rendered_shadow() {
    use otf_2d_engine_raster::shadow_mask;
    for case in cases().into_iter().filter(|case| case.shadows.len() == 1) {
        let css = case.shadows[0];
        let shadow = BoxShadow {
            offset: Vec2::new(css.x, css.y),
            blur: css.blur,
            spread: css.spread,
            inset: css.inset,
            ..BoxShadow::new(case.rect, case.radii)
        };
        let mask = shadow_mask(&shadow, 1.0, 1 << 24).expect("a mask");
        assert_eq!(
            mask.rect.x0.fract(),
            0.0,
            "{}: mask off the pixel grid",
            case.name
        );
        assert_eq!(
            mask.rect.y0.fract(),
            0.0,
            "{}: mask off the pixel grid",
            case.name
        );

        let (width, height) = case.canvas;
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&case.scene(), &mut pixmap.as_target(), &case.params())
            .expect("render");
        let alpha = (css.rgba.3 * 255.0).round() / 255.0;
        let mut checked = 0;
        for row in 0..mask.height {
            for column in 0..mask.width {
                let (x, y) = (
                    mask.rect.x0 as i64 + i64::from(column),
                    mask.rect.y0 as i64 + i64::from(row),
                );
                if !(0..i64::from(width)).contains(&x) || !(0..i64::from(height)).contains(&y) {
                    continue;
                }
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                if case.on_an_edge(cx, cy) || case.inside_box(cx, cy) != css.inset {
                    continue;
                }
                let density = f64::from(mask.alpha[(row * mask.width + column) as usize]);
                let want = density * f64::from(alpha);
                let got =
                    f64::from(pixmap.data()[((y as u32 * width + x as u32) * 4 + 3) as usize]);
                assert!(
                    (got - want).abs() <= 1.5,
                    "{}: ({x}, {y}) renders {got}, the mask gives {want}",
                    case.name
                );
                checked += 1;
            }
        }
        assert!(
            checked > 100,
            "{}: only {checked} pixels compared",
            case.name
        );
    }
}

/// A widely blurred shadow under a turn, a skew or a mirror is interpolated
/// from a lattice over the target (D-126). A one-pixel column or row is too
/// little for a lattice and is evaluated pixel by pixel, so the tiles compare
/// the two, on every level and in both blend spaces.
#[test]
fn a_turned_shadow_interpolated_is_the_one_evaluated() {
    let turned = [
        Affine::rotate(0.35),
        Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]),
        Affine::new([1.0, 0.2, 0.7, 1.0, 0.0, 0.0]),
        Affine::new([-1.6, 0.3, 0.2, 0.9, 0.0, 0.0]),
    ];
    let shapes = [
        CornerRadii::ZERO,
        RectRadii::uniform(14.0).into(),
        CornerRadii::uniform(Vec2::new(50.0, 30.0)),
    ];
    for space in [BlendSpace::Srgb, BlendSpace::LinearLight] {
        for (i, transform) in turned.into_iter().enumerate() {
            for (k, radii) in shapes.into_iter().enumerate() {
                let shadow = BoxShadow {
                    blur: [20.0, 44.0, 90.0][(i + k) % 3],
                    spread: 3.0,
                    inset: (i + k) % 2 == 1,
                    ..BoxShadow::new(Rect::new(-50.0, -30.0, 50.0, 30.0), radii)
                };
                let at = transform.then(Affine::translate(Vec2::new(95.4, 80.7)));
                let mut scene = Scene::new();
                let mut sb = SceneBuilder::new(&mut scene);
                sb.set_blend_space(space).unwrap();
                let color = Color::from_srgb8(20, 60, 200, 230);
                sb.box_shadow(&shadow, at, color.into()).unwrap();
                sb.finish().unwrap();
                let mut params = RenderParams::new(190, 160);
                params.base_color = support::background();
                support::tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)
                    .unwrap_or_else(|error| panic!("{shadow:?} under {at:?}: {error}"));
            }
        }
    }
}

/// I-9: a shadow's tables live in the renderer and are reused, so a second
/// frame of every case, and of rotated shadows drawn pixel by pixel and from
/// a lattice, allocates nothing.
#[test]
fn a_steady_state_shadow_frame_allocates_nothing() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for case in cases() {
            case.build(&mut sb).unwrap();
        }
        for blur in [9.0, 40.0] {
            let shadow = BoxShadow {
                blur,
                ..BoxShadow::new(Rect::new(40.0, 40.0, 120.0, 90.0), RectRadii::uniform(10.0))
            };
            let color = Color::from_srgb8(0, 0, 0, 120);
            sb.box_shadow(&shadow, Affine::rotate(0.4), color.into())
                .unwrap();
        }
        sb.finish().unwrap();
    }
    let mut pixmap = Pixmap::new(400, 360, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(400, 360);
    params.base_color = Color::TRANSPARENT;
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
        "a steady-state shadow frame allocated ({second:?})"
    );
}
