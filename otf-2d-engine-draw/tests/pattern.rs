//! Pattern fills (D-105): drawn as Canvas and SVG repeat a tile, and checked
//! field by field before anything is encoded.

use std::sync::Arc;

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BuildError, Color, Drawing, Extend, Fill, ImageRef, Ink, Limits, Pattern, Point,
    Problem, Radius, Resources, Step, Stop, Stroke, Style, Tag, build, check,
};
use otf_2d_engine_scene::Scene;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;

const SIZE: u32 = 96;

fn navy() -> Color {
    Color::from_srgb8(24, 42, 96, 255)
}

fn red() -> Color {
    Color::from_srgb8(206, 68, 44, 255)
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

fn drawing(steps: Vec<Step>) -> Drawing {
    Drawing {
        background: Some(Color::WHITE.into()),
        steps,
        ..Drawing::new(SIZE as f32, SIZE as f32)
    }
}

/// A square of a pattern whose tile is one navy square.
fn tiled(change: impl FnOnce(&mut Pattern)) -> Drawing {
    let mut pattern = Pattern::new(
        8.0,
        8.0,
        vec![rect(0.0, 0.0, 4.0, 4.0, Style::fill(navy()))],
    );
    change(&mut pattern);
    drawing(vec![rect(8.0, 8.0, 80.0, 80.0, Style::fill(pattern))])
}

fn scene(drawing: &Drawing) -> Scene {
    let mut scene = Scene::new();
    build(
        drawing,
        &mut scene,
        &Resources::default(),
        &Limits::default(),
    )
    .expect("valid");
    scene
}

fn error(drawing: &Drawing) -> BuildError {
    let mut scene = Scene::new();
    let error = build(
        drawing,
        &mut scene,
        &Resources::default(),
        &Limits::default(),
    )
    .expect_err("must not build");
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    assert_eq!(
        check(drawing, &Resources::default(), &Limits::default()),
        Err(error.clone())
    );
    error
}

fn render(scene: &Scene) -> Result<Image, String> {
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let params = RenderParams::new(SIZE, SIZE);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .map_err(|e| e.to_string())?;
    tiles::tiles_match(scene, &params, PixelFormat::Rgba8Premul)?;
    Image::from_rgba8(SIZE, SIZE, pixmap.into_data()).map_err(|e| e.to_string())
}

#[test]
fn a_tile_repeats_from_the_patterns_origin() {
    let image = render(&scene(&tiled(|_| {}))).unwrap();
    for y in 0..SIZE {
        for x in 0..SIZE {
            let inside = (8..88).contains(&x) && (8..88).contains(&y);
            let shown = inside && x % 8 < 4 && y % 8 < 4;
            let want = if shown { navy().to_srgb8() } else { [255; 4] };
            assert_eq!(image.pixel(x, y), want, "({x}, {y})");
        }
    }
}

/// Dots under a slanted transform, a stencil in two colours sharing one
/// tile, a hatched stroke, and a pattern in a pattern.
fn page() -> Drawing {
    let dots = Pattern::new(
        9.0,
        9.0,
        vec![Step::Ellipse {
            cx: 4.5,
            cy: 4.5,
            rx: 3.0,
            ry: 3.0,
            style: Style::fill(red()),
        }],
    );
    let hatch = Arc::new(Pattern {
        uncolored: true,
        ..Pattern::new(
            6.0,
            6.0,
            vec![rect(0.0, 0.0, 6.0, 2.5, Style::fill(Color::BLACK))],
        )
    });
    let inked = |color: Color| Fill::Pattern {
        pattern: hatch.clone(),
        transform: Affine::rotate(0.7),
        color: Some(color.into()),
    };
    let framed = Pattern {
        x_step: 24.0,
        ..Pattern::new(
            20.0,
            20.0,
            vec![rect(1.0, 1.0, 18.0, 18.0, Style::fill(dots.clone()))],
        )
    };
    drawing(vec![
        rect(
            4.0,
            4.0,
            40.0,
            40.0,
            Style::fill(Fill::Pattern {
                pattern: Arc::new(dots),
                transform: Affine::rotate(0.3),
                color: None,
            }),
        ),
        rect(52.0, 4.0, 40.0, 18.0, Style::fill(inked(navy()))),
        rect(52.0, 26.0, 40.0, 18.0, Style::fill(inked(red()))),
        rect(
            10.0,
            58.0,
            28.0,
            28.0,
            Style::stroke(Stroke::new(inked(navy()), 10.0)),
        ),
        rect(52.0, 52.0, 40.0, 40.0, Style::fill(framed)),
    ])
}

#[test]
fn golden_corpus_matches() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("draw_patterns", |_| {
        render(&scene(&page()))
    }));
    suite.run_or_panic();
}

