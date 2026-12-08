//! The drawing API end to end (DA.1, TF.1).
//!
//! What a drawing must mean: it renders byte-identical to the scene a person
//! would build by hand with `SceneBuilder`; every bad field is an error that
//! names it, and leaves the scene untouched; limits hold; and nothing a
//! hostile caller sends can panic.

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BuildError, Cap, ClipShape, Cmyk, Color, Dash, Drawing, Extend, Fill, Ink, Join,
    Limits, OverprintMode, Path, PathBuilder, PathData, Point, Problem, ProcessColor, Radius, Step,
    Stop, Stroke, Style, Tag, Vec2, build, check,
};
use otf_2d_engine_geom::{Rect, RectRadii};
use otf_2d_engine_scene::{
    ColorStop, ContentTag, DrawOptions, FillRule, Paint, PaintColor, Scene, SceneBuilder,
    StrokeStyle,
};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use proptest::prelude::*;

const SIZE: u32 = 96;

fn ink() -> Color {
    Color::from_srgb8(24, 42, 96, 255)
}

fn accent() -> Color {
    Color::from_srgb8(206, 68, 44, 255)
}

fn green() -> Color {
    Color::from_srgb8(30, 160, 90, 255)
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
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(Color::WHITE.into()),
        steps,
    }
}

fn built(drawing: &Drawing) -> Scene {
    let mut scene = Scene::new();
    build(drawing, &mut scene, &Limits::default()).expect("builds");
    scene
}

fn by_hand(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(Color::WHITE.into()),
            &PathBuilder::new()
                .rect(Rect::new(0.0, 0.0, SIZE as f64, SIZE as f64))
                .build(),
        )
        .unwrap();
        build(&mut sb);
        sb.finish().unwrap();
    }
    scene
}

fn render(scene: &Scene) -> Vec<u8> {
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(
            scene,
            &mut pixmap.as_target(),
            &RenderParams::new(SIZE, SIZE),
        )
        .expect("render");
    pixmap.into_data()
}

fn error(drawing: &Drawing) -> BuildError {
    let mut scene = Scene::new();
    let error = build(drawing, &mut scene, &Limits::default()).expect_err("must not build");
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    error
}

// ------------------------------------------------------------ plain data

#[test]
fn steps_are_plain_data() {
    static_assertions::assert_impl_all!(Drawing: Clone, PartialEq, Send, Sync);
    static_assertions::assert_impl_all!(Step: Clone, PartialEq, Send, Sync);
    let a = drawing(vec![rect(1.0, 2.0, 3.0, 4.0, Style::fill(ink()))]);
    let b = a.clone();
    assert_eq!(a, b);
}

// ------------------------------------------------------------ the same as by hand

