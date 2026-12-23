//! Combination coverage for the stateless drawing API (DA.1, TF.1).
//!
//! `draw.rs` checks each feature on its own. This file checks the combinations
//! that only go wrong once features nest:
//!
//! - group transforms composed from the inside out,
//! - a clip in the group's own space, under a transform,
//! - opacity on a step, on a group, and on both,
//! - the rule that a full-opacity, unclipped, source-over group is only a
//!   transform (D-86),
//! - a group fading its result, not each step inside it,
//! - every step type inside nested, clipped, faded groups.
//!
//! Every case must render byte-identical to the scene a person would build by
//! hand with `SceneBuilder`; that is the contract in Doc 05 §7.

use otf_2d_engine_cpu::{CpuRenderer, ImageView, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BlendMode, Cap, ClipShape, Color, Dash, Drawing, Extend, Fill, Fit, ImageRef, Ink,
    Join, Limits, PathData, Point, Radius, Resources, Sampling, Step, Stop, Stroke, Style, Tag,
    Vec2, build, parse_path,
};
use otf_2d_engine_geom::{Path, PathBuilder, Rect, RectRadii};
use otf_2d_engine_scene::{
    ColorStop, DrawOptions, FillRule, Paint, Scene, SceneBuilder, StopsRef, StrokeStyle,
};

const SIZE: u32 = 128;
const CENTER: Point = Point::new(64.0, 64.0);

fn ink() -> Color {
    Color::from_srgb8(24, 42, 96, 255)
}

fn accent() -> Color {
    Color::from_srgb8(206, 68, 44, 255)
}

fn green() -> Color {
    Color::from_srgb8(30, 160, 90, 255)
}

fn stop_colors() -> [(f32, Color); 3] {
    [
        (0.0, accent()),
        (0.5, Color::from_srgb8(250, 220, 90, 255)),
        (1.0, green()),
    ]
}

fn stops() -> Vec<Stop> {
    stop_colors()
        .into_iter()
        .map(|(offset, color)| Stop::new(offset, color))
        .collect()
}

