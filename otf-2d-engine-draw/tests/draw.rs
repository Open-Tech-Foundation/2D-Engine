//! The drawing API end to end (DA.1, TF.1).
//!
//! What a drawing must mean: it renders byte-identical to the scene a person
//! would build by hand with `SceneBuilder`; every bad field is an error that
//! names it, and leaves the scene untouched; limits hold; and nothing a
//! hostile caller sends can panic.

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_cpu::{CpuRenderer, ImageView, PixelFormat, Pixmap, RenderError, RenderParams};
use otf_2d_engine_draw::{
    Affine, BuildError, Cap, ClipShape, Cmyk, Color, Dash, Drawing, DropShadow, Extend, Fill, Fit,
    ImageRef, Ink, Join, Limits, OverprintMode, Path, PathBuilder, PathData, Pattern, Point,
    Problem, ProcessColor, Radius, Resources, Sampling, Shadow, Step, Stop, Stroke, Style, Tag,
    Vec2, build, check,
};
use otf_2d_engine_geom::{Rect, RectRadii};
use otf_2d_engine_scene::{
    ColorStop, ContentTag, DrawOptions, FillRule, Paint, PaintColor, Scene, SceneBuilder,
    StrokeStyle,
};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::reach::Reach;
use proptest::prelude::*;

#[path = "../../otf-2d-engine-cpu/tests/svg_round_trip/mod.rs"]
mod svg_round_trip;
#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;
#[path = "../../otf-2d-engine-cpu/tests/usvg_scene/mod.rs"]
mod usvg_scene;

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
    build(drawing, &mut scene, &resources(), &Limits::default()).expect("builds");
    scene
}

fn by_hand(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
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

/// The one image in the registry: 24×12, wider than tall so every fit
/// differs, with a dark rim so its edges show.
static SIZES: [(u32, u32); 1] = [(PICTURE.0, PICTURE.1)];
const PICTURE: (u32, u32) = (24, 12);

fn resources() -> Resources<'static> {
    Resources::images(&SIZES)
}

fn picture() -> Vec<u8> {
    let (width, height) = PICTURE;
    let mut bytes = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
                bytes.extend([20, 20, 20, 255]);
            } else {
                bytes.extend([(x * 10) as u8, (y * 20) as u8, 200, 255]);
            }
        }
    }
    bytes
}