#[test]
fn a_drawing_renders_as_the_same_scene_built_by_hand() {
    let star = {
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(48.0, 8.0))
            .line_to(Point::new(72.0, 88.0))
            .line_to(Point::new(8.0, 36.0))
            .line_to(Point::new(88.0, 36.0))
            .line_to(Point::new(24.0, 88.0))
            .close();
        builder.build()
    };
    let turn = Affine::rotate_about(0.3, Point::new(48.0, 48.0));
    let stops = vec![Stop::new(0.0, accent()), Stop::new(1.0, green())];
    let dash = Dash::new(&[6.0, 3.0], 1.0);
    let ours = drawing(vec![
        Step::Rect {
            x: 8.0,
            y: 8.0,
            width: 50.0,
            height: 30.0,
            radius: Radius::Each {
                tl: 2.0,
                tr: 10.0,
                br: 4.0,
                bl: 0.0,
            },
            style: Style {
                stroke: Some(Stroke {
                    join: Join::Bevel,
                    ..Stroke::new(ink(), 3.0)
                }),
                ..Style::fill(Fill::Linear {
                    from: Point::new(8.0, 8.0),
                    to: Point::new(58.0, 38.0),
                    stops: stops.clone(),
                    extend: Extend::Pad,
                })
            },
        },
        Step::Ellipse {
            cx: 60.0,
            cy: 60.0,
            rx: 26.0,
            ry: 14.0,
            style: Style {
                transform: turn,
                opacity: 0.6,
                ..Style::fill(Fill::Radial {
                    center: Point::new(60.0, 60.0),
                    radius: 26.0,
                    stops: stops.clone(),
                    extend: Extend::Reflect,
                })
            },
        },
        Step::Line {
            points: vec![
                Point::new(4.0, 90.0),
                Point::new(40.0, 70.0),
                Point::new(90.0, 92.0),
            ],
            style: Style::stroke(Stroke {
                cap: Cap::Round,
                dash: Some(dash.clone()),
                ..Stroke::new(accent(), 2.5)
            }),
        },
        Step::Group {
            steps: vec![Step::Path {
                data: PathData::Path(star.clone()),
                style: Style::fill(ink()),
            }],
            transform: Affine::translate(Vec2::new(4.0, -2.0)),
            opacity: 0.5,
            blend: BlendMode::SrcOver,
            clip: Some(ClipShape::Ellipse {
                cx: 48.0,
                cy: 48.0,
                rx: 40.0,
                ry: 30.0,
            }),
            tag: None,
        },
    ]);

    let hand = by_hand(|sb| {
        let interned = |sb: &mut SceneBuilder<'_>| {
            sb.intern_stops(&[ColorStop::new(0.0, accent()), ColorStop::new(1.0, green())])
                .unwrap()
        };
        // The rounded rect: gradient fill, then a bevelled stroke.
        let card = PathBuilder::new()
            .rounded_rect(
                Rect::new(8.0, 8.0, 58.0, 38.0),
                RectRadii::new(2.0, 10.0, 4.0, 0.0),
            )
            .build();
        let stops = interned(sb);
        let gradient = Paint::LinearGradient {
            start: Point::new(8.0, 8.0),
            end: Point::new(58.0, 38.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &gradient, &card)
            .unwrap();
        let mut bevel = StrokeStyle::new(3.0);
        bevel.join = Join::Bevel;
        sb.stroke(&bevel, Affine::IDENTITY, &Paint::Solid(ink().into()), &card)
            .unwrap();
        // The turned ellipse at 0.6.
        sb.push_layer(BlendMode::SrcOver, 0.6, Affine::IDENTITY, None)
            .unwrap();
        let stops = interned(sb);
        let radial = Paint::RadialGradient {
            center: Point::new(60.0, 60.0),
            radius: 26.0,
            focal: None,
            stops,
            extend: Extend::Reflect,
        };
        let ellipse = PathBuilder::new()
            .ellipse(Point::new(60.0, 60.0), Vec2::new(26.0, 14.0))
            .build();
        sb.fill(FillRule::NonZero, turn, &radial, &ellipse).unwrap();
        sb.pop_layer().unwrap();
        // The dashed line.
        let mut line = PathBuilder::new();
        line.move_to(Point::new(4.0, 90.0))
            .line_to(Point::new(40.0, 70.0))
            .line_to(Point::new(90.0, 92.0));
        let mut dashed = StrokeStyle::new(2.5);
        dashed.start_cap = Cap::Round;
        dashed.end_cap = Cap::Round;
        dashed.dash = Some(dash.clone());
        sb.stroke(
            &dashed,
            Affine::IDENTITY,
            &Paint::Solid(accent().into()),
            &line.build(),
        )
        .unwrap();
        // The clipped, faded group.
        let moved = Affine::translate(Vec2::new(4.0, -2.0));
        let clip = PathBuilder::new()
            .ellipse(Point::new(48.0, 48.0), Vec2::new(40.0, 30.0))
            .build();
        sb.push_layer(BlendMode::SrcOver, 0.5, moved, Some(&clip))
            .unwrap();
        sb.fill(FillRule::NonZero, moved, &Paint::Solid(ink().into()), &star)
            .unwrap();
        sb.pop_layer().unwrap();
    });

    let (ours, hand) = (render(&built(&ours)), render(&hand));
    assert!(ours == hand, "the drawing and the hand-built scene differ");
}

