//! Limits, hostile input and reuse for the drawing API (D3, D4, I-8, I-9).
//!
//! `draw.rs` proves that each bad field is named; this file proves the edges:
//! a drawing exactly at a limit builds and one step past it does not, a
//! refused build changes nothing in an existing scene, rebuilding a drawing
//! into a reset scene is byte-for-byte the same picture and does not grow the
//! arenas, and huge but finite numbers never panic.

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BlendMode, ClipShape, Color, Drawing, Extend, Fill, Fit, ImageRef, Limits, PathData,
    Point, Problem, Radius, Resources, Sampling, Step, Stop, Stroke, Style, Tag, Vec2, build,
    check,
};
use otf_2d_engine_geom::{PathBuilder, Rect};
use otf_2d_engine_scene::{MAX_LAYER_DEPTH, MAX_TAG_DEPTH, Scene};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const SIZE: u32 = 64;

fn ink() -> Color {
    Color::from_srgb8(24, 42, 96, 255)
}

fn accent() -> Color {
    Color::from_srgb8(206, 68, 44, 255)
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Step {
    Step::Rect {
        x,
        y,
        width,
        height,
        radius: Radius::None,
        style: Style::fill(accent()),
    }
}

fn drawing(steps: Vec<Step>) -> Drawing {
    Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: None,
        steps,
    }
}

fn group(steps: Vec<Step>) -> Step {
    Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps,
        transform: Affine::IDENTITY,
        opacity: 1.0,
        blend: otf_2d_engine_draw::BlendMode::SrcOver,
        clip: None,
        tag: None,
    }
}

fn render(scene: &Scene) -> Vec<u8> {
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(
            scene,
            &mut pixmap.as_target(),
            &RenderParams::new(SIZE, SIZE),
        )
        .expect("renders");
    pixmap.into_data()
}

fn built(drawing: &Drawing) -> Scene {
    let mut scene = Scene::new();
    build(drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("builds");
    scene
}

fn refused(drawing: &Drawing, limits: &Limits) -> otf_2d_engine_draw::BuildError {
    let mut scene = Scene::new();
    let error = build(drawing, &mut scene, &Resources::NONE, limits).expect_err("must refuse");
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    error
}

// ------------------------------------------------------------ limits

#[test]
fn limits_accept_exactly_the_limit_and_refuse_one_more() {
    let limits = Limits {
        steps: 3,
        depth: 2,
        path_commands: 4,
        stops: 2,
        text: 8,
        spans: 1,
        text_work: 1_000,
        shadows: 1,
    };

    // Steps, counted through groups.
    let error = refused(&drawing(vec![rect(0.0, 0.0, 4.0, 4.0); 4]), &limits);
    assert_eq!(error.field, "steps[3]");
    assert_eq!(error.problem, Problem::TooMany { limit: 3 });
    let three = drawing(vec![rect(0.0, 0.0, 4.0, 4.0); 3]);
    let mut scene = Scene::new();
    build(&three, &mut scene, &Resources::NONE, &limits).expect("at the limit");

    // Group depth: two nested groups, then three.
    let two = drawing(vec![group(vec![group(vec![rect(0.0, 0.0, 4.0, 4.0)])])]);
    let mut scene = Scene::new();
    build(&two, &mut scene, &Resources::NONE, &limits).expect("two deep");
    let error = refused(
        &drawing(vec![group(vec![group(vec![group(vec![rect(
            0.0, 0.0, 4.0, 4.0,
        )])])])]),
        &limits,
    );
    assert_eq!(error.field, "steps[0].steps[0].steps[0]");
    assert_eq!(error.problem, Problem::TooDeep { limit: 2 });

    // Path commands: a line of four points is four commands.
    let four = Step::Line {
        points: (0..4).map(|i| Point::new(i as f64 * 4.0, 8.0)).collect(),
        style: Style::stroke(Stroke::new(ink(), 1.0)),
    };
    let mut scene = Scene::new();
    build(&drawing(vec![four]), &mut scene, &Resources::NONE, &limits).expect("four");
    let five = Step::Line {
        points: (0..5).map(|i| Point::new(i as f64 * 4.0, 8.0)).collect(),
        style: Style::stroke(Stroke::new(ink(), 1.0)),
    };
    let error = refused(&drawing(vec![five]), &limits);
    assert_eq!(error.problem, Problem::TooMany { limit: 4 });

    // Gradient stops.
    let gradient = |count: usize| {
        drawing(vec![Step::Rect {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 8.0,
            radius: Radius::None,
            style: Style::fill(Fill::Linear {
                from: Point::new(0.0, 0.0),
                to: Point::new(8.0, 8.0),
                stops: vec![Stop::new(0.0, ink()); count],
                extend: Extend::Pad,
            }),
        }])
    };
    let mut scene = Scene::new();
    build(&gradient(2), &mut scene, &Resources::NONE, &limits).expect("two stops");
    let error = refused(&gradient(3), &limits);
    assert_eq!(error.field, "steps[0].style.fill.stops");
    assert_eq!(error.problem, Problem::TooMany { limit: 2 });
}

/// `levels` groups, each faded, clipped and tagged — a layer and a tag
/// apiece — around a faded, clipped, tagged image: the most layers and tags
/// a step can add at its depth.
fn deepest(levels: usize) -> Drawing {
    let mut step = Step::Image {
        image: ImageRef::new(0),
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 8.0,
        fit: Fit::Fill,
        radius: Radius::All(2.0),
        opacity: 0.5,
        sampling: Sampling::Nearest,
        tag: Some(Tag::role("Figure")),
    };
    for _ in 0..levels {
        step = Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![step],
            transform: Affine::IDENTITY,
            opacity: 0.5,
            blend: BlendMode::SrcOver,
            clip: Some(ClipShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 32.0,
                radius: Radius::None,
            }),
            tag: Some(Tag::role("Div")),
        };
    }
    drawing(vec![rect(0.0, 0.0, 4.0, 4.0), step])
}

