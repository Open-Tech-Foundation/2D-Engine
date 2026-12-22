//! Box shadows on rects and text boxes (D-102) against Chrome, against the
//! same scene built by hand, and refused where CSS has no meaning for them.
//!
//! `tests/chrome/shadows.py` renders each golden case's box in headless
//! Chrome; drawings composite in sRGB as CSS does, so the colours compare
//! directly. The bounds are the two differences `otf-2d-engine-cpu`'s
//! `tests/shadow.rs` explains: Chrome's three box blurs are a little
//! narrower than CSS's Gaussian, and its rounded corners' edges differ.

use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Affine, BlendMode, Cmyk, Collection, Color, Drawing, Extend, Fill, FontSpec, Ink, Limits,
    PathData, Point, Problem, Radius, Resources, Shadow, Step, Stroke, Style, TextBox, build,
    check,
};
use otf_2d_engine_geom::{PathBuilder, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, FillRule, Paint, Scene, SceneBuilder, StrokeStyle,
};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 140;

fn navy() -> Color {
    Color::from_srgb8(24, 42, 96, 255)
}

fn red() -> Color {
    Color::from_srgb8(206, 68, 44, 255)
}

/// `rgb(… / alpha)`.
fn faded(color: Color, alpha: f32) -> Color {
    let [r, g, b, _] = color.to_srgb8();
    Color::from_srgb8(r, g, b, (alpha * 255.0).round() as u8)
}

fn slate() -> Color {
    Color::from_srgb8(0xe2, 0xe8, 0xf0, 255)
}

fn collection() -> &'static Collection {
    static FONTS: std::sync::OnceLock<Collection> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let mut collection = Collection::new();
        let bytes = fonts::bytes(fonts::TRUETYPE_VARIABLE);
        collection.add(Font::from_bytes(bytes, 0).expect("font"));
        collection
    })
}

/// The two outer shadows of `shadows.py`'s `OUTER`.
fn outer() -> Vec<Shadow> {
    vec![
        Shadow {
            spread: 1.0,
            ..Shadow::new(3.0, 4.0, 6.0, faded(red(), 0.6))
        },
        Shadow {
            spread: 4.0,
            ..Shadow::new(-8.0, 10.0, 14.0, faded(navy(), 0.5))
        },
    ]
}

/// The two inset shadows of `shadows.py`'s `INSET`.
fn inset() -> Vec<Shadow> {
    vec![
        Shadow {
            spread: 2.0,
            inset: true,
            ..Shadow::new(0.0, 4.0, 8.0, faded(navy(), 0.6))
        },
        Shadow {
            inset: true,
            ..Shadow::new(-10.0, -6.0, 10.0, faded(red(), 0.5))
        },
    ]
}

fn rect_step(shadows: Vec<Shadow>) -> Step {
    Step::Rect {
        x: 50.0,
        y: 36.0,
        width: 100.0,
        height: 60.0,
        radius: Radius::All(14.0),
        style: Style {
            shadows,
            ..Style::fill(slate())
        },
    }
}

fn text_box(shadows: Vec<Shadow>, shown: bool) -> TextBox {
    let mut text = TextBox {
        width: Some(120.0),
        height: Some(44.0),
        padding: 10.0,
        background: Some(slate().into()),
        ..TextBox::new(
            "Hamburg",
            40.0,
            44.0,
            FontSpec::new("Noto Sans", 18.0),
            navy(),
        )
    };
    text.style.shadows = shadows;
    if !shown {
        text.style.fill = None;
    }
    text
}

/// The golden cases, with their text shown or left out.
fn cases(text: bool) -> Vec<(&'static str, Step)> {
    vec![
        ("box_shadow_rect_outer", rect_step(outer())),
        ("box_shadow_rect_inset", rect_step(inset())),
        ("box_shadow_text_outer", Step::Text(text_box(outer(), text))),
        ("box_shadow_text_inset", Step::Text(text_box(inset(), text))),
    ]
}

fn drawing(step: Step) -> Drawing {
    let mut drawing = Drawing::new(WIDTH as f32, HEIGHT as f32);
    drawing.background = Some(Color::WHITE.into());
    drawing.steps.push(step);
    drawing
}

fn render(step: Step) -> Result<Vec<u8>, String> {
    let mut scene = Scene::new();
    build(
        &drawing(step),
        &mut scene,
        &Resources::fonts(collection()),
        &Limits::default(),
    )
    .map_err(|e| e.to_string())?;
    render_scene(&scene)
}

fn render_scene(scene: &Scene) -> Result<Vec<u8>, String> {
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.fonts = Some(collection());
    tiles::tiles_match(scene, &params, PixelFormat::Rgba8Premul)?;
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .map_err(|e| e.to_string())?;
    Ok(pixmap.into_data())
}

fn golden(name: &str) -> Result<Image, String> {
    let (_, step) = cases(true)
        .into_iter()
        .find(|(case, _)| *case == name)
        .ok_or("no such case")?;
    Image::from_rgba8(WIDTH, HEIGHT, render(step)?).map_err(|e| e.to_string())
}