#[test]
fn group_transforms_compose_from_the_inside_out() {
    let inner = Affine::rotate_about(0.5, Point::new(20.0, 20.0));
    let outer = Affine::scale(1.5).then(Affine::translate(Vec2::new(10.0, 4.0)));
    let step_turn = Affine::translate(Vec2::new(3.0, 1.0));
    let ours = drawing(vec![Step::Group {
        steps: vec![Step::Group {
            steps: vec![rect(
                10.0,
                10.0,
                20.0,
                12.0,
                Style {
                    transform: step_turn,
                    ..Style::fill(accent())
                },
            )],
            transform: inner,
            opacity: 1.0,
            blend: BlendMode::SrcOver,
            clip: None,
            tag: None,
        }],
        transform: outer,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    }]);
    let hand = by_hand(|sb| {
        let path = PathBuilder::new()
            .rect(Rect::new(10.0, 10.0, 30.0, 22.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            step_turn.then(inner).then(outer),
            &Paint::Solid(accent().into()),
            &path,
        )
        .unwrap();
    });
    assert!(render(&built(&ours)) == render(&hand));
}

#[test]
fn full_opacity_and_unclipped_groups_add_no_layer() {
    let scene = built(&drawing(vec![Step::Group {
        steps: vec![rect(0.0, 0.0, 10.0, 10.0, Style::fill(ink()))],
        transform: Affine::IDENTITY,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    }]));
    assert_eq!(scene.layers().len(), 0);
    assert!(!scene.is_empty());
}

#[test]
fn what_cannot_show_is_not_encoded() {
    let empty = |steps| {
        let scene = built(&Drawing {
            background: None,
            ..drawing(steps)
        });
        assert!(scene.is_empty());
    };
    empty(vec![rect(0.0, 0.0, 10.0, 10.0, Style::default())]);
    empty(vec![rect(
        0.0,
        0.0,
        10.0,
        10.0,
        Style {
            opacity: 0.0,
            ..Style::fill(ink())
        },
    )]);
    empty(vec![Step::Group {
        steps: vec![rect(0.0, 0.0, 10.0, 10.0, Style::fill(ink()))],
        transform: Affine::IDENTITY,
        opacity: 0.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    }]);
}

// ------------------------------------------------------------ print and tags

fn gold() -> Ink {
    Ink::Spot {
        name: "PANTONE 871 C".into(),
        tint: 0.8,
        alternate: ProcessColor::Cmyk(Cmyk::new(0.2, 0.3, 0.6, 0.1)),
    }
}

#[test]
fn print_colours_and_overprint_reach_the_scene_as_given() {
    // CMYK, a spot and overprint are for vector writers: the scene must
    // carry them exactly as a hand-built one would, not as RGB.
    let cyan = Cmyk::new(1.0, 0.0, 0.0, 0.0);
    let ours = Drawing {
        background: None,
        ..drawing(vec![rect(
            8.0,
            8.0,
            40.0,
            30.0,
            Style {
                stroke: Some(Stroke::new(gold(), 4.0)),
                overprint: Some(OverprintMode::Nonzero),
                ..Style::fill(Fill::Linear {
                    from: Point::new(8.0, 0.0),
                    to: Point::new(48.0, 0.0),
                    stops: vec![Stop::new(0.0, cyan), Stop::new(1.0, gold())],
                    extend: Extend::Pad,
                })
            },
        )])
    };
    let mut hand = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut hand);
        let path = PathBuilder::new()
            .rect(Rect::new(8.0, 8.0, 48.0, 38.0))
            .build();
        let options = DrawOptions::overprint(OverprintMode::Nonzero);
        let spot = sb.spot("PANTONE 871 C").unwrap();
        let gold = PaintColor::Spot {
            spot,
            tint: 0.8,
            alternate: ProcessColor::Cmyk(Cmyk::new(0.2, 0.3, 0.6, 0.1)),
        };
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, PaintColor::Process(ProcessColor::Cmyk(cyan))),
                ColorStop::new(1.0, gold),
            ])
            .unwrap();
        let gradient = Paint::LinearGradient {
            start: Point::new(8.0, 0.0),
            end: Point::new(48.0, 0.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill_with(
            FillRule::NonZero,
            Affine::IDENTITY,
            &gradient,
            &path,
            &options,
        )
        .unwrap();
        sb.spot("PANTONE 871 C").unwrap();
        sb.stroke_with(
            &StrokeStyle::new(4.0),
            Affine::IDENTITY,
            &Paint::Solid(gold),
            &path,
            &options,
        )
        .unwrap();
        sb.finish().unwrap();
    }
    assert_eq!(built(&ours), hand);
    // And it renders: the spot through its alternate, CMYK naively.
    render(&built(&ours));
}