fn built(drawing: &Drawing) -> Scene {
    let mut scene = Scene::new();
    build(drawing, &mut scene, &Resources::NONE, &Limits::default()).expect("builds");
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
        .expect("renders");
    pixmap.into_data()
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = (y as usize * SIZE as usize + x as usize) * 4;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

// ------------------------------------------------------------ the matrix

/// One cell of the matrix. Every axis is a thing that can be combined with
/// every other, which is the point: the features were individually right
/// before this test existed.
#[derive(Clone, Copy, Debug)]
struct Case {
    /// Groups around the rect: 0, 1 or 2.
    depth: u8,
    /// Which set of per-level transforms to use.
    turn: u8,
    /// 0 none, 1 rounded rect, 2 ellipse, 3 path. Never set at depth 0.
    clip: u8,
    /// Opacity of the outermost group.
    opacity: f32,
    /// Linear (true) or radial (false) gradient fill.
    linear: bool,
    /// 0 no radius, 1 uniform, 2 each corner.
    radius: u8,
    /// Opacity of the rect's own fill and stroke.
    step_alpha: f32,
}

impl Case {
    fn has_group(&self) -> bool {
        self.depth > 0
    }

    fn layers(&self) -> usize {
        usize::from(self.step_alpha < 1.0)
            + usize::from(self.has_group() && (self.opacity < 1.0 || self.clip != 0))
    }
}

fn level_transform(level: u8, turn: u8) -> Affine {
    match (turn, level) {
        (0, _) => Affine::IDENTITY,
        (1, 0) => Affine::rotate_about(0.22, CENTER),
        (1, 1) => Affine::translate(Vec2::new(4.0, -3.0)),
        (1, _) => Affine::scale(1.08),
        (2, 0) => Affine::scale_non_uniform(1.12, 0.92),
        (2, 1) => Affine::rotate_about(-0.16, CENTER),
        (2, _) => Affine::translate(Vec2::new(-2.0, 5.0)),
        (3, 0) => Affine::rotate_about(0.1, CENTER).then(Affine::translate(Vec2::new(2.0, 1.0))),
        (3, 1) => Affine::scale_non_uniform(0.95, 1.06),
        (3, _) => Affine::rotate_about(0.18, CENTER),
        _ => Affine::IDENTITY,
    }
}

fn radius(case: Case) -> Radius {
    match case.radius {
        0 => Radius::None,
        1 => Radius::All(12.0),
        _ => Radius::Each {
            tl: 0.0,
            tr: 16.0,
            br: 6.0,
            bl: 20.0,
        },
    }
}

fn style(case: Case) -> Style {
    let stops = stops();
    let fill = if case.linear {
        Fill::Linear {
            from: Point::new(34.0, 38.0),
            to: Point::new(94.0, 86.0),
            stops,
            extend: Extend::Reflect,
        }
    } else {
        Fill::Radial {
            center: Point::new(64.0, 62.0),
            radius: 34.0,
            stops,
            extend: Extend::Pad,
        }
    };
    Style {
        fill: Some(fill),
        stroke: Some(Stroke {
            join: Join::Bevel,
            ..Stroke::new(ink(), 3.0)
        }),
        opacity: case.step_alpha,
        ..Style::default()
    }
}

fn shape_path(case: Case) -> Path {
    let rect = Rect::new(34.0, 38.0, 94.0, 86.0);
    let radii = match radius(case) {
        Radius::None => RectRadii::ZERO,
        Radius::All(r) => RectRadii::uniform(r as f64),
        Radius::Each { tl, tr, br, bl } => {
            RectRadii::new(tl as f64, tr as f64, br as f64, bl as f64)
        }
    };
    let mut builder = PathBuilder::new();
    if radii == RectRadii::ZERO {
        builder.rect(rect);
    } else {
        builder.rounded_rect(rect, radii);
    }
    builder.build()
}

fn clip_path(case: Case) -> Path {
    match case.clip {
        1 => PathBuilder::new()
            .rounded_rect(Rect::new(30.0, 32.0, 98.0, 96.0), 18.0)
            .build(),
        2 => PathBuilder::new()
            .ellipse(CENTER, Vec2::new(34.0, 28.0))
            .build(),
        3 => parse_path("M 64 22 L 98 92 L 30 92 Z").expect("the clip is valid data"),
        _ => unreachable!("no clip"),
    }
}

fn clip_shape(case: Case) -> ClipShape {
    match case.clip {
        1 => ClipShape::Rect {
            x: 30.0,
            y: 32.0,
            width: 68.0,
            height: 64.0,
            radius: Radius::All(18.0),
        },
        2 => ClipShape::Ellipse {
            cx: 64.0,
            cy: 64.0,
            rx: 34.0,
            ry: 28.0,
        },
        3 => ClipShape::Path(PathData::Svg("M 64 22 L 98 92 L 30 92 Z".into())),
        _ => unreachable!("no clip"),
    }
}

fn ours(case: Case) -> Drawing {
    let mut step = Step::Rect {
        x: 34.0,
        y: 38.0,
        width: 60.0,
        height: 48.0,
        radius: radius(case),
        style: style(case),
    };
    for level in (0..case.depth).rev() {
        step = Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![step],
            transform: level_transform(level, case.turn),
            opacity: if level == 0 { case.opacity } else { 1.0 },
            blend: BlendMode::SrcOver,
            clip: if level == 0 {
                (case.clip != 0).then(|| clip_shape(case))
            } else {
                None
            },
            tag: None,
        };
    }
    Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(ink().into()),
        steps: vec![step],
    }
}

fn intern(sb: &mut SceneBuilder<'_>) -> StopsRef {
    let stops: Vec<ColorStop> = stop_colors()
        .into_iter()
        .map(|(offset, color)| ColorStop::new(offset, color))
        .collect();
    sb.intern_stops(&stops).expect("stops")
}

fn hand_paint(sb: &mut SceneBuilder<'_>, case: Case) -> Paint {
    if case.linear {
        Paint::LinearGradient {
            start: Point::new(34.0, 38.0),
            end: Point::new(94.0, 86.0),
            stops: intern(sb),
            extend: Extend::Reflect,
        }
    } else {
        Paint::RadialGradient {
            center: Point::new(64.0, 62.0),
            radius: 34.0,
            focal: None,
            stops: intern(sb),
            extend: Extend::Pad,
        }
    }
}

