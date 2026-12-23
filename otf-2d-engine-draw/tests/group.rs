//! Isolated and knockout groups and their drop shadows (D-111): goldens,
//! the engine's Chrome references drawn as drawings, the scene each makes,
//! and invalid shadows as build errors.

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BlendMode, BuildError, ClipShape, Cmyk, Color, Drawing, DropShadow, Limits, Problem,
    Radius, Resources, Step, Style, build, check,
};
use otf_2d_engine_scene::{BlendSpace, LayerOptions, Scene, SceneBuilder};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 160;

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_srgb8(r, g, b, a)
}

fn rect(x: f32, y: f32, width: f32, height: f32, style: Style) -> Step {
    Step::Rect {
        x,
        y,
        width,
        height,
        radius: Radius::None,
        style,
    }
}

/// What a group is, aside from its steps.
#[derive(Default)]
struct Is {
    isolated: bool,
    knockout: bool,
    shadows: Vec<DropShadow>,
    clip: Option<ClipShape>,
}

fn group(is: Is, steps: Vec<Step>) -> Step {
    Step::Group {
        steps,
        transform: Affine::IDENTITY,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        isolated: is.isolated,
        knockout: is.knockout,
        shadows: is.shadows,
        clip: is.clip,
        tag: None,
    }
}

fn drawing(steps: Vec<Step>) -> Drawing {
    Drawing {
        background: Some(Color::WHITE.into()),
        steps,
        ..Drawing::new(WIDTH as f32, HEIGHT as f32)
    }
}

fn built(steps: Vec<Step>) -> Result<Scene, BuildError> {
    let mut scene = Scene::new();
    build(
        &drawing(steps),
        &mut scene,
        &Resources::NONE,
        &Limits::default(),
    )?;
    Ok(scene)
}

fn render(steps: Vec<Step>) -> Image {
    let scene = built(steps).expect("builds");
    let params = RenderParams::new(WIDTH, HEIGHT);
    tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul).expect("tiles");
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    Image::from_rgba8(WIDTH, HEIGHT, pixmap.into_data()).expect("image")
}

/// The boxes of the engine's `tests/chrome/drop_shadows.py`.
fn boxes() -> Vec<Step> {
    let (first, second) = (rgba(230, 180, 40, 255), rgba(24, 42, 196, 128));
    vec![
        rect(50.0, 40.0, 60.0, 50.0, Style::fill(first)),
        rect(90.0, 70.0, 50.0, 40.0, Style::fill(second)),
    ]
}

/// One case of each kind, over a striped page.
fn kinds(isolated: bool, knockout: bool) -> Vec<Step> {
    let blended = |x, color| {
        let style = Style {
            blend: BlendMode::Multiply,
            opacity: 0.8,
            ..Style::fill(color)
        };
        Step::Ellipse {
            cx: x,
            cy: 80.0,
            rx: 46.0,
            ry: 46.0,
            style,
        }
    };
    vec![
        rect(0.0, 50.0, 200.0, 60.0, Style::fill(rgba(250, 204, 21, 255))),
        group(
            Is {
                isolated,
                knockout,
                ..Is::default()
            },
            vec![
                blended(74.0, rgba(43, 127, 255, 255)),
                blended(126.0, rgba(251, 44, 54, 255)),
            ],
        ),
    ]
}

#[test]
fn group_goldens() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("group_isolated", |_| {
        Ok(render(kinds(true, false)))
    }));
    suite.register(GoldenCase::new("group_knockout", |_| {
        Ok(render(kinds(false, true)))
    }));
    suite.register(GoldenCase::new("group_drop_shadow", |_| {
        let is = Is {
            shadows: vec![
                DropShadow::new(6.0, 8.0, 10.0, rgba(0, 0, 0, 150)),
                DropShadow::new(-6.0, -6.0, 0.0, Cmyk::new(0.6, 0.0, 0.4, 0.0)),
            ],
            clip: Some(ClipShape::Ellipse {
                cx: 95.0,
                cy: 75.0,
                rx: 50.0,
                ry: 38.0,
            }),
            ..Is::default()
        };
        Ok(render(vec![group(is, boxes())]))
    }));
    suite.run_or_panic();
}