#[test]
fn a_tagged_group_wraps_its_layer_in_the_tag() {
    let tag = Tag {
        role: Some("Figure".into()),
        id: Some("chart".into()),
        alt: Some("Sales by month".into()),
        lang: Some("ta-IN".into()),
    };
    let ours = Drawing {
        background: None,
        ..drawing(vec![
            Step::Group {
                steps: vec![rect(0.0, 0.0, 10.0, 10.0, Style::fill(ink()))],
                transform: Affine::IDENTITY,
                opacity: 0.5,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(tag),
            },
            Step::Group {
                steps: vec![rect(20.0, 0.0, 10.0, 10.0, Style::fill(ink()))],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(Tag::role("Artifact")),
            },
        ])
    };
    let mut hand = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut hand);
        let square = |x: f64| {
            PathBuilder::new()
                .rect(Rect::new(x, 0.0, x + 10.0, 10.0))
                .build()
        };
        sb.push_tag(&ContentTag {
            role: Some("Figure"),
            id: Some("chart"),
            alt: Some("Sales by month"),
            lang: Some("ta-IN"),
        })
        .unwrap();
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(ink().into()),
            &square(0.0),
        )
        .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_tag().unwrap();
        // A tag needs no layer: at full opacity it wraps the draws alone.
        sb.push_tag(&ContentTag::role("Artifact")).unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(ink().into()),
            &square(20.0),
        )
        .unwrap();
        sb.pop_tag().unwrap();
        sb.finish().unwrap();
    }
    assert_eq!(built(&ours), hand);
}

// ------------------------------------------------------------ errors