fn hand_rect(sb: &mut SceneBuilder<'_>, case: Case, outer: Affine) {
    let path = shape_path(case);
    let options = DrawOptions::default();
    let layered = case.step_alpha < 1.0;
    if layered {
        sb.push_layer(BlendMode::SrcOver, case.step_alpha, Affine::IDENTITY, None)
            .expect("step layer");
    }
    let paint = hand_paint(sb, case);
    sb.fill_with(FillRule::NonZero, outer, &paint, &path, &options)
        .expect("fill");
    let mut stroke = StrokeStyle::new(3.0);
    stroke.join = Join::Bevel;
    sb.stroke_with(&stroke, outer, &Paint::Solid(ink().into()), &path, &options)
        .expect("stroke");
    if layered {
        sb.pop_layer().expect("step layer");
    }
}

fn hand_group(sb: &mut SceneBuilder<'_>, case: Case, level: u8, outer: Affine) {
    let inner = level_transform(level, case.turn).then(outer);
    let clip = (level == 0 && case.clip != 0).then(|| clip_path(case));
    let layered = level == 0 && (case.opacity < 1.0 || clip.is_some());
    if layered {
        sb.push_layer(
            BlendMode::SrcOver,
            if level == 0 { case.opacity } else { 1.0 },
            inner,
            clip.as_ref(),
        )
        .expect("group layer");
    }
    if level + 1 < case.depth {
        hand_group(sb, case, level + 1, inner);
    } else {
        hand_rect(sb, case, inner);
    }
    if layered {
        sb.pop_layer().expect("group layer");
    }
}

fn hand(case: Case) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
        let background = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 128.0, 128.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(ink().into()),
            &background,
        )
        .expect("background");
        if case.has_group() {
            hand_group(&mut sb, case, 0, Affine::IDENTITY);
        } else {
            hand_rect(&mut sb, case, Affine::IDENTITY);
        }
        sb.finish().expect("balanced scene");
    }
    scene
}

#[test]
fn every_feature_combination_renders_as_the_same_scene_built_by_hand() {
    let mut cases = 0;
    for depth in 0..=2u8 {
        for turn in 0..4u8 {
            for clip in 0..4u8 {
                if depth == 0 && clip != 0 {
                    continue;
                }
                for opacity in [1.0f32, 0.5] {
                    for linear in [false, true] {
                        for radius in 0..3u8 {
                            for step_alpha in [1.0f32, 0.7] {
                                let case = Case {
                                    depth,
                                    turn,
                                    clip,
                                    opacity,
                                    linear,
                                    radius,
                                    step_alpha,
                                };
                                let drawn = built(&ours(case));
                                let expected = hand(case);
                                assert_eq!(
                                    drawn.layers().len(),
                                    case.layers(),
                                    "{case:?}: wrong number of layers"
                                );
                                assert!(
                                    render(&drawn) == render(&expected),
                                    "{case:?}: drawing and hand-built scene differ"
                                );
                                cases += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(cases >= 800, "the matrix shrank: {cases} cases");
}

// ------------------------------------------------------------ layer semantics

#[test]
fn three_full_opacity_unclipped_groups_add_no_layers() {
    let inner = Affine::rotate_about(0.3, CENTER);
    let middle = Affine::scale_non_uniform(1.1, 0.9);
    let outer = Affine::translate(Vec2::new(3.0, -2.0));
    let rect = |transform| Step::Rect {
        x: 40.0,
        y: 40.0,
        width: 40.0,
        height: 30.0,
        radius: Radius::All(6.0),
        style: Style {
            transform,
            ..Style::fill(accent())
        },
    };
    let group = |steps, transform| Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps,
        transform,
        opacity: 1.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    };
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(Color::WHITE.into()),
        steps: vec![group(
            vec![group(
                vec![group(vec![rect(Affine::IDENTITY)], inner)],
                middle,
            )],
            outer,
        )],
    };
    let scene = built(&drawing);
    assert!(scene.layers().is_empty(), "a pure transform adds no layer");

    // And it is the same picture as folding the transforms into the rect.
    let flat = Drawing {
        steps: vec![rect(inner.then(middle).then(outer))],
        ..drawing
    };
    assert!(render(&scene) == render(&built(&flat)));
}

#[test]
fn a_group_fades_its_result_not_each_step_inside_it() {
    // Two overlapping opaque red rects in one 0.5 group. Faded as a group,
    // the overlap is the same half-red as either rect alone; faded per step,
    // the overlap would be three quarters red.
    let red = Color::from_srgb8(220, 40, 40, 255);
    let square = |x, y, width, height| Step::Rect {
        x,
        y,
        width,
        height,
        radius: Radius::None,
        style: Style::fill(red),
    };
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(Color::WHITE.into()),
        steps: vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![
                square(20.0, 20.0, 80.0, 60.0),
                square(60.0, 50.0, 60.0, 60.0),
            ],
            transform: Affine::IDENTITY,
            opacity: 0.5,
            blend: BlendMode::SrcOver,
            clip: None,
            tag: None,
        }],
    };
    let bytes = render(&built(&drawing));
    let only_first = pixel(&bytes, 30, 30);
    let overlap = pixel(&bytes, 70, 60);
    assert_eq!(
        only_first, overlap,
        "the overlap must not be darker than one step of the group"
    );
    assert_ne!(
        overlap,
        [220, 40, 40, 255],
        "the group must actually fade its contents"
    );
}

#[test]
fn a_zero_opacity_group_encodes_nothing_but_is_still_validated() {
    let group = |steps| Step::Group {
        isolated: false,
        knockout: false,
        shadows: Vec::new(),
        steps,
        transform: Affine::IDENTITY,
        opacity: 0.0,
        blend: BlendMode::SrcOver,
        clip: None,
        tag: None,
    };
    let visible = Step::Rect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        radius: Radius::None,
        style: Style::fill(accent()),
    };
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: None,
        steps: vec![group(vec![visible])],
    };
    assert!(built(&drawing).is_empty());

    // Invisible is not unvalidated: a bad step inside still names itself.
    let bad = Step::Rect {
        x: f32::NAN,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        radius: Radius::None,
        style: Style::fill(accent()),
    };
    let drawing = Drawing {
        steps: vec![group(vec![bad])],
        ..drawing
    };
    let mut scene = Scene::new();
    let error = build(&drawing, &mut scene, &Resources::NONE, &Limits::default())
        .expect_err("total validation");
    assert_eq!(error.field, "steps[0].steps[0].x");
    assert!(scene.is_empty());
}