#[test]
fn box_shadow_goldens() {
    macro_rules! goldens {
        ($suite:expr; $( $name:ident )*) => {$(
            fn $name(_: bool) -> Result<Image, String> { golden(stringify!($name)) }
            $suite.register(GoldenCase::new(stringify!($name), $name));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    goldens! { suite; box_shadow_rect_outer box_shadow_rect_inset box_shadow_text_outer box_shadow_text_inset }
    assert_eq!(suite.len(), cases(true).len());
    suite.run_or_panic();
}

/// Codes a pixel may differ from Chrome's by, away from the box's corners
/// and at them. On a corner's antialiased edge the shadow is cut by the
/// same coverage the background is drawn with, as CSS specifies, so a
/// quarter of the page shows through a half-covered pixel. Chrome draws the
/// shadow on under an opaque background there, and nothing shows through.
const INTERIOR: u8 = 6;
const CORNER: u8 = 48;

#[test]
fn boxes_with_shadows_match_chrome() {
    for (name, step) in cases(false) {
        let ours = render(step).expect("renders");
        let path = format!("{}/tests/chrome/{name}.png", env!("CARGO_MANIFEST_DIR"));
        let chrome = Image::read_png(path).expect("the Chrome reference");
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        // Only the rects have rounded corners, 14 pixels of them.
        let corner = |x: u32, y: u32| {
            name.contains("rect")
                && ((49..=64).contains(&x) || (135..=150).contains(&x))
                && ((35..=50).contains(&y) || (81..=96).contains(&y))
        };
        let (mut interior, mut edge) = (0, 0);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = ((y * WIDTH + x) * 4) as usize;
                let theirs = chrome.pixel(x, y);
                let off = (0..4)
                    .map(|c| ours[at + c].abs_diff(theirs[c]))
                    .max()
                    .unwrap();
                if corner(x, y) {
                    edge = edge.max(off);
                } else {
                    interior = interior.max(off);
                }
            }
        }
        assert!(
            interior <= INTERIOR && edge <= CORNER,
            "{name}: {interior} codes from Chrome, {edge} at the corners"
        );
    }
}

/// CSS's order: outer shadows, the fill, inset shadows, then the stroke;
/// within each, the first in the list on top. All inside the opacity layer.
#[test]
fn shadows_paint_in_css_order() {
    let mut style = Style {
        stroke: Some(Stroke::new(navy(), 4.0)),
        opacity: 0.8,
        transform: Affine::rotate_about(0.2, Point::new(100.0, 70.0)),
        ..Style::fill(slate())
    };
    // Inset and outer mixed: each kind keeps its own order.
    let (outer, inset) = (outer(), inset());
    style.shadows = vec![
        outer[0].clone(),
        inset[0].clone(),
        inset[1].clone(),
        outer[1].clone(),
    ];
    let transform = style.transform;
    let drawn = render(Step::Rect {
        x: 50.0,
        y: 36.0,
        width: 100.0,
        height: 60.0,
        radius: Radius::All(14.0),
        style,
    })
    .unwrap();

    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(BlendSpace::Srgb).unwrap();
    let rect = Rect::new(50.0, 36.0, 150.0, 96.0);
    let radii = RectRadii::uniform(14.0);
    let page = PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, WIDTH as f64, HEIGHT as f64))
        .build();
    let path = PathBuilder::new().rounded_rect(rect, radii).build();
    let solid = |color: Color| Paint::Solid(color.into());
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &solid(Color::WHITE),
        &page,
    )
    .unwrap();
    sb.push_layer(BlendMode::SrcOver, 0.8, Affine::IDENTITY, None)
        .unwrap();
    let cast = |sb: &mut SceneBuilder<'_>, shadow: &Shadow| {
        let Ink::Rgb(color) = shadow.color else {
            unreachable!()
        };
        let item = BoxShadow {
            offset: Vec2::new(shadow.offset_x as f64, shadow.offset_y as f64),
            blur: shadow.blur as f64,
            spread: shadow.spread as f64,
            inset: shadow.inset,
            ..BoxShadow::new(rect, radii)
        };
        sb.box_shadow(&item, transform, color.into()).unwrap();
    };
    cast(&mut sb, &outer[1]);
    cast(&mut sb, &outer[0]);
    sb.fill(FillRule::NonZero, transform, &solid(slate()), &path)
        .unwrap();
    cast(&mut sb, &inset[1]);
    cast(&mut sb, &inset[0]);
    sb.stroke(&StrokeStyle::new(4.0), transform, &solid(navy()), &path)
        .unwrap();
    sb.pop_layer().unwrap();
    sb.finish().unwrap();
    assert!(drawn == render_scene(&scene).unwrap());
}