fn render_sized(scene: &Scene, size: u32) -> Vec<u8> {
    let bytes = picture();
    let views = [ImageView::new(
        &bytes,
        PICTURE.0,
        PICTURE.1,
        PixelFormat::Rgba8Premul,
    )];
    let mut pixmap = Pixmap::new(size, size, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(size, size);
    params.images = Some(&views);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    tiles::tiles_match(scene, &params, PixelFormat::Rgba8Premul).expect("tiles match the whole");
    pixmap.into_data()
}

fn render(scene: &Scene) -> Vec<u8> {
    render_sized(scene, SIZE)
}

/// Renders a random drawing. The one thing a renderer may refuse of it is a
/// shadow cast from too far away (D-110).
fn render_or_refuse(scene: &Scene) {
    let bytes = picture();
    let views = [ImageView::new(
        &bytes,
        PICTURE.0,
        PICTURE.1,
        PixelFormat::Rgba8Premul,
    )];
    let mut params = RenderParams::new(64, 64);
    params.images = Some(&views);
    let mut pixmap = Pixmap::new(64, 64, PixelFormat::Rgba8Premul);
    match CpuRenderer::new().render(scene, &mut pixmap.as_target(), &params) {
        Err(RenderError::LayerTooLarge { .. }) => {}
        _ => drop(render_sized(scene, 64)),
    }
}

fn error(drawing: &Drawing) -> BuildError {
    let mut scene = Scene::new();
    let error =
        build(drawing, &mut scene, &resources(), &Limits::default()).expect_err("must not build");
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
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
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
fn a_conic_fill_is_the_scenes_conic_gradient() {
    for (turns, extend) in [((0.0, 1.0), Extend::Pad), ((-0.125, 0.25), Extend::Repeat)] {
        let ours = drawing(vec![rect(
            10.0,
            10.0,
            60.0,
            40.0,
            Style::fill(Fill::Conic {
                center: Point::new(30.0, 28.0),
                start_angle: 0.5,
                turns,
                stops: vec![Stop::new(0.0, ink()), Stop::new(1.0, accent())],
                extend,
            }),
        )]);
        let hand = by_hand(|sb| {
            let stops = sb
                .intern_stops(&[ColorStop::new(0.0, ink()), ColorStop::new(1.0, accent())])
                .unwrap();
            let conic = Paint::ConicGradient {
                center: Point::new(30.0, 28.0),
                start_angle: 0.5,
                turns: (f64::from(turns.0), f64::from(turns.1)),
                stops,
                extend,
            };
            let path = PathBuilder::new()
                .rect(Rect::new(10.0, 10.0, 70.0, 50.0))
                .build();
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &conic, &path)
                .unwrap();
        });
        assert!(render(&built(&ours)) == render(&hand), "{extend:?}");
    }
}

#[test]
fn group_transforms_compose_from_the_inside_out() {
    let inner = Affine::rotate_about(0.5, Point::new(20.0, 20.0));
    let outer = Affine::scale(1.5).then(Affine::translate(Vec2::new(10.0, 4.0)));
    let step_turn = Affine::translate(Vec2::new(3.0, 1.0));
    let ours = drawing(vec![Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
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
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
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
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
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
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![rect(0.0, 0.0, 10.0, 10.0, Style::fill(ink()))],
                transform: Affine::IDENTITY,
                opacity: 0.5,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(tag),
            },
            Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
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

// ------------------------------------------------------------ images

fn image(x: f32, y: f32, width: f32, height: f32, fit: Fit) -> Step {
    Step::Image {
        image: ImageRef::new(0),
        x,
        y,
        width,
        height,
        fit,
        radius: Radius::None,
        opacity: 1.0,
        sampling: Sampling::Nearest,
        tag: None,
    }
}

/// The scene a person would build for an image fitted into a box, from the
/// CSS `object-fit` rules written out longhand.
fn fitted_by_hand(fit: Fit, area: (f64, f64, f64, f64)) -> Scene {
    let (x, y, width, height) = area;
    let (w, h) = (PICTURE.0 as f64, PICTURE.1 as f64);
    let (sx, sy) = match fit {
        Fit::Fill => (width / w, height / h),
        Fit::Contain => {
            let s = (width / w).min(height / h);
            (s, s)
        }
        Fit::Cover => {
            let s = (width / w).max(height / h);
            (s, s)
        }
        Fit::None => (1.0, 1.0),
    };
    let left = x + (width - w * sx) / 2.0;
    let top = y + (height - h * sy) / 2.0;
    let overflows = w * sx > width + 1e-6 || h * sy > height + 1e-6;
    by_hand(|sb| {
        if overflows {
            let clip = PathBuilder::new()
                .rect(Rect::new(x, y, x + width, y + height))
                .build();
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&clip))
                .unwrap();
        }
        sb.draw_image(
            ImageRef::new(0),
            Affine::scale_non_uniform(sx, sy).then(Affine::translate(Vec2::new(left, top))),
            Sampling::Nearest,
            1.0,
        )
        .unwrap();
        if overflows {
            sb.pop_layer().unwrap();
        }
    })
}

#[test]
fn every_fit_places_the_image_as_css_object_fit_does() {
    // The box is square and the picture twice as wide as tall, so each fit
    // lands differently: stretched, letterboxed, cropped, or at its own size.
    for (area, unclipped) in [
        ((10.0, 10.0, 60.0, 60.0), [true, true, false, true]),
        // Smaller than the picture: at its own size it overflows too.
        ((30.0, 30.0, 20.0, 8.0), [true, true, false, false]),
    ] {
        for (fit, unclipped) in [Fit::Fill, Fit::Contain, Fit::Cover, Fit::None]
            .into_iter()
            .zip(unclipped)
        {
            let ours = built(&drawing(vec![image(
                area.0 as f32,
                area.1 as f32,
                area.2 as f32,
                area.3 as f32,
                fit,
            )]));
            assert_eq!(ours.layers().is_empty(), unclipped, "{fit:?} in {area:?}");
            assert!(
                render(&ours) == render(&fitted_by_hand(fit, area)),
                "{fit:?} in {area:?}"
            );
        }
    }
}

#[test]
fn a_cover_fit_of_the_same_shape_needs_no_clip() {
    let scene = built(&drawing(vec![image(0.0, 0.0, 48.0, 24.0, Fit::Cover)]));
    assert!(scene.layers().is_empty());
}

#[test]
fn a_rounded_faded_image_in_a_group_is_clipped_in_the_groups_space() {
    let turn = Affine::rotate_about(0.4, Point::new(48.0, 48.0));
    let ours = drawing(vec![Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps: vec![Step::Image {
            image: ImageRef::new(0),
            x: 12.0,
            y: 30.0,
            width: 72.0,
            height: 36.0,
            fit: Fit::Fill,
            radius: Radius::All(10.0),
            opacity: 0.7,
            sampling: Sampling::Bilinear,
            tag: Some(Tag {
                alt: Some("A gradient swatch".into()),
                ..Tag::role("Figure")
            }),
        }],
        transform: turn,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    }]);
    let hand = by_hand(|sb| {
        sb.push_tag(&ContentTag {
            role: Some("Figure"),
            alt: Some("A gradient swatch"),
            ..ContentTag::default()
        })
        .unwrap();
        let clip = PathBuilder::new()
            .rounded_rect(Rect::new(12.0, 30.0, 84.0, 66.0), RectRadii::uniform(10.0))
            .build();
        sb.push_layer(BlendMode::SrcOver, 1.0, turn, Some(&clip))
            .unwrap();
        sb.draw_image(
            ImageRef::new(0),
            Affine::scale(3.0)
                .then(Affine::translate(Vec2::new(12.0, 30.0)))
                .then(turn),
            Sampling::Bilinear,
            0.7,
        )
        .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_tag().unwrap();
    });
    let ours = built(&ours);
    assert_eq!(ours, hand);
    render(&ours);
}