// ------------------------------------------------------------ other steps

#[test]
fn ellipses_lines_and_paths_compose_like_rects() {
    let inner = Affine::rotate_about(0.18, CENTER);
    let dash = Dash::new(&[7.0, 4.0], 2.0);
    let svg = "M 64 28 L 88 52 L 78 86 L 50 86 L 40 52 Z";
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(ink().into()),
        steps: vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![
                Step::Ellipse {
                    cx: 64.0,
                    cy: 50.0,
                    rx: 28.0,
                    ry: 18.0,
                    style: Style {
                        opacity: 0.8,
                        ..Style::fill(Fill::Radial {
                            center: CENTER,
                            radius: 30.0,
                            stops: stops(),
                            extend: Extend::Pad,
                        })
                    },
                },
                Step::Line {
                    points: vec![
                        Point::new(24.0, 100.0),
                        Point::new(50.0, 78.0),
                        Point::new(78.0, 96.0),
                        Point::new(104.0, 74.0),
                    ],
                    style: Style::stroke(Stroke {
                        cap: Cap::Round,
                        join: Join::Round,
                        dash: Some(dash.clone()),
                        ..Stroke::new(accent(), 3.5)
                    }),
                },
                Step::Path {
                    data: PathData::Svg(svg.into()),
                    style: Style {
                        transform: Affine::rotate_about(-0.2, CENTER),
                        ..Style::fill(green())
                    },
                },
            ],
            transform: inner,
            opacity: 0.9,
            blend: BlendMode::SrcOver,
            clip: Some(ClipShape::Rect {
                x: 22.0,
                y: 20.0,
                width: 84.0,
                height: 92.0,
                radius: Radius::All(12.0),
            }),
            tag: None,
        }],
    };
    let drawn = built(&drawing);

    let hand = {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
        let background = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 128.0, 128.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(ink().into()),
            &background,
        )
        .expect("background");
        let clip = PathBuilder::new()
            .rounded_rect(Rect::new(22.0, 20.0, 106.0, 112.0), 12.0)
            .build();
        sb.push_layer(BlendMode::SrcOver, 0.9, inner, Some(&clip))
            .expect("group layer");
        let options = DrawOptions::default();

        // The ellipse, faded as a step.
        sb.push_layer(BlendMode::SrcOver, 0.8, Affine::IDENTITY, None)
            .expect("step layer");
        let ellipse = PathBuilder::new()
            .ellipse(Point::new(64.0, 50.0), Vec2::new(28.0, 18.0))
            .build();
        let radial = Paint::RadialGradient {
            center: CENTER,
            radius: 30.0,
            focal: None,
            stops: intern(&mut sb),
            extend: Extend::Pad,
        };
        sb.fill_with(FillRule::NonZero, inner, &radial, &ellipse, &options)
            .expect("ellipse");
        sb.pop_layer().expect("step layer");

        // The dashed line.
        let mut points = PathBuilder::new();
        points
            .move_to(Point::new(24.0, 100.0))
            .line_to(Point::new(50.0, 78.0))
            .line_to(Point::new(78.0, 96.0))
            .line_to(Point::new(104.0, 74.0));
        let mut line = StrokeStyle::new(3.5);
        line.start_cap = Cap::Round;
        line.end_cap = Cap::Round;
        line.join = Join::Round;
        line.dash = Some(dash);
        sb.stroke_with(
            &line,
            inner,
            &Paint::Solid(accent().into()),
            &points.build(),
            &options,
        )
        .expect("line");

        // The SVG path, turned and then placed by the group.
        let path = parse_path(svg).expect("valid path");
        let turn = Affine::rotate_about(-0.2, CENTER).then(inner);
        sb.fill_with(
            FillRule::NonZero,
            turn,
            &Paint::Solid(green().into()),
            &path,
            &options,
        )
        .expect("path");
        sb.pop_layer().expect("group layer");
        sb.finish().expect("balanced scene");
        scene
    };
    assert!(render(&drawn) == render(&hand));
}