/// `blur` is twice the length CSS's `drop-shadow()` takes.
#[test]
fn a_group_shadow_is_css_drop_shadow() {
    for (name, shadow) in [
        (
            "drop_soft",
            DropShadow::new(6.0, 8.0, 10.0, rgba(0, 0, 0, 153)),
        ),
        (
            "drop_wide",
            DropShadow::new(0.0, 12.0, 32.0, rgba(0, 0, 0, 230)),
        ),
        (
            "drop_sharp",
            DropShadow::new(-10.0, 6.0, 0.0, rgba(40, 60, 210, 255)),
        ),
    ] {
        let is = Is {
            shadows: vec![shadow],
            ..Is::default()
        };
        let ours = render(vec![group(is, boxes())]);
        let chrome = Image::read_png(format!(
            "{}/../otf-2d-engine-cpu/tests/chrome/{name}.png",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("the reference");
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (a, b) = (ours.pixel(x, y), chrome.pixel(x, y));
                let off = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                assert!(off <= 3, "{name} at ({x}, {y}): {a:?}, Chrome {b:?}");
            }
        }
    }
}

/// Every flag and shadow reaches the scene's layer, under the group's
/// transform.
#[test]
fn a_group_is_one_layer() {
    let turned = Affine::rotate(0.3);
    let mut step = group(
        Is {
            isolated: true,
            knockout: true,
            shadows: vec![DropShadow::new(3.0, 4.0, 5.0, Color::BLACK)],
            clip: None,
        },
        vec![],
    );
    if let Step::Group { transform, .. } = &mut step {
        *transform = turned;
    }
    let mut ours = Scene::new();
    let mut plain = drawing(vec![step]);
    plain.background = None;
    build(&plain, &mut ours, &Resources::NONE, &Limits::default()).unwrap();

    let mut theirs = Scene::new();
    let mut sb = SceneBuilder::new(&mut theirs);
    sb.set_blend_space(BlendSpace::Srgb).unwrap();
    let options = LayerOptions {
        isolated: true,
        knockout: true,
        ..LayerOptions::default()
    };
    let shadow = otf_2d_engine_scene::DropShadow {
        offset: otf_2d_engine_draw::Vec2::new(3.0, 4.0),
        sigma: 2.5,
        ..otf_2d_engine_scene::DropShadow::new(Color::BLACK)
    };
    sb.push_layer_with_shadows(&options, &[shadow], turned, None)
        .unwrap();
    sb.pop_layer().unwrap();
    sb.finish().unwrap();
    assert_eq!(ours, theirs);
}

/// Without any of it a group stays only a transform (D-86).
#[test]
fn a_plain_group_opens_no_layer() {
    let scene = built(vec![group(Is::default(), boxes())]).unwrap();
    assert!(scene.layers().is_empty());
    assert!(kinds(true, false) != kinds(false, false));
    assert!(render(kinds(true, false)) != render(kinds(false, false)));
    assert!(render(kinds(false, true)) != render(kinds(false, false)));
}

#[test]
fn an_invalid_group_shadow_is_an_error_that_names_the_field() {
    let refused = |shadows: Vec<DropShadow>, limits: &Limits| {
        let is = Is {
            shadows,
            ..Is::default()
        };
        let drawing = drawing(vec![group(is, boxes())]);
        let mut scene = Scene::new();
        let error = build(&drawing, &mut scene, &Resources::NONE, limits).expect_err("invalid");
        assert!(scene.is_empty());
        assert_eq!(
            check(&drawing, &Resources::NONE, limits),
            Err(error.clone())
        );
        (error.field, error.problem)
    };
    let good = || DropShadow::new(1.0, 1.0, 1.0, Color::BLACK);
    let limits = Limits::default();
    for (bad, field, problem) in [
        (
            DropShadow::new(f32::NAN, 0.0, 0.0, Color::BLACK),
            "offset_x",
            Problem::NotFinite,
        ),
        (
            DropShadow::new(0.0, f32::INFINITY, 0.0, Color::BLACK),
            "offset_y",
            Problem::NotFinite,
        ),
        (
            DropShadow::new(0.0, 0.0, -1.0, Color::BLACK),
            "blur",
            Problem::Negative,
        ),
        (
            DropShadow::new(0.0, 0.0, 1.0, Cmyk::new(2.0, 0.0, 0.0, 0.0)),
            "color",
            Problem::NotAFraction,
        ),
    ] {
        let expected = (format!("steps[0].shadows[1].{field}"), problem);
        assert_eq!(refused(vec![good(), bad], &limits), expected);
    }
    let one = Limits {
        shadows: 1,
        ..limits
    };
    assert_eq!(
        refused(vec![good(), good()], &one),
        ("steps[0].shadows".into(), Problem::TooMany { limit: 1 })
    );
}