/// Fills sharing an `Arc` share the scene's pattern; equal ones do not have
/// to.
#[test]
fn a_shared_pattern_is_encoded_once() {
    // Dots twice, being two patterns; the hatch once; the frame once.
    assert_eq!(scene(&page()).patterns().len(), 4);
}

/// A change to a pattern, and the error it must cause.
type Case = (fn(&mut Pattern), &'static str);

#[test]
fn a_bad_field_is_named() {
    let cases: [Case; 10] = [
        (|p| p.x = f32::NAN, "x: must be a finite number"),
        (|p| p.y = f32::INFINITY, "y: must be a finite number"),
        (|p| p.width = 0.0, "width: must be greater than 0"),
        (|p| p.height = -1.0, "height: must be greater than 0"),
        (|p| p.x_step = 0.0, "x_step: must be greater than 0"),
        (|p| p.y_step = f32::NAN, "y_step: must be a finite number"),
        (|p| p.x_step = 0.5, "width: must be between 0 and 4"),
        (|p| p.y_step = 0.25, "height: must be between 0 and 2"),
        (
            |p| p.steps[0] = rect(0.0, 0.0, -4.0, 4.0, Style::fill(navy())),
            "steps[0].width: must not be negative",
        ),
        (
            |p| {
                p.steps[0] = rect(
                    0.0,
                    0.0,
                    4.0,
                    4.0,
                    Style {
                        opacity: 2.0,
                        ..Style::default()
                    },
                )
            },
            "steps[0].style.opacity: must be between 0 and 1",
        ),
    ];
    for (change, want) in cases {
        let message = error(&tiled(change)).to_string();
        assert_eq!(message, format!("steps[0].style.fill.pattern.{want}"));
    }
}

#[test]
fn a_colour_goes_with_a_stencil_and_only_one() {
    let with = |uncolored, color: Option<Ink>, transform| {
        let pattern = Pattern {
            uncolored,
            ..Pattern::new(8.0, 8.0, vec![])
        };
        let fill = Fill::Pattern {
            pattern: Arc::new(pattern),
            transform,
            color,
        };
        drawing(vec![rect(0.0, 0.0, 9.0, 9.0, Style::fill(fill))])
    };
    let some = Some(Ink::Rgb(navy()));
    let id = Affine::IDENTITY;
    let problem = |drawing: &Drawing| error(drawing).to_string();
    assert_eq!(
        problem(&with(true, None, id)),
        "steps[0].style.fill.color: an uncoloured pattern needs a color"
    );
    assert_eq!(
        problem(&with(false, some.clone(), id)),
        "steps[0].style.fill.color: the pattern has its own colours"
    );
    assert_eq!(
        problem(&with(true, some.clone(), Affine::scale(f64::NAN))),
        "steps[0].style.fill.transform: must be a finite number"
    );
    let faded = Ink::Rgb(Color { a: 2.0, ..navy() });
    assert_eq!(
        problem(&with(true, Some(faded), id)),
        "steps[0].style.fill.color: must be between 0 and 1"
    );
    scene(&with(true, some, id));
}

#[test]
fn what_a_pattern_cannot_hold_is_refused_before_encoding() {
    let holding = |uncolored, step| {
        tiled(|pattern| {
            pattern.uncolored = uncolored;
            pattern.steps = vec![Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![step],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: Default::default(),
                clip: None,
                tag: None,
            }];
        })
    };
    let stencil = |step| {
        let mut drawing = holding(true, step);
        let Step::Rect { style, .. } = &mut drawing.steps[0] else {
            unreachable!()
        };
        let Some(Fill::Pattern { color, .. }) = &mut style.fill else {
            unreachable!()
        };
        *color = Some(navy().into());
        error(&drawing)
    };
    let filled = |fill: Fill| rect(0.0, 0.0, 4.0, 4.0, Style::fill(fill));
    let ramp = Fill::Linear {
        from: Point::new(0.0, 0.0),
        to: Point::new(4.0, 0.0),
        stops: vec![Stop::new(0.0, navy())],
        extend: Extend::Pad,
    };
    assert_eq!(
        stencil(filled(ramp)).to_string(),
        "steps[0].style.fill.pattern.steps[0].steps[0].style.fill: \
         an uncoloured pattern cannot hold a step with a gradient"
    );
    assert_eq!(
        stencil(filled(Pattern::new(2.0, 2.0, vec![]).into())).problem,
        Problem::NotInUncolored { what: "a pattern" }
    );
    let image = Step::Image {
        image: ImageRef::new(0),
        x: 0.0,
        y: 0.0,
        width: 4.0,
        height: 4.0,
        fit: Default::default(),
        radius: Radius::None,
        opacity: 1.0,
        sampling: Default::default(),
        tag: None,
    };
    assert_eq!(
        stencil(image).problem,
        Problem::NotInUncolored { what: "an image" }
    );

    let tagged = tiled(|pattern| {
        pattern.steps = vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![],
            transform: Affine::IDENTITY,
            opacity: 1.0,
            blend: Default::default(),
            clip: None,
            tag: Some(Tag {
                role: Some("Figure".into()),
                ..Tag::default()
            }),
        }];
    });
    assert_eq!(
        error(&tagged).to_string(),
        "steps[0].style.fill.pattern.steps[0].tag: a pattern cannot hold a tag"
    );
}