#[test]
fn an_image_inside_a_clipped_faded_group_is_placed_and_clipped_in_group_space() {
    // The image's own box, its radius clip, and the group's clip and fade are
    // three layers of geometry; the transform has to reach all of them.
    const PICTURE: (u32, u32) = (24, 12);
    static SIZES: [(u32, u32); 1] = [PICTURE];
    let mut pixels = Vec::new();
    for y in 0..PICTURE.1 {
        for x in 0..PICTURE.0 {
            pixels.extend([(x * 10) as u8, (y * 20) as u8, 200, 255]);
        }
    }

    let outer_turn = Affine::rotate_about(0.2, CENTER);
    let inner_turn = Affine::translate(Vec2::new(3.0, -2.0));
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: Some(Color::WHITE.into()),
        steps: vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![Step::Image {
                    image: ImageRef::new(0),
                    x: 20.0,
                    y: 30.0,
                    width: 90.0,
                    height: 60.0,
                    fit: Fit::Cover,
                    radius: Radius::All(12.0),
                    opacity: 0.75,
                    sampling: Sampling::Bilinear,
                    tag: Some(Tag {
                        role: Some("Figure".into()),
                        alt: Some("A photo".into()),
                        ..Tag::default()
                    }),
                }],
                transform: inner_turn,
                opacity: 1.0,
                blend: BlendMode::SrcOver,
                clip: None,
                tag: None,
            }],
            transform: outer_turn,
            opacity: 0.9,
            blend: BlendMode::SrcOver,
            clip: Some(ClipShape::Ellipse {
                cx: 64.0,
                cy: 64.0,
                rx: 52.0,
                ry: 44.0,
            }),
            tag: None,
        }],
    };

    let mut drawn = Scene::new();
    build(
        &drawing,
        &mut drawn,
        &Resources::images(&SIZES),
        &Limits::default(),
    )
    .expect("builds");

    let mut expected = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut expected);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
        let background = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 128.0, 128.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(Color::WHITE.into()),
            &background,
        )
        .expect("background");
        let accum = inner_turn.then(outer_turn);
        let group_clip = PathBuilder::new()
            .ellipse(CENTER, Vec2::new(52.0, 44.0))
            .build();
        sb.push_layer(BlendMode::SrcOver, 0.9, outer_turn, Some(&group_clip))
            .expect("group layer");
        sb.push_tag(&otf_2d_engine_scene::ContentTag {
            role: Some("Figure"),
            alt: Some("A photo"),
            ..otf_2d_engine_scene::ContentTag::default()
        })
        .expect("tag");
        let image_clip = PathBuilder::new()
            .rounded_rect(Rect::new(20.0, 30.0, 110.0, 90.0), 12.0)
            .build();
        sb.push_layer(BlendMode::SrcOver, 1.0, accum, Some(&image_clip))
            .expect("image layer");
        // Cover: 24×12 into 90×60 is a uniform 5×, centred in the box.
        let placed = Affine::scale(5.0).then(Affine::translate(Vec2::new(5.0, 30.0)));
        sb.draw_image(
            ImageRef::new(0),
            placed.then(accum),
            Sampling::Bilinear,
            0.75,
        )
        .expect("image");
        sb.pop_layer().expect("image layer");
        sb.pop_tag().expect("tag");
        sb.pop_layer().expect("group layer");
        sb.finish().expect("balanced scene");
    }
    assert_eq!(drawn, expected);

    let views = [ImageView::new(
        &pixels,
        PICTURE.0,
        PICTURE.1,
        PixelFormat::Rgba8Premul,
    )];
    let mut params = RenderParams::new(SIZE, SIZE);
    params.images = Some(&views);
    let mut target = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(&drawn, &mut target.as_target(), &params)
        .expect("renders");
}