/// The deepest drawing builds on half the stack a Rust thread gets by
/// default, unoptimised too: what a level costs is a group's locals, not
/// every step kind's.
#[test]
fn the_deepest_drawing_needs_little_stack() {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let limits = Limits {
                depth: Limits::MAX_DEPTH,
                ..Limits::default()
            };
            let images = [(4, 4)];
            let mut scene = Scene::new();
            build(
                &deepest(Limits::MAX_DEPTH),
                &mut scene,
                &Resources::images(&images),
                &limits,
            )
            .expect("builds");
        })
        .expect("a thread")
        .join()
        .expect("it fits");
}

#[test]
fn a_raised_depth_limit_still_fits_the_scene() {
    // The scene nests at most MAX_LAYER_DEPTH layers and MAX_TAG_DEPTH tags.
    // However high a caller sets `depth`, check refuses what the scene would,
    // before the first step is encoded.
    let limits = Limits {
        depth: 10_000,
        ..Limits::default()
    };
    let images = [(4, 4)];
    let resources = Resources::images(&images);
    assert_eq!(
        Limits::MAX_DEPTH,
        MAX_LAYER_DEPTH.min(MAX_TAG_DEPTH) as usize - 1
    );

    let mut scene = Scene::new();
    build(&deepest(Limits::MAX_DEPTH), &mut scene, &resources, &limits)
        .expect("the deepest nesting the scene holds");

    let mut scene = Scene::new();
    let error = build(
        &deepest(Limits::MAX_DEPTH + 1),
        &mut scene,
        &resources,
        &limits,
    )
    .expect_err("one group deeper");
    assert_eq!(
        error.problem,
        Problem::TooDeep {
            limit: Limits::MAX_DEPTH
        }
    );
    assert!(
        error.field.starts_with("steps[1].steps[0]"),
        "{}",
        error.field
    );
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    assert_eq!(
        check(&deepest(Limits::MAX_DEPTH + 1), &resources, &limits),
        Err(error),
        "check refuses what build refuses"
    );

    // Unlayered, untagged groups add nothing to the scene, but the cap is a
    // plain count of groups: simple to state, and it holds for every kind.
    let mut plain = rect(0.0, 0.0, 4.0, 4.0);
    for _ in 0..=Limits::MAX_DEPTH {
        plain = group(vec![plain]);
    }
    let error = refused(&drawing(vec![plain]), &limits);
    assert_eq!(
        error.problem,
        Problem::TooDeep {
            limit: Limits::MAX_DEPTH
        }
    );

    // A limit below the cap is still the caller's.
    let error = refused(
        &deepest(3),
        &Limits {
            depth: 2,
            ..Limits::default()
        },
    );
    assert_eq!(error.problem, Problem::TooDeep { limit: 2 });
}

// ------------------------------------------------------------ reuse