#[test]
fn an_image_that_is_not_there_is_an_error() {
    let missing = drawing(vec![
        image(0.0, 0.0, 10.0, 10.0, Fit::Fill),
        Step::Image {
            image: ImageRef::new(7),
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            fit: Fit::Fill,
            radius: Radius::None,
            opacity: 1.0,
            sampling: Sampling::Nearest,
            tag: None,
        },
    ]);
    let error = error(&missing);
    assert_eq!(error.field, "steps[1].image");
    assert_eq!(error.problem, Problem::NoImage);

    // Without resources, any image step is.
    let one = drawing(vec![image(0.0, 0.0, 10.0, 10.0, Fit::Fill)]);
    let mut scene = Scene::new();
    let error = build(&one, &mut scene, &Resources::NONE, &Limits::default()).unwrap_err();
    assert_eq!(error.field, "steps[0].image");
    assert!(scene.is_empty());

    // Nor may it have no pixels.
    let empty = |_: ImageRef| Some((0, 12));
    let error = check(&one, &Resources::images(&empty), &Limits::default()).unwrap_err();
    assert_eq!(error.problem, Problem::NoImage);
}

fn with(step: Step, change: impl FnOnce(&mut Step)) -> Step {
    let mut step = step;
    change(&mut step);
    step
}