#[test]
fn every_ink_kind_keeps_its_own_paint() {
    // CMYK and spots are for vector writers; the scene must carry them
    // unchanged through a gradient, a step opacity and a group clip rather
    // than converting to RGB.
    let spot = Ink::Spot {
        name: "PANTONE 871 C".into(),
        tint: 0.7,
        alternate: otf_2d_engine_draw::ProcessColor::Cmyk(otf_2d_engine_draw::Cmyk::new(
            0.2, 0.3, 0.6, 0.1,
        )),
    };
    let cyan = Ink::Cmyk(otf_2d_engine_draw::Cmyk::new(1.0, 0.0, 0.0, 0.0));
    let drawing = Drawing {
        width: SIZE as f32,
        height: SIZE as f32,
        background: None,
        steps: vec![Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: vec![Step::Rect {
                x: 30.0,
                y: 30.0,
                width: 60.0,
                height: 60.0,
                radius: Radius::All(10.0),
                style: Style {
                    opacity: 0.8,
                    ..Style::fill(Fill::Linear {
                        from: Point::new(30.0, 30.0),
                        to: Point::new(90.0, 90.0),
                        stops: vec![Stop::new(0.0, cyan), Stop::new(1.0, spot)],
                        extend: Extend::Pad,
                    })
                },
            }],
            transform: Affine::rotate_about(0.2, CENTER),
            opacity: 0.9,
            blend: BlendMode::SrcOver,
            clip: Some(ClipShape::Ellipse {
                cx: 64.0,
                cy: 64.0,
                rx: 48.0,
                ry: 44.0,
            }),
            tag: None,
        }],
    };
    let scene = built(&drawing);

    // The same scene by hand: spot interned once, stops interned as given.
    let mut expected = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut expected);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
        let clip = PathBuilder::new()
            .ellipse(CENTER, Vec2::new(48.0, 44.0))
            .build();
        sb.push_layer(
            BlendMode::SrcOver,
            0.9,
            Affine::rotate_about(0.2, CENTER),
            Some(&clip),
        )
        .expect("group layer");
        let spot_ref = sb.spot("PANTONE 871 C").expect("spot");
        let spot = otf_2d_engine_scene::PaintColor::Spot {
            spot: spot_ref,
            tint: 0.7,
            alternate: otf_2d_engine_draw::ProcessColor::Cmyk(otf_2d_engine_draw::Cmyk::new(
                0.2, 0.3, 0.6, 0.1,
            )),
        };
        let cyan =
            otf_2d_engine_scene::PaintColor::Process(otf_2d_engine_draw::ProcessColor::Cmyk(
                otf_2d_engine_draw::Cmyk::new(1.0, 0.0, 0.0, 0.0),
            ));
        let stops = sb
            .intern_stops(&[ColorStop::new(0.0, cyan), ColorStop::new(1.0, spot)])
            .expect("stops");
        let paint = Paint::LinearGradient {
            start: Point::new(30.0, 30.0),
            end: Point::new(90.0, 90.0),
            stops,
            extend: Extend::Pad,
        };
        let path = PathBuilder::new()
            .rounded_rect(Rect::new(30.0, 30.0, 90.0, 90.0), 10.0)
            .build();
        sb.push_layer(BlendMode::SrcOver, 0.8, Affine::IDENTITY, None)
            .expect("step layer");
        sb.fill_with(
            FillRule::NonZero,
            Affine::rotate_about(0.2, CENTER),
            &paint,
            &path,
            &DrawOptions::default(),
        )
        .expect("fill");
        sb.pop_layer().expect("step layer");
        sb.pop_layer().expect("group layer");
        sb.finish().expect("balanced scene");
    }
    assert_eq!(scene, expected);
}