#[test]
fn every_bad_field_is_an_error_that_names_it() {
    let cases: Vec<(Drawing, &str, Problem)> = vec![
        (Drawing::new(f32::NAN, 10.0), "width", Problem::NotFinite),
        (Drawing::new(10.0, 0.0), "height", Problem::NotPositive),
        (
            drawing(vec![rect(0.0, 0.0, -1.0, 4.0, Style::fill(ink()))]),
            "steps[0].width",
            Problem::Negative,
        ),
        (
            drawing(vec![
                rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink())),
                rect(
                    0.0,
                    0.0,
                    1.0,
                    1.0,
                    Style {
                        opacity: 1.5,
                        ..Style::fill(ink())
                    },
                ),
            ]),
            "steps[1].style.opacity",
            Problem::NotAFraction,
        ),
        (
            drawing(vec![Step::Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0,
                radius: Radius::Each {
                    tl: 0.0,
                    tr: f32::INFINITY,
                    br: 0.0,
                    bl: 0.0,
                },
                style: Style::fill(ink()),
            }]),
            "steps[0].radius.tr",
            Problem::NotFinite,
        ),
        (
            drawing(vec![Step::Ellipse {
                cx: 0.0,
                cy: 0.0,
                rx: -2.0,
                ry: 1.0,
                style: Style::fill(ink()),
            }]),
            "steps[0].rx",
            Problem::Negative,
        ),
        (
            drawing(vec![Step::Line {
                points: vec![Point::new(0.0, 0.0)],
                style: Style::stroke(Stroke::new(ink(), 1.0)),
            }]),
            "steps[0].points",
            Problem::TooFewPoints,
        ),
        (
            drawing(vec![Step::Line {
                points: vec![Point::new(0.0, 0.0), Point::new(f64::NAN, 1.0)],
                style: Style::stroke(Stroke::new(ink(), 1.0)),
            }]),
            "steps[0].points[1]",
            Problem::NotFinite,
        ),
        (
            drawing(vec![Step::Line {
                points: vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)],
                style: Style::fill(ink()),
            }]),
            "steps[0].style.fill",
            Problem::FillOnLine,
        ),
        (
            drawing(vec![Step::Path {
                data: PathData::Path({
                    let mut b = PathBuilder::new();
                    b.move_to(Point::new(0.0, 0.0))
                        .line_to(Point::new(f64::INFINITY, 0.0));
                    b.build()
                }),
                style: Style::fill(ink()),
            }]),
            "steps[0].data",
            Problem::NotFinite,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::stroke(Stroke::new(ink(), -1.0)),
            )]),
            "steps[0].style.stroke.width",
            Problem::Negative,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::stroke(Stroke {
                    dash: Some(Dash::new(&[2.0, f32::NAN], 0.0)),
                    ..Stroke::new(ink(), 1.0)
                }),
            )]),
            "steps[0].style.stroke.dash.pattern[1]",
            Problem::NotFinite,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Fill::Linear {
                    from: Point::new(0.0, 0.0),
                    to: Point::new(1.0, 0.0),
                    stops: vec![],
                    extend: Extend::Pad,
                }),
            )]),
            "steps[0].style.fill.stops",
            Problem::NoStops,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Fill::Radial {
                    center: Point::new(0.0, 0.0),
                    radius: 4.0,
                    stops: vec![Stop::new(0.6, ink()), Stop::new(0.2, accent())],
                    extend: Extend::Pad,
                }),
            )]),
            "steps[0].style.fill.stops[1].offset",
            Problem::StopsOutOfOrder,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Color::from_premul_f32(
                    0.5,
                    f32::NAN,
                    0.0,
                    1.0,
                    Color::BLACK.space,
                )),
            )]),
            "steps[0].style.fill",
            Problem::NotFinite,
        ),
        (
            drawing(vec![Step::Group {
                steps: vec![
                    rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink())),
                    rect(
                        0.0,
                        0.0,
                        1.0,
                        1.0,
                        Style::stroke(Stroke::new(ink(), f32::NAN)),
                    ),
                ],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: None,
            }]),
            "steps[0].steps[1].style.stroke.width",
            Problem::NotFinite,
        ),
        (
            drawing(vec![Step::Group {
                steps: vec![],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: Some(ClipShape::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: -3.0,
                    height: 1.0,
                    radius: Radius::None,
                }),
                tag: None,
            }]),
            "steps[0].clip.width",
            Problem::Negative,
        ),
        (
            drawing(vec![Step::Group {
                steps: vec![],
                transform: Affine::translate(Vec2::new(f64::NAN, 0.0)),
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: None,
            }]),
            "steps[0].transform",
            Problem::NotFinite,
        ),
        (
            Drawing {
                background: Some(
                    Color::from_premul_f32(0.0, 0.0, 0.0, 2.0, Color::BLACK.space).into(),
                ),
                ..Drawing::new(4.0, 4.0)
            },
            "background",
            Problem::NotAFraction,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Cmyk::new(0.0, 1.2, 0.0, 0.0)),
            )]),
            "steps[0].style.fill",
            Problem::NotAFraction,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Ink::Spot {
                    name: String::new(),
                    tint: 1.0,
                    alternate: ProcessColor::Rgb(ink()),
                }),
            )]),
            "steps[0].style.fill.name",
            Problem::Empty,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::stroke(Stroke::new(
                    Ink::Spot {
                        name: "Gold".into(),
                        tint: f32::NAN,
                        alternate: ProcessColor::Rgb(ink()),
                    },
                    1.0,
                )),
            )]),
            "steps[0].style.stroke.fill.tint",
            Problem::NotFinite,
        ),
        (
            drawing(vec![Step::Group {
                steps: vec![],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(Tag {
                    alt: Some("no role".into()),
                    ..Tag::default()
                }),
            }]),
            "steps[0].tag",
            Problem::EmptyTag,
        ),
    ];
    for (drawing, field, problem) in cases {
        let error = error(&drawing);
        assert_eq!(error.field, field, "{error}");
        assert_eq!(error.problem, problem, "{error}");
        assert_eq!(check(&drawing, &Limits::default()), Err(error));
    }
}

#[test]
fn an_error_reads_as_field_then_problem() {
    let error = error(&drawing(vec![
        rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink())),
        rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink())),
        rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink())),
        rect(
            0.0,
            0.0,
            1.0,
            1.0,
            Style {
                opacity: -0.5,
                ..Style::fill(ink())
            },
        ),
    ]));
    assert_eq!(
        error.to_string(),
        "steps[3].style.opacity: must be between 0 and 1"
    );
}