/// A box casts its shadow whether or not anything fills it, and a zero-size
/// box with a spread still does.
#[test]
fn a_box_with_only_a_shadow_draws_it() {
    let blank = render(Step::Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
        radius: Radius::None,
        style: Style::default(),
    })
    .unwrap();
    let only = Style {
        shadows: outer(),
        ..Style::default()
    };
    for (width, height) in [(60.0, 40.0), (0.0, 0.0)] {
        let step = Step::Rect {
            x: 80.0,
            y: 50.0,
            width,
            height,
            radius: Radius::None,
            style: only.clone(),
        };
        assert!(render(step).unwrap() != blank, "{width}x{height}");
    }
    let mut text = text_box(outer(), false);
    text.background = None;
    assert!(render(Step::Text(text)).unwrap() != blank);
    // Faded out, nothing of it shows.
    let mut hidden = text_box(outer(), true);
    hidden.style.opacity = 0.0;
    assert!(render(Step::Text(hidden)).unwrap() == blank);
}

/// Print colours reach the scene as given.
#[test]
fn a_shadow_may_be_cmyk() {
    let shadow = Shadow::new(2.0, 2.0, 4.0, Cmyk::new(0.0, 0.0, 0.0, 0.5));
    let mut scene = Scene::new();
    build(
        &drawing(rect_step(vec![shadow])),
        &mut scene,
        &Resources::NONE,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(scene.print_colors().len(), 1);
}

fn refused(step: Step, limits: &Limits) -> (String, Problem) {
    let drawing = drawing(step);
    let resources = Resources::fonts(collection());
    let mut scene = Scene::new();
    let error = build(&drawing, &mut scene, &resources, limits).expect_err("refused");
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    assert_eq!(check(&drawing, &resources, limits), Err(error.clone()));
    (error.field, error.problem)
}

#[test]
fn a_shadow_on_a_step_that_is_not_a_box_is_an_error() {
    let style = || Style {
        shadows: outer(),
        ..Style::default()
    };
    let points = vec![Point::new(0.0, 0.0), Point::new(9.0, 9.0)];
    for (step, kind) in [
        (
            Step::Ellipse {
                cx: 9.0,
                cy: 9.0,
                rx: 4.0,
                ry: 4.0,
                style: style(),
            },
            "ellipse",
        ),
        (
            Step::Line {
                points,
                style: style(),
            },
            "line",
        ),
        (
            Step::Path {
                data: PathData::Svg("M0 0L9 9".into()),
                style: style(),
            },
            "path",
        ),
    ] {
        let (field, problem) = refused(step, &Limits::default());
        assert_eq!(field, "steps[0].style.shadows");
        assert_eq!(problem, Problem::ShadowOnStep { step: kind });
        assert!(problem.to_string().contains(kind));
    }
}

#[test]
fn an_invalid_shadow_is_an_error_that_names_the_field() {
    let good = || Shadow::new(1.0, 1.0, 1.0, navy());
    let nan = f32::NAN;
    let cases = [
        (
            Shadow {
                offset_x: nan,
                ..good()
            },
            "offset_x",
            Problem::NotFinite,
        ),
        (
            Shadow {
                offset_y: f32::INFINITY,
                ..good()
            },
            "offset_y",
            Problem::NotFinite,
        ),
        (
            Shadow {
                blur: -1.0,
                ..good()
            },
            "blur",
            Problem::Negative,
        ),
        (
            Shadow {
                blur: nan,
                ..good()
            },
            "blur",
            Problem::NotFinite,
        ),
        (
            Shadow {
                spread: nan,
                ..good()
            },
            "spread",
            Problem::NotFinite,
        ),
        (
            Shadow {
                color: Ink::Cmyk(Cmyk::new(2.0, 0.0, 0.0, 0.0)),
                ..good()
            },
            "color",
            Problem::NotAFraction,
        ),
    ];
    for (shadow, field, problem) in cases {
        let list = vec![good(), shadow];
        for step in [
            rect_step(list.clone()),
            Step::Text(text_box(list.clone(), true)),
        ] {
            assert_eq!(
                refused(step, &Limits::default()),
                (
                    format!("steps[0].style.shadows[1].{field}"),
                    problem.clone()
                )
            );
        }
    }
    let limits = Limits {
        shadows: 1,
        ..Limits::default()
    };
    assert_eq!(
        refused(rect_step(outer()), &limits),
        (
            "steps[0].style.shadows".into(),
            Problem::TooMany { limit: 1 }
        )
    );
}

/// A gradient fill under an inset shadow still builds: the shadow is its
/// own item, not part of the fill.
#[test]
fn any_fill_may_lie_under_a_shadow() {
    let mut step = rect_step(inset());
    if let Step::Rect { style, .. } = &mut step {
        style.fill = Some(Fill::Linear {
            from: Point::new(50.0, 0.0),
            to: Point::new(150.0, 0.0),
            stops: vec![
                otf_2d_engine_draw::Stop::new(0.0, red()),
                otf_2d_engine_draw::Stop::new(1.0, navy()),
            ],
            extend: Extend::Pad,
        });
    }
    render(step).unwrap();
}