#[test]
fn patterns_count_against_the_limits() {
    let inside =
        |fill: Fill| Pattern::new(8.0, 8.0, vec![rect(0.0, 0.0, 4.0, 4.0, Style::fill(fill))]);
    let two: Fill = inside(inside(navy().into()).into()).into();
    let page = |fill: Fill| drawing(vec![rect(0.0, 0.0, 9.0, 9.0, Style::fill(fill))]);
    scene(&page(two.clone()));
    assert_eq!(
        error(&page(inside(two.clone()).into())).problem,
        Problem::TooDeep { limit: 2 }
    );
    let limited = |limits: Limits| {
        check(&page(two.clone()), &Resources::default(), &limits).map_err(|e| e.problem)
    };
    // Three rects: the page's, and one in each pattern.
    let steps = |steps| Limits {
        steps,
        ..Limits::default()
    };
    assert_eq!(limited(steps(3)), Ok(()));
    assert_eq!(limited(steps(2)), Err(Problem::TooMany { limit: 2 }));
    let shallow = Limits {
        depth: 1,
        ..Limits::default()
    };
    assert_eq!(limited(shallow), Err(Problem::TooDeep { limit: 1 }));
}

/// At the deepest nesting allowed, with every level faded, a pattern still
/// fits the scene's layer stack.
#[test]
fn the_deepest_drawing_with_a_pattern_builds() {
    let faded = |fill: Fill| {
        rect(
            0.0,
            0.0,
            9.0,
            9.0,
            Style {
                opacity: 0.5,
                ..Style::fill(fill)
            },
        )
    };
    let nested = |groups: usize| {
        let pattern = Pattern::new(8.0, 8.0, vec![faded(navy().into())]);
        let mut step = faded(pattern.into());
        for _ in 0..groups {
            step = Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![step],
                transform: Affine::IDENTITY,
                opacity: 0.5,
                blend: Default::default(),
                clip: None,
                tag: None,
            };
        }
        drawing(vec![step])
    };
    let limits = Limits {
        depth: usize::MAX,
        ..Limits::default()
    };
    let build = |drawing: &Drawing| {
        let mut scene = Scene::new();
        build(drawing, &mut scene, &Resources::default(), &limits).map_err(|e| e.problem)
    };
    assert_eq!(build(&nested(Limits::MAX_DEPTH - 1)), Ok(()));
    assert_eq!(
        build(&nested(Limits::MAX_DEPTH)),
        Err(Problem::TooDeep {
            limit: Limits::MAX_DEPTH
        })
    );
}