#[test]
fn limits_hold() {
    let limits = Limits {
        steps: 3,
        depth: 2,
        path_commands: 4,
        stops: 2,
    };
    let refused = |drawing: Drawing| {
        let mut scene = Scene::new();
        let error = build(&drawing, &mut scene, &limits).expect_err("over a limit");
        assert!(scene.is_empty());
        error
    };
    let one = || rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink()));
    let group = |steps| Step::Group {
        steps,
        transform: Affine::IDENTITY,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    };

    // Steps count inside groups too.
    let error = refused(drawing(vec![one(), group(vec![one(), one()])]));
    assert_eq!(error.field, "steps[1].steps[1]");
    assert_eq!(error.problem, Problem::TooMany { limit: 3 });
    let mut scene = Scene::new();
    build(
        &drawing(vec![one(), group(vec![one()])]),
        &mut scene,
        &limits,
    )
    .expect("at the limit");

    let error = refused(drawing(vec![group(vec![group(vec![group(vec![])])])]));
    assert_eq!(error.field, "steps[0].steps[0].steps[0]");
    assert_eq!(error.problem, Problem::TooDeep { limit: 2 });

    let error = refused(drawing(vec![Step::Line {
        points: (0..5).map(|i| Point::new(i as f64, 0.0)).collect(),
        style: Style::stroke(Stroke::new(ink(), 1.0)),
    }]));
    assert_eq!(error.field, "steps[0].points");

    let error = refused(drawing(vec![Step::Path {
        data: PathData::Path(
            PathBuilder::new()
                .rect(Rect::new(0.0, 0.0, 1.0, 1.0))
                .rect(Rect::new(0.0, 0.0, 1.0, 1.0))
                .build(),
        ),
        style: Style::fill(ink()),
    }]));
    assert_eq!(error.field, "steps[0].data");

    let error = refused(drawing(vec![rect(
        0.0,
        0.0,
        1.0,
        1.0,
        Style::fill(Fill::Linear {
            from: Point::new(0.0, 0.0),
            to: Point::new(1.0, 0.0),
            stops: vec![Stop::new(0.0, ink()); 3],
            extend: Extend::Pad,
        }),
    )]));
    assert_eq!(error.field, "steps[0].style.fill.stops");
    assert_eq!(error.problem, Problem::TooMany { limit: 2 });
}

#[test]
fn the_default_limits_are_doc_05s() {
    assert_eq!(
        Limits::default(),
        Limits {
            steps: 10_000,
            depth: 32,
            path_commands: 100_000,
            stops: 256,
        }
    );
}

// ------------------------------------------------------------ hostile input

fn any_f32() -> impl Strategy<Value = f32> {
    prop_oneof![
        8 => -200.0f32..200.0,
        1 => Just(f32::NAN),
        1 => Just(f32::INFINITY),
        1 => Just(-1.0f32),
        1 => Just(0.0f32),
        1 => Just(1e30f32),
    ]
}

fn any_color() -> BoxedStrategy<Color> {
    (any_f32(), any_f32(), any_f32(), any_f32())
        .prop_map(|(r, g, b, a)| Color::from_premul_f32(r, g, b, a, Color::BLACK.space))
        .boxed()
}

fn any_ink() -> BoxedStrategy<Ink> {
    prop_oneof![
        any_color().prop_map(Ink::Rgb),
        (any_f32(), any_f32(), any_f32(), any_f32())
            .prop_map(|(c, m, y, k)| Ink::Cmyk(Cmyk::new(c, m, y, k))),
        (prop_oneof![Just(""), Just("Gold")], any_f32(), any_color()).prop_map(
            |(name, tint, alternate)| Ink::Spot {
                name: name.into(),
                tint,
                alternate: ProcessColor::Rgb(alternate),
            }
        ),
    ]
    .boxed()
}