#[test]
fn bad_image_fields_name_themselves() {
    let plain = || image(0.0, 0.0, 10.0, 10.0, Fit::Fill);
    for (step, field, problem) in [
        (
            with(plain(), |s| {
                if let Step::Image { opacity, .. } = s {
                    *opacity = 2.0;
                }
            }),
            "steps[0].opacity",
            Problem::NotAFraction,
        ),
        (
            image(0.0, f32::NAN, 10.0, 10.0, Fit::Fill),
            "steps[0].y",
            Problem::NotFinite,
        ),
        (
            image(0.0, 0.0, -10.0, 10.0, Fit::Fill),
            "steps[0].width",
            Problem::Negative,
        ),
        (
            with(plain(), |s| {
                if let Step::Image { tag, .. } = s {
                    *tag = Some(Tag::default());
                }
            }),
            "steps[0].tag",
            Problem::EmptyTag,
        ),
    ] {
        let error = error(&drawing(vec![step]));
        assert_eq!((error.field.as_str(), error.problem), (field, problem));
    }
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
                Style::fill(Fill::Conic {
                    center: Point::new(0.0, 0.0),
                    start_angle: f32::NAN,
                    turns: (0.0, 1.0),
                    stops: vec![Stop::new(0.0, ink())],
                    extend: Extend::Pad,
                }),
            )]),
            "steps[0].style.fill.start_angle",
            Problem::NotFinite,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Fill::Conic {
                    center: Point::new(0.0, 0.0),
                    start_angle: 0.0,
                    turns: (0.0, f32::INFINITY),
                    stops: vec![Stop::new(0.0, ink())],
                    extend: Extend::Pad,
                }),
            )]),
            "steps[0].style.fill.turns",
            Problem::NotFinite,
        ),
        (
            drawing(vec![rect(
                0.0,
                0.0,
                1.0,
                1.0,
                Style::fill(Fill::Conic {
                    center: Point::new(0.0, 0.0),
                    start_angle: 0.0,
                    turns: (0.0, 1.0),
                    stops: Vec::new(),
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
        // An empty string is not a role or an ID: `SceneBuilder` would refuse
        // it, so validation must too, before anything is encoded.
        (
            drawing(vec![Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(Tag {
                    role: Some(String::new()),
                    ..Tag::default()
                }),
            }]),
            "steps[0].tag",
            Problem::EmptyTag,
        ),
        (
            drawing(vec![Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: Some(Tag {
                    id: Some(String::new()),
                    alt: Some("empty id".into()),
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
        assert_eq!(
            check(&drawing, &resources(), &Limits::default()),
            Err(error)
        );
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
        text: 8,
        spans: 1,
        text_work: 1_000,
        shadows: 1,
    };
    let refused = |drawing: Drawing| {
        let mut scene = Scene::new();
        let error = build(&drawing, &mut scene, &resources(), &limits).expect_err("over a limit");
        assert!(scene.is_empty());
        error
    };
    let one = || rect(0.0, 0.0, 1.0, 1.0, Style::fill(ink()));
    let group = |steps| Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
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
        &resources(),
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
            text: 10_000,
            spans: 1_000,
            text_work: 1 << 24,
            shadows: 64,
        }
    );
}

// ------------------------------------------------------------ hostile input

/// `prop_oneof!`, boxed, with every branch boxed. Unboxed, a strategy and the values it
/// makes hold those of every branch by value, nested as deep as a drawing is:
/// more than a test thread's 2 MiB of stack in a debug build.
macro_rules! boxed_oneof {
    ($($weight:expr => $strategy:expr),+ $(,)?) => {
        prop_oneof![$($weight => $strategy.boxed()),+].boxed()
    };
    ($($strategy:expr),+ $(,)?) => {
        prop_oneof![$($strategy.boxed()),+].boxed()
    };
}

fn any_f32() -> impl Strategy<Value = f32> {
    boxed_oneof![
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
    boxed_oneof![
        any_color().prop_map(Ink::Rgb),
        (any_f32(), any_f32(), any_f32(), any_f32())
            .prop_map(|(c, m, y, k)| Ink::Cmyk(Cmyk::new(c, m, y, k))),
        (boxed_oneof![Just(""), Just("Gold")], any_f32(), any_color()).prop_map(
            |(name, tint, alternate)| Ink::Spot {
                name: name.into(),
                tint,
                alternate: ProcessColor::Rgb(alternate),
            }
        ),
    ]
}

/// A pattern of one or two rects (D-105), coloured or a stencil, mostly
/// with the colour it needs.
fn any_pattern(length: BoxedStrategy<f32>, ink: BoxedStrategy<Ink>) -> BoxedStrategy<Fill> {
    (
        prop::array::uniform4(boxed_oneof![4 => 1.0f32..40.0, 1 => length]),
        prop::bool::ANY,
        prop::bool::weighted(0.9),
        ink.clone(),
        prop::collection::vec(ink, 1..3),
        -3.0f64..3.0,
    )
        .prop_map(
            |([width, height, x_step, y_step], uncolored, right, ink, inks, turn)| {
                let steps = inks
                    .into_iter()
                    .enumerate()
                    .map(|(index, ink)| Step::Rect {
                        x: 3.0 * index as f32,
                        y: 0.0,
                        width: 9.0,
                        height: 5.0,
                        radius: Radius::All(2.0),
                        style: Style::fill(ink),
                    })
                    .collect();
                Fill::Pattern {
                    pattern: std::sync::Arc::new(Pattern {
                        x_step: x_step.max(width / 4.0),
                        y_step,
                        uncolored,
                        ..Pattern::new(width, height, steps)
                    }),
                    transform: Affine::rotate(turn),
                    color: (uncolored == right).then_some(ink),
                }
            },
        )
        .boxed()
}

fn any_fill() -> BoxedStrategy<Fill> {
    boxed_oneof![
        any_ink().prop_map(Fill::Color),
        any_pattern(any_f32().boxed(), any_ink().boxed()),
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
        (
            (any_f32(), any_f32(), any_f32()),
            prop::collection::vec((any_f32(), any_ink()), 0..4)
        )
            .prop_map(|((start_angle, first, last), stops)| Fill::Conic {
                center: Point::new(40.0, 40.0),
                start_angle,
                turns: (first, last),
                stops: stops.into_iter().map(|(o, c)| Stop::new(o, c)).collect(),
                extend: Extend::Repeat,
            }),
    ]
}

/// Usually none: on most steps a shadow is an error.
fn any_shadows(length: BoxedStrategy<f32>, blur: BoxedStrategy<f32>) -> BoxedStrategy<Vec<Shadow>> {
    let shadow = (
        length.clone(),
        length.clone(),
        blur,
        length,
        any_ink(),
        prop::bool::ANY,
    )
        .prop_map(|(offset_x, offset_y, blur, spread, color, inset)| Shadow {
            offset_x,
            offset_y,
            blur,
            spread,
            color,
            inset,
        });
    boxed_oneof![
        3 => Just(Vec::new()),
        1 => prop::collection::vec(shadow, 1..3),
    ]
}

/// Source-over half the time, else any mode.
fn any_blend() -> BoxedStrategy<BlendMode> {
    boxed_oneof![
        Just(BlendMode::SrcOver),
        (0..BlendMode::ALL.len()).prop_map(|i| BlendMode::ALL[i]),
    ]
}

fn any_style() -> BoxedStrategy<Style> {
    (
        prop::option::of(any_fill()),
        prop::option::of((any_fill(), any_f32())),
        any_f32(),
        any_f32(),
        any_shadows(any_f32().boxed(), any_f32().boxed()),
        any_blend(),
    )
        .prop_map(|(fill, stroke, opacity, turn, shadows, blend)| Style {
            shadows,
            blend,
            fill,
            stroke: stroke.map(|(fill, width)| Stroke::new(fill, width)),
            opacity,
            transform: Affine::rotate_about(turn as f64, Point::new(40.0, 40.0)),
            ..Style::default()
        })
        .boxed()
}

fn any_image() -> BoxedStrategy<Step> {
    (
        (0u32..2, any_f32(), any_f32(), any_f32()),
        (any_f32(), any_f32(), 0usize..4),
    )
        .prop_map(
            |((image, x, y, width), (height, opacity, fit))| Step::Image {
                image: ImageRef::new(image),
                x,
                y,
                width,
                height,
                fit: [Fit::Fill, Fit::Contain, Fit::Cover, Fit::None][fit],
                radius: Radius::All(4.0),
                opacity,
                sampling: Sampling::Bilinear,
                tag: None,
            },
        )
        .boxed()
}

/// Drop shadows of these offsets and blurs.
fn drop_shadows(list: Vec<(f32, f32, f32)>) -> Vec<DropShadow> {
    list.into_iter()
        .map(|(x, y, blur)| DropShadow::new(x, y, blur, ink()))
        .collect()
}

fn any_step() -> BoxedStrategy<Step> {
    let leaf = boxed_oneof![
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
    ];
    let leaf = boxed_oneof![
        3 => leaf,
        1 => any_image(),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        (
            prop::collection::vec(inner, 0..4),
            any_f32(),
            any_f32(),
            prop::option::of((any_f32(), any_f32())),
            any_blend(),
            (
                any::<bool>(),
                any::<bool>(),
                prop::collection::vec((any_f32(), any_f32(), any_f32()), 0..2),
            ),
        )
            .prop_map(|(steps, opacity, scale, clip, blend, group)| Step::Group {
                isolated: group.0,
                knockout: group.1,
                shadows: drop_shadows(group.2),
                steps,
                transform: Affine::scale(scale as f64),
                opacity,
                blend,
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

// ------------------------------------------------------------ renderable fuzz
//
// The generator above mostly produces values a validator must refuse (an
// arbitrary `f32` is almost never an opacity in `0..=1` or a gradient whose
// stops increase), which leaves the render path barely exercised. This second
// generator is biased the other way: most drawings are valid, so most cases
// reach rasterization. A drawing has dozens of fields, so each may be bad one
// time in a hundred at most. Its coordinates stay in a sane range because a curve
// with a 1e30 radius is a known open performance question in stage 3, not a
// drawing-API question (see `hostile.rs` for the build-only extreme cases).

fn any_sane_f32() -> impl Strategy<Value = f32> {
    boxed_oneof![
        400 => -200.0f32..200.0,
        1 => Just(f32::NAN),
        1 => Just(f32::INFINITY),
    ]
}

fn any_side() -> impl Strategy<Value = f32> {
    boxed_oneof![200 => 0.0f32..200.0, 10 => Just(0.0f32), 1 => Just(-1.0f32)]
}

/// Mostly a colour that is one: channels in or a little out of gamut, and
/// alpha and tints in range.
fn any_renderable_ink() -> BoxedStrategy<Ink> {
    let part = || 0.0f32..=1.0;
    let color = (-0.2f32..1.2, part(), part(), part()).prop_map(|(r, g, b, a)| {
        Color::from_premul_f32(r * a, g * a, b * a, a, Color::BLACK.space)
    });
    boxed_oneof![
        200 => color.clone().prop_map(Ink::Rgb),
        100 => (part(), part(), part(), part())
            .prop_map(|(c, m, y, k)| Ink::Cmyk(Cmyk::new(c, m, y, k))),
        100 => (part(), color).prop_map(|(tint, alternate)| Ink::Spot {
            name: "Gold".into(),
            tint,
            alternate: ProcessColor::Rgb(alternate),
        }),
        2 => any_ink(),
    ]
}

fn any_renderable_radius() -> BoxedStrategy<Radius> {
    boxed_oneof![
        Just(Radius::None),
        (0.0f32..40.0).prop_map(Radius::All),
        (0.0f32..30.0, 0.0f32..30.0, 0.0f32..30.0, 0.0f32..30.0)
            .prop_map(|(tl, tr, br, bl)| Radius::Each { tl, tr, br, bl }),
    ]
}

fn sorted_stops(stops: Vec<(f32, Ink)>) -> Vec<Stop> {
    let mut stops: Vec<(f32, Ink)> = stops;
    stops.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("offsets are finite"));
    stops.into_iter().map(|(o, c)| Stop::new(o, c)).collect()
}

fn any_renderable_shadows() -> BoxedStrategy<Vec<Shadow>> {
    let shadow = (
        (-60.0f32..60.0, -60.0f32..60.0),
        any_side(),
        -30.0f32..60.0,
        any_renderable_ink(),
        prop::bool::ANY,
    )
        .prop_map(|(offset, blur, spread, color, inset)| Shadow {
            spread,
            inset,
            ..Shadow::new(offset.0, offset.1, blur, color)
        });
    boxed_oneof![
        3 => Just(Vec::new()),
        1 => prop::collection::vec(shadow, 1..3),
    ]
}

fn any_renderable_fill() -> BoxedStrategy<Fill> {
    boxed_oneof![
        any_renderable_ink().prop_map(Fill::Color),
        any_pattern(any_side().boxed(), any_renderable_ink().boxed()),
        (
            any_sane_f32(),
            any_sane_f32(),
            prop::collection::vec((0.0f32..=1.0, any_renderable_ink()), 1..4)
        )
            .prop_map(|(x, y, stops)| Fill::Linear {
                from: Point::new(x as f64, y as f64),
                to: Point::new(x as f64 + 40.0, y as f64 + 40.0),
                stops: sorted_stops(stops),
                extend: Extend::Pad,
            }),
        (
            any_sane_f32(),
            any_sane_f32(),
            0.0f32..80.0,
            prop::collection::vec((0.0f32..=1.0, any_renderable_ink()), 1..4)
        )
            .prop_map(|(x, y, radius, stops)| Fill::Radial {
                center: Point::new(x as f64, y as f64),
                radius,
                stops: sorted_stops(stops),
                extend: Extend::Pad,
            }),
        (
            (any_sane_f32(), any_sane_f32()),
            -9.0f32..9.0,
            (-2.0f32..2.0, -2.0f32..2.0),
            prop::collection::vec((0.0f32..=1.0, any_renderable_ink()), 1..4)
        )
            .prop_map(|((x, y), start_angle, turns, stops)| Fill::Conic {
                center: Point::new(x as f64, y as f64),
                start_angle,
                turns,
                stops: sorted_stops(stops),
                extend: Extend::Reflect,
            }),
    ]
}

fn any_renderable_dash() -> BoxedStrategy<Option<Dash>> {
    prop::option::of(
        (prop::collection::vec(0.1f32..30.0, 1..4), 0.0f32..30.0)
            .prop_map(|(pattern, offset)| Dash::new(&pattern, offset)),
    )
    .boxed()
}

fn any_renderable_stroke() -> BoxedStrategy<Stroke> {
    (any_renderable_fill(), 0.0f32..40.0, any_renderable_dash())
        .prop_map(|(fill, width, dash)| Stroke {
            dash,
            cap: Cap::Round,
            join: Join::Bevel,
            ..Stroke::new(fill, width)
        })
        .boxed()
}

fn any_renderable_style() -> BoxedStrategy<Style> {
    (
        prop::option::of(any_renderable_fill()),
        prop::option::of(any_renderable_stroke()),
        0.0f32..=1.0,
        -3.0f32..3.0,
        prop::option::of(Just(OverprintMode::Nonzero)),
    )
        .prop_map(|(fill, stroke, opacity, turn, overprint)| Style {
            fill,
            stroke,
            opacity,
            transform: Affine::rotate_about(turn as f64, Point::new(40.0, 40.0)),
            overprint,
            ..Style::default()
        })
        .boxed()
}

fn any_renderable_tag() -> BoxedStrategy<Option<Tag>> {
    let bad = Tag {
        role: Some(String::new()),
        ..Tag::default()
    };
    let good = (
        prop::option::of(boxed_oneof![Just("Figure"), Just("H1"), Just("Artifact"),]),
        prop::option::of(Just("id-1")),
        prop::option::of(boxed_oneof![Just("Alt text"), Just("")]),
        prop::option::of(Just("ta-IN")),
    )
        .prop_map(|(role, id, alt, lang)| Tag {
            role: role.or(id.is_none().then_some("Span")).map(String::from),
            id: id.map(String::from),
            alt: alt.map(String::from),
            lang: lang.map(String::from),
        });
    prop::option::of(boxed_oneof![60 => good, 1 => Just(bad)]).boxed()
}

fn any_renderable_clip() -> BoxedStrategy<Option<ClipShape>> {
    prop::option::of(boxed_oneof![
        (
            any_sane_f32(),
            any_sane_f32(),
            any_side(),
            any_side(),
            any_renderable_radius()
        )
            .prop_map(|(x, y, width, height, radius)| ClipShape::Rect {
                x,
                y,
                width,
                height,
                radius
            }),
        (any_sane_f32(), any_sane_f32(), any_side(), any_side())
            .prop_map(|(cx, cy, rx, ry)| ClipShape::Ellipse { cx, cy, rx, ry }),
        (
            any_sane_f32(),
            any_sane_f32(),
            any_sane_f32(),
            any_sane_f32()
        )
            .prop_map(|(x, y, x2, y2)| ClipShape::Path(PathData::Svg(format!(
                "M {x} {y} L {x2} {y2} Z"
            )))),
    ])
    .boxed()
}

fn any_renderable_path() -> BoxedStrategy<PathData> {
    boxed_oneof![
        prop::collection::vec((any_sane_f32(), any_sane_f32()), 2..6).prop_map(|points| {
            let mut builder = PathBuilder::new();
            for (index, (x, y)) in points.into_iter().enumerate() {
                if index == 0 {
                    builder.move_to(Point::new(x as f64, y as f64));
                } else {
                    builder.line_to(Point::new(x as f64, y as f64));
                }
            }
            builder.close();
            PathData::Path(builder.build())
        }),
        (
            any_sane_f32(),
            any_sane_f32(),
            any_sane_f32(),
            any_sane_f32()
        )
            .prop_map(|(x, y, x2, y2)| PathData::Svg(format!("M {x} {y} L {x2} {y2} Z"))),
    ]
}

fn any_renderable_step() -> BoxedStrategy<Step> {
    let leaf = boxed_oneof![
        (
            any_sane_f32(),
            any_sane_f32(),
            any_side(),
            any_side(),
            any_renderable_radius(),
            any_renderable_style(),
            any_renderable_shadows()
        )
            .prop_map(|(x, y, width, height, radius, style, shadows)| Step::Rect {
                x,
                y,
                width,
                height,
                radius,
                style: Style { shadows, ..style },
            }),
        (
            any_sane_f32(),
            any_sane_f32(),
            any_side(),
            any_side(),
            any_renderable_style()
        )
            .prop_map(|(cx, cy, rx, ry, style)| Step::Ellipse {
                cx,
                cy,
                rx,
                ry,
                style
            }),
        (
            prop::collection::vec((any_sane_f32(), any_sane_f32()), 2..6),
            any_renderable_style()
        )
            .prop_map(|(points, style)| Step::Line {
                points: points
                    .into_iter()
                    .map(|(x, y)| Point::new(x as f64, y as f64))
                    .collect(),
                style: Style {
                    fill: None,
                    ..style
                },
            }),
        (any_renderable_path(), any_renderable_style())
            .prop_map(|(data, style)| Step::Path { data, style }),
        (
            any_sane_f32(),
            any_sane_f32(),
            any_side(),
            any_side(),
            any_renderable_radius(),
            0.0f32..=1.0,
            boxed_oneof![
                Just(Fit::Fill),
                Just(Fit::Contain),
                Just(Fit::Cover),
                Just(Fit::None)
            ],
            any_renderable_tag()
        )
            .prop_map(
                |(x, y, width, height, radius, opacity, fit, tag)| Step::Image {
                    image: ImageRef::new(0),
                    x,
                    y,
                    width,
                    height,
                    fit,
                    radius,
                    opacity,
                    sampling: Sampling::Bilinear,
                    tag,
                }
            ),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        (
            prop::collection::vec(inner, 0..4),
            -1.5f32..1.5,
            0.0f32..=1.0,
            any_renderable_clip(),
            any_renderable_tag(),
            (
                any::<bool>(),
                any::<bool>(),
                // Near shadows: a far one costs a layer as large as it is far.
                prop::collection::vec((-24.0f32..24.0, -24.0f32..24.0, 0.0f32..12.0), 0..3),
            ),
        )
            .prop_map(|(steps, scale, opacity, clip, tag, group)| Step::Group {
                isolated: group.0,
                knockout: group.1,
                shadows: drop_shadows(group.2),
                steps,
                transform: Affine::scale(scale as f64),
                opacity,
                blend: BlendMode::SrcOver,
                clip,
                tag,
            })
    })
    .boxed()
}

/// Whatever arrives builds or is refused, never panics; what builds renders;
/// what is refused leaves the scene empty. A drawing of hostile steps, one of
/// mostly valid ones, or such a one with a hostile step in it.
///
/// Reached: it was built, with something in it to draw.
#[test]
fn any_drawing_builds_or_is_refused() {
    let valid = || prop::collection::vec(any_renderable_step(), 1..6);
    let steps = boxed_oneof![
        1 => prop::collection::vec(any_step(), 0..6),
        2 => valid(),
        1 => (valid(), any_step(), any::<prop::sample::Index>()).prop_map(
            |(mut steps, hostile, at)| {
                steps.insert(at.index(steps.len() + 1), hostile);
                steps
            }
        ),
    ];
    let reach = Reach::new("any_drawing_builds_or_is_refused");
    proptest!(ProptestConfig::with_cases(768), |(steps in steps)| {
        let drawing = Drawing { width: 64.0, height: 64.0, background: None, steps };
        let mut scene = Scene::new();
        let result = build(&drawing, &mut scene, &resources(), &Limits::default());
        reach.input(result.is_ok() && !scene.is_empty());
        match result {
            Ok(()) => render_or_refuse(&scene),
            Err(error) => {
                prop_assert!(scene.is_empty());
                prop_assert!(!error.field.is_empty());
            }
        }
    });
    reach.check();
}

// ------------------------------------------------------------ golden cases

fn golden(drawing: Drawing) -> Result<Image, String> {
    let mut scene = Scene::new();
    build(&drawing, &mut scene, &resources(), &Limits::default()).map_err(|e| e.to_string())?;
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
    ($suite:expr, $cases:expr; $( $name:ident = $drawing:expr; )*) => {
        $(
            fn $name(_bypass_caches: bool) -> Result<Image, String> {
                golden($drawing)
            }
            $suite.register(GoldenCase::new(stringify!($name), $name));
            $cases.push((stringify!($name), $drawing));
        )*
    };
}

/// The golden drawings, by name, with the suite that checks them.
fn corpus() -> (GoldenSuite, Vec<(&'static str, Drawing)>) {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    let mut cases = Vec::new();
    golden_cases! { suite, cases;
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
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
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
        draw_blend_modes = {
            // Sixteen discs over three bands, one per mode; the last row
            // blends as a group.
            let mut steps = vec![
                rect(0.0, 0.0, 32.0, 96.0, Style::fill(accent())),
                rect(32.0, 0.0, 32.0, 96.0, Style::fill(green())),
                rect(64.0, 0.0, 32.0, 96.0, Style::fill(Color::from_srgb8(230, 230, 230, 255))),
            ];
            for (index, blend) in BlendMode::ALL.into_iter().enumerate() {
                let (cx, cy) = (12.0 + (index % 4) as f32 * 24.0, 12.0 + (index / 4) as f32 * 24.0);
                let fill = Color::from_srgb8(90, 110, 230, 255);
                let disc = |blend| Step::Ellipse { cx, cy, rx: 10.0, ry: 10.0,
                    style: Style { opacity: 0.9, blend, ..Style::fill(fill) } };
                steps.push(if index < 12 { disc(blend) } else {
                    Step::Group { isolated: false, knockout: false, shadows: Vec::new(), steps: vec![disc(BlendMode::SrcOver)], transform: Affine::IDENTITY,
                        opacity: 1.0, blend, clip: None, tag: None }
                });
            }
            drawing(steps)
        };
        draw_background_gradient = Drawing {
            background: Some(Fill::Linear { from: Point::new(0.0, 0.0), to: Point::new(0.0, 96.0),
                stops: stops(), extend: Extend::Pad }),
            ..drawing(vec![rect(24.0, 24.0, 48.0, 48.0, Style::stroke(Stroke::new(Color::WHITE, 6.0)))])
        };
        draw_image_fits = {
            // Four 40×40 boxes on grey: fill, contain, cover, none.
            let mut steps = Vec::new();
            for (index, fit) in [Fit::Fill, Fit::Contain, Fit::Cover, Fit::None].into_iter().enumerate() {
                let (x, y) = (4.0 + (index % 2) as f32 * 48.0, 4.0 + (index / 2) as f32 * 48.0);
                steps.push(rect(x, y, 40.0, 40.0, Style::fill(Color::from_srgb8(230, 230, 230, 255))));
                steps.push(image(x, y, 40.0, 40.0, fit));
            }
            drawing(steps)
        };
        draw_image_radius_opacity = drawing(vec![
            rect(0.0, 40.0, 96.0, 16.0, Style::fill(ink())),
            Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![Step::Image {
                    image: ImageRef::new(0),
                    x: 12.0,
                    y: 26.0,
                    width: 72.0,
                    height: 44.0,
                    fit: Fit::Cover,
                    radius: Radius::All(14.0),
                    opacity: 0.75,
                    sampling: Sampling::Bilinear,
                    tag: Some(Tag { alt: Some("A swatch".into()), ..Tag::role("Figure") }),
                }],
                transform: Affine::rotate_about(-0.3, Point::new(48.0, 48.0)),
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: None,
            },
        ]);
    }
    (suite, cases)
}

#[test]
fn draw_golden_corpus() {
    let (suite, _) = corpus();
    assert_eq!(suite.len(), 9);
    suite.run_or_panic();
}

/// Every draw golden, built in pixels, written to SVG with the picture as a
/// PNG file and rendered back, matches its own render within the parity
/// tolerance (cpu's `svg_round_trip`). Tag roles, which SVG 1.1 has no
/// place for, are left out.
#[test]
fn the_draw_goldens_survive_svg() {
    let bytes = picture();
    let views = [ImageView::new(
        &bytes,
        PICTURE.0,
        PICTURE.1,
        PixelFormat::Rgba8Premul,
    )];
    // Opaque, so the premultiplied bytes are the straight ones.
    let file = svg_round_trip::png(PICTURE.0, PICTURE.1, &bytes);
    let lent = svg_round_trip::Lent {
        images: Some(&views),
        files: vec![otf_2d_engine_svg::EncodedImage::new(
            &file, PICTURE.0, PICTURE.1,
        )],
        omit_tag_roles: true,
        ..Default::default()
    };
    let (_, cases) = corpus();
    for (name, drawing) in cases {
        let mut scene = Scene::with_unit(otf_2d_engine_scene::SceneUnit::Pixel);
        build(&drawing, &mut scene, &resources(), &Limits::default()).expect("build");
        svg_round_trip::round_trip(&scene, SIZE, SIZE, &lent)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}