#[test]
fn an_empty_tag_is_refused_before_anything_is_encoded() {
    // An empty role or ID is not a name. The scene builder refuses it, so
    // validation must refuse it first; a valid step before it must not have
    // been appended by the time the error comes back.
    let bad = drawing(vec![
        rect(0.0, 0.0, 10.0, 10.0),
        Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![rect(4.0, 4.0, 8.0, 8.0)],
            transform: Affine::IDENTITY,
            opacity: 0.5,
            blend: otf_2d_engine_draw::BlendMode::SrcOver,
            clip: None,
            tag: Some(Tag {
                id: Some(String::new()),
                ..Tag::default()
            }),
        },
    ]);
    let error = refused(&bad, &Limits::default());
    assert_eq!(error.field, "steps[1].tag");
    assert_eq!(error.problem, Problem::EmptyTag);
}

#[test]
fn a_refused_build_changes_nothing_in_an_existing_scene() {
    let first = drawing(vec![rect(0.0, 0.0, 10.0, 10.0)]);
    let second = drawing(vec![rect(20.0, 20.0, 10.0, 10.0)]);
    let bad = drawing(vec![Step::Rect {
        x: f32::NAN,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        radius: Radius::None,
        style: Style::fill(accent()),
    }]);

    let mut scene = Scene::new();
    build(&first, &mut scene, &Resources::NONE, &Limits::default()).expect("first");
    let after_first = scene.clone();
    build(&second, &mut scene, &Resources::NONE, &Limits::default()).expect("second");
    assert_ne!(scene, after_first, "build appends, it does not replace");

    // The same two drawings built in order into a fresh scene.
    let mut fresh = Scene::new();
    build(&first, &mut fresh, &Resources::NONE, &Limits::default()).expect("first");
    build(&second, &mut fresh, &Resources::NONE, &Limits::default()).expect("second");
    assert_eq!(scene, fresh);

    let before = scene.clone();
    let error = build(&bad, &mut scene, &Resources::NONE, &Limits::default())
        .expect_err("the bad drawing is refused");
    assert_eq!(error.field, "steps[0].x");
    assert_eq!(scene, before, "a refused build touched the scene");
}

/// D-100: a drawing composites in sRGB, so `build` declares it on the
/// scene, and refuses, adding nothing, a scene already holding content that
/// blends in linear light.
#[test]
fn a_drawing_declares_srgb_and_refuses_a_linear_scene_with_content() {
    use otf_2d_engine_scene::{BlendSpace, EncodeError, FillRule, SceneBuilder};

    let drawing = drawing(vec![rect(4.0, 4.0, 20.0, 18.0)]);
    let mut scene = Scene::new();
    build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("fresh");
    assert_eq!(scene.blend_space(), BlendSpace::Srgb);

    let mut linear = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut linear);
        let square = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 4.0, 4.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &otf_2d_engine_scene::Paint::Solid(Color::BLACK.into()),
            &square,
        )
        .unwrap();
        sb.finish().unwrap();
    }
    let before = linear.clone();
    let error = build(&drawing, &mut linear, &Resources::NONE, &Limits::default())
        .expect_err("a linear scene with content");
    assert_eq!(
        error.problem,
        Problem::Encode(EncodeError::BlendSpaceTooLate)
    );
    assert_eq!(linear, before, "a refused build touched the scene");
}

#[test]
fn resetting_and_rebuilding_reuses_the_arenas_and_the_picture() {
    let drawing = drawing(vec![
        rect(4.0, 4.0, 20.0, 18.0),
        Step::Ellipse {
            cx: 40.0,
            cy: 24.0,
            rx: 18.0,
            ry: 12.0,
            style: Style::stroke(Stroke::new(ink(), 3.0)),
        },
        Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![Step::Line {
                points: vec![Point::new(4.0, 54.0), Point::new(60.0, 44.0)],
                style: Style::stroke(Stroke::new(ink(), 2.0)),
            }],
            transform: Affine::rotate_about(0.2, Point::new(32.0, 32.0)),
            opacity: 0.6,
            blend: otf_2d_engine_draw::BlendMode::SrcOver,
            clip: Some(ClipShape::Ellipse {
                cx: 32.0,
                cy: 32.0,
                rx: 28.0,
                ry: 24.0,
            }),
            tag: None,
        },
    ]);
    let fresh = built(&drawing);

    let mut scene = Scene::new();
    build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("first");
    let after_first = render(&scene);
    let first_memory = scene.memory_usage().total();
    assert!(first_memory > 0);

    for round in 0..64 {
        scene.reset();
        build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("again");
        assert_eq!(scene, fresh, "round {round}: stale data after reset");
        assert_eq!(
            scene.memory_usage().total(),
            first_memory,
            "round {round}: the scene grew instead of reusing its arenas"
        );
        assert_eq!(render(&scene), after_first, "round {round}: pixels changed");
    }
}