fn any_fill() -> BoxedStrategy<Fill> {
    prop_oneof![
        any_ink().prop_map(Fill::Color),
        (
            any_f32(),
            any_f32(),
            prop::collection::vec((any_f32(), any_ink()), 0..4)
        )
            .prop_map(|(a, b, stops)| Fill::Linear {
                from: Point::new(a as f64, 0.0),
                to: Point::new(b as f64, 50.0),
                stops: stops.into_iter().map(|(o, c)| Stop::new(o, c)).collect(),
                extend: Extend::Repeat,
            }),
        (
            any_f32(),
            prop::collection::vec((any_f32(), any_ink()), 0..4)
        )
            .prop_map(|(radius, stops)| Fill::Radial {
                center: Point::new(40.0, 40.0),
                radius,
                stops: stops.into_iter().map(|(o, c)| Stop::new(o, c)).collect(),
                extend: Extend::Pad,
            }),
    ]
    .boxed()
}

fn any_style() -> BoxedStrategy<Style> {
    (
        prop::option::of(any_fill()),
        prop::option::of((any_fill(), any_f32())),
        any_f32(),
        any_f32(),
    )
        .prop_map(|(fill, stroke, opacity, turn)| Style {
            fill,
            stroke: stroke.map(|(fill, width)| Stroke::new(fill, width)),
            opacity,
            transform: Affine::rotate_about(turn as f64, Point::new(40.0, 40.0)),
            ..Style::default()
        })
        .boxed()
}

fn any_step() -> BoxedStrategy<Step> {
    let leaf = prop_oneof![
        (
            any_f32(),
            any_f32(),
            any_f32(),
            any_f32(),
            any_f32(),
            any_style()
        )
            .prop_map(|(x, y, width, height, r, style)| Step::Rect {
                x,
                y,
                width,
                height,
                radius: Radius::All(r),
                style,
            }),
        (any_f32(), any_f32(), any_f32(), any_f32(), any_style()).prop_map(
            |(cx, cy, rx, ry, style)| Step::Ellipse {
                cx,
                cy,
                rx,
                ry,
                style
            }
        ),
        (
            prop::collection::vec((any_f32(), any_f32()), 0..5),
            any_style()
        )
            .prop_map(|(points, style)| Step::Line {
                points: points
                    .into_iter()
                    .map(|(x, y)| Point::new(x as f64, y as f64))
                    .collect(),
                style,
            }),
    ]
    .boxed();
    leaf.prop_recursive(3, 24, 4, |inner| {
        (
            prop::collection::vec(inner, 0..4),
            any_f32(),
            any_f32(),
            prop::option::of((any_f32(), any_f32())),
        )
            .prop_map(|(steps, opacity, scale, clip)| Step::Group {
                steps,
                transform: Affine::scale(scale as f64),
                opacity,
                blend: BlendMode::SrcOver,
                clip: clip.map(|(rx, ry)| ClipShape::Ellipse {
                    cx: 40.0,
                    cy: 40.0,
                    rx,
                    ry,
                }),
                tag: None,
            })
    })
    .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Whatever arrives builds or is refused, never panics; what builds
    /// renders; what is refused leaves the scene empty.
    #[test]
    fn any_drawing_builds_or_is_refused(steps in prop::collection::vec(any_step(), 0..6)) {
        let drawing = Drawing { width: 64.0, height: 64.0, background: None, steps };
        let mut scene = Scene::new();
        match build(&drawing, &mut scene, &Limits::default()) {
            Ok(()) => {
                let mut pixmap = Pixmap::new(64, 64, PixelFormat::Rgba8Premul);
                CpuRenderer::new()
                    .render(&scene, &mut pixmap.as_target(), &RenderParams::new(64, 64))
                    .expect("a built drawing renders");
            }
            Err(error) => {
                prop_assert!(scene.is_empty());
                prop_assert!(!error.field.is_empty());
            }
        }
    }
}

// ------------------------------------------------------------ golden cases

fn golden(drawing: Drawing) -> Result<Image, String> {
    let mut scene = Scene::new();
    build(&drawing, &mut scene, &Limits::default()).map_err(|e| e.to_string())?;
    Image::from_rgba8(SIZE, SIZE, render(&scene)).map_err(|e| e.to_string())
}

fn stops() -> Vec<Stop> {
    vec![
        Stop::new(0.0, accent()),
        Stop::new(0.5, Color::from_srgb8(250, 220, 90, 255)),
        Stop::new(1.0, green()),
    ]
}