// ------------------------------------------------------------ allocation

#[test]
fn validation_does_not_allocate_and_a_rebuild_allocates_the_same_each_time() {
    // A drawing with no SVG string and no images, so the validation path has
    // nothing to parse.
    let drawing = drawing(vec![
        rect(4.0, 4.0, 20.0, 18.0),
        group(vec![Step::Path {
            data: PathData::Path(
                PathBuilder::new()
                    .rect(Rect::new(8.0, 40.0, 32.0, 16.0))
                    .build(),
            ),
            style: Style::fill(ink()),
        }]),
    ]);

    // Warm up: first-touch allocations are not steady state.
    check(&drawing, &Resources::NONE, &Limits::default()).expect("valid");
    let (_, counters) = measure(|| check(&drawing, &Resources::NONE, &Limits::default()));
    assert_eq!(
        counters.acquisitions(),
        0,
        "validation allocated on the success path: {counters:?}"
    );

    // `build` is the front-end, not the engine's zero-allocation encoder: it
    // constructs paths, so it allocates. What steady state demands of it is
    // that a rebuild does not allocate *more* and does not grow the scene.
    let mut scene = Scene::new();
    build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("warm build");
    scene.reset();
    let (_, first) = measure(|| build(&drawing, &mut scene, &Resources::NONE, &Limits::default()));
    scene.reset();
    let (_, second) = measure(|| build(&drawing, &mut scene, &Resources::NONE, &Limits::default()));
    assert_eq!(
        second.acquisitions(),
        first.acquisitions(),
        "a rebuild allocated a different amount: first {first:?}, second {second:?}"
    );
    assert_eq!(
        second.deallocations, first.deallocations,
        "a rebuild freed a different amount: first {first:?}, second {second:?}"
    );
    assert!(
        second.acquisitions() > 0,
        "if the front-end became allocation-free, say so in Doc 05 and tighten this test"
    );
}

// ------------------------------------------------------------ huge numbers

#[test]
fn huge_but_finite_coordinates_build_and_render() {
    // Axis-aligned shapes only: a curve of this radius asks the flattener for
    // more segments than a surface can use, which is a separate question from
    // whether the drawing API accepts the value.
    let big = 1e30f32;
    let huge = Drawing {
        width: big,
        height: big,
        background: Some(ink().into()),
        steps: vec![
            Step::Rect {
                x: -big,
                y: -big,
                width: big * 2.0,
                height: big * 2.0,
                radius: Radius::None,
                style: Style::fill(accent()),
            },
            Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![Step::Rect {
                    x: -big,
                    y: -big,
                    width: big * 2.0,
                    height: big * 2.0,
                    radius: Radius::None,
                    style: Style::fill(ink()),
                }],
                transform: Affine::scale(1e6)
                    .then(Affine::translate(Vec2::new(1_000_000.0, -1_000_000.0))),
                opacity: 0.5,
                blend: otf_2d_engine_draw::BlendMode::SrcOver,
                clip: Some(ClipShape::Rect {
                    x: -big,
                    y: -big,
                    width: big * 2.0,
                    height: big * 2.0,
                    radius: Radius::None,
                }),
                tag: None,
            },
        ],
    };
    let scene = built(&huge);
    // The surface is tiny; the drawing is effectively infinite. It must not
    // panic and must not fail to render (I-8).
    let bytes = render(&scene);
    assert_eq!(bytes.len(), (SIZE * SIZE * 4) as usize);
}

#[test]
fn the_largest_finite_curve_coordinates_build() {
    // f32's largest finite value is still finite, so it must build. Flattening
    // a curve that large is stage 3's question, not the drawing API's.
    let extreme = 3.4e38f32;
    let far = drawing(vec![Step::Ellipse {
        cx: extreme,
        cy: -extreme,
        rx: extreme,
        ry: extreme,
        style: Style::stroke(Stroke::new(ink(), 2.0)),
    }]);
    let scene = built(&far);
    assert!(!scene.is_empty());
}