fn star() -> Path {
    let mut builder = PathBuilder::new();
    for index in 0..5 {
        let angle =
            (index * 2) as f64 * core::f64::consts::TAU / 5.0 - core::f64::consts::FRAC_PI_2;
        let p = Point::new(48.0 + 40.0 * angle.cos(), 50.0 + 40.0 * angle.sin());
        if index == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
    builder.close();
    builder.build()
}

macro_rules! golden_cases {
    ($suite:expr; $( $name:ident = $drawing:expr; )*) => {
        $(
            fn $name(_bypass_caches: bool) -> Result<Image, String> {
                golden($drawing)
            }
            $suite.register(GoldenCase::new(stringify!($name), $name));
        )*
    };
}

#[test]
fn draw_golden_corpus() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    golden_cases! { suite;
        draw_rect_radius = drawing(vec![
            Step::Rect { x: 8.0, y: 8.0, width: 80.0, height: 36.0, radius: Radius::All(12.0),
                style: Style::fill(ink()) },
            Step::Rect { x: 8.0, y: 52.0, width: 80.0, height: 36.0,
                radius: Radius::Each { tl: 0.0, tr: 18.0, br: 4.0, bl: 30.0 },
                style: Style { stroke: Some(Stroke::new(ink(), 3.0)), ..Style::fill(accent()) } },
        ]);
        draw_ellipse_and_line = drawing(vec![
            Step::Ellipse { cx: 48.0, cy: 40.0, rx: 40.0, ry: 24.0,
                style: Style { stroke: Some(Stroke::new(ink(), 2.0)), ..Style::fill(green()) } },
            Step::Line {
                points: vec![Point::new(8.0, 88.0), Point::new(30.0, 66.0), Point::new(60.0, 84.0), Point::new(90.0, 62.0)],
                style: Style::stroke(Stroke { cap: Cap::Round, join: Join::DEFAULT_MITER,
                    dash: Some(Dash::new(&[8.0, 4.0], 0.0)), ..Stroke::new(accent(), 4.0) }),
            },
        ]);
        draw_path_gradients = drawing(vec![
            Step::Path { data: PathData::Path(star()), style: Style::fill(Fill::Linear {
                from: Point::new(8.0, 10.0), to: Point::new(88.0, 90.0), stops: stops(), extend: Extend::Pad }) },
            Step::Ellipse { cx: 70.0, cy: 70.0, rx: 20.0, ry: 20.0, style: Style::fill(Fill::Radial {
                center: Point::new(70.0, 70.0), radius: 20.0, stops: stops(), extend: Extend::Reflect }) },
        ]);
        draw_opacity_and_rotation = drawing(vec![
            rect(0.0, 40.0, 96.0, 16.0, Style::fill(ink())),
            rect(20.0, 20.0, 56.0, 56.0, Style {
                stroke: Some(Stroke::new(green(), 8.0)),
                opacity: 0.6,
                transform: Affine::rotate_about(0.5, Point::new(48.0, 48.0)),
                ..Style::fill(accent())
            }),
        ]);
        draw_group_clip_opacity = drawing(vec![
            rect(0.0, 0.0, 96.0, 30.0, Style::fill(ink())),
            Step::Group {
                steps: vec![
                    rect(0.0, 0.0, 96.0, 96.0, Style::fill(accent())),
                    Step::Ellipse { cx: 48.0, cy: 60.0, rx: 30.0, ry: 20.0, style: Style::fill(green()) },
                ],
                transform: Affine::rotate_about(0.25, Point::new(48.0, 48.0)),
                opacity: 0.7,
                blend: BlendMode::SrcOver,
                clip: Some(ClipShape::Rect { x: 16.0, y: 16.0, width: 64.0, height: 64.0, radius: Radius::All(14.0) }),
                tag: None,
            },
        ]);
        draw_background_gradient = Drawing {
            background: Some(Fill::Linear { from: Point::new(0.0, 0.0), to: Point::new(0.0, 96.0),
                stops: stops(), extend: Extend::Pad }),
            ..drawing(vec![rect(24.0, 24.0, 48.0, 48.0, Style::stroke(Stroke::new(Color::WHITE, 6.0)))])
        };
    }
    assert_eq!(suite.len(), 6);
    suite.run_or_panic();
}
