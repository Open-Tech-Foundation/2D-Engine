//! The CSS colour, CSS font and SVG path parsers (Doc 05 DQ-1, DQ-2).
//!
//! Each syntax a JS caller may write must give exactly the value the
//! longhand gives, errors must point at the byte that is wrong, and no
//! string at all may panic.

use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    Cmyk, Color, Drawing, Ink, Limits, PathBuilder, PathData, Point, Problem, Resources, Step,
    Style, SyntaxError, build, parse_color, parse_path,
};
use otf_2d_engine_draw::{CssFont, Family, FontSpec, FontStyle, Generic, parse_font};
use otf_2d_engine_geom::{PathVerb, Rect};
use otf_2d_engine_scene::Scene;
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

fn rgb(text: &str) -> Color {
    match parse_color(text) {
        Ok(Ink::Rgb(color)) => color,
        other => panic!("{text:?} gave {other:?}"),
    }
}

fn syntax(text: &str) -> SyntaxError {
    parse_color(text).expect_err(text)
}

fn close(a: Color, b: Color) -> bool {
    let (a, b) = (a.to_premul(), b.to_premul());
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6)
}

// ------------------------------------------------------------ colours

#[test]
fn every_spelling_of_a_colour_is_the_same_colour() {
    let red = Color::from_srgb8(255, 0, 0, 255);
    for text in [
        "#f00",
        "#F00F",
        "#ff0000",
        "#ff0000ff",
        "red",
        "RED",
        "  red  ",
        "rgb(255 0 0)",
        "rgb(255, 0, 0)",
        "rgba(255,0,0,1)",
        "rgb(100% 0% 0%)",
        "rgb(255 0 0 / 100%)",
        "rgb(300 -5 0)",
        "rgb(255 none 0)",
        "hsl(0 100% 50%)",
        "hsl(360deg 100% 50%)",
        "hsla(0, 100%, 50%, 1)",
        "hsl(0 100 50)",
    ] {
        assert_eq!(rgb(text), red, "{text}");
    }
    assert_eq!(
        rgb("#0f172a"),
        Color::from_srgb8(15, 23, 42, 255),
        "a hex colour is its bytes exactly"
    );
    assert_eq!(rgb("#0f172acc"), Color::from_srgb8(15, 23, 42, 204));
    assert_eq!(rgb("rebeccapurple"), Color::from_srgb8(102, 51, 153, 255));
    assert_eq!(rgb("transparent"), Color::TRANSPARENT);
}

#[test]
fn hues_and_alphas_land_where_css_puts_them() {
    assert_eq!(rgb("hsl(120 100% 50%)"), rgb("lime"));
    assert_eq!(rgb("hsl(0.5turn 100% 50%)"), rgb("cyan"));
    assert_eq!(rgb("hsl(-120 100% 50%)"), rgb("blue"));
    assert_eq!(rgb("hsl(200grad 100% 50%)"), rgb("cyan"));
    assert!(close(rgb("hsl(3.14159265rad 100% 50%)"), rgb("cyan")));
    assert_eq!(rgb("hsl(0 0% 100%)"), rgb("white"));
    assert_eq!(
        rgb("rgb(255 0 0 / 0.5)"),
        rgb("rgba(255, 0, 0, 50%)"),
        "a number and a percentage alpha agree"
    );
    assert_eq!(
        rgb("rgb(0 0 255 / 0.5)").a,
        0.5,
        "an alpha keeps its precision"
    );
    assert_eq!(rgb("#0000ff80").a, 128.0 / 255.0, "a hex alpha is its byte");
    assert_eq!(
        rgb("rgb(0 0 255 / 0.2)"),
        rgb("#0000ff33"),
        "an alpha that is a byte matches hex"
    );
    assert_eq!(rgb("rgb(0 0 0 / 2)").a, 1.0, "alpha clamps");
    // A fraction that is no byte keeps its precision.
    let gray = rgb("rgb(50% 50% 50%)");
    assert!(close(
        gray,
        Color::from_rgba_f32(0.214_041_14, 0.214_041_14, 0.214_041_14, 1.0)
    ));
}

#[test]
fn device_cmyk_is_a_print_colour() {
    assert_eq!(
        parse_color("device-cmyk(0 0.5 100% 0 / 0.25)"),
        Ok(Ink::Cmyk(Cmyk {
            c: 0.0,
            m: 0.5,
            y: 1.0,
            k: 0.0,
            a: 0.25,
        }))
    );
    assert_eq!(
        parse_color("device-cmyk(0.1, 0.2, 0.3, 0.4)"),
        Ok(Ink::Cmyk(Cmyk::new(0.1, 0.2, 0.3, 0.4)))
    );
    assert_eq!("cyan".parse::<Ink>(), Ok(Ink::Rgb(rgb("#0ff"))));
}

fn near(a: Color, b: Color, tolerance: f32) -> bool {
    let (a, b) = (a.to_premul(), b.to_premul());
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < tolerance)
}

#[test]
fn oklab_and_oklch_land_on_the_srgb_colour_they_name() {
    // References from sRGB through Ottosson's *forward* matrices, to six
    // places: the parser runs the inverse, so this checks one against the
    // other. Six places of Oklab are about 1e-5 of linear light.
    for (oklab, oklch, srgb) in [
        (
            "oklab(0.627955 0.224863 0.125846)",
            "oklch(0.627955 0.257683 29.233885)",
            "red",
        ),
        (
            "oklab(0.866440 -0.233888 0.179498)",
            "oklch(0.866440 0.294827 142.495339)",
            "lime",
        ),
        (
            "oklab(0.452014 -0.032457 -0.311528)",
            "oklch(0.452014 0.313214 264.052021)",
            "blue",
        ),
        (
            "oklab(0.440272 0.088177 -0.133864)",
            "oklch(0.440272 0.160296 303.372990)",
            "rebeccapurple",
        ),
    ] {
        assert!(near(rgb(oklab), rgb(srgb), 1e-4), "{oklab} is {srgb}");
        assert!(near(rgb(oklch), rgb(srgb), 1e-4), "{oklch} is {srgb}");
        assert_eq!(rgb(oklab).space, rgb(srgb).space);
    }
    assert!(close(rgb("oklab(1 0 0)"), Color::WHITE));
    assert!(close(rgb("oklch(100% 0 0)"), Color::WHITE));
    assert_eq!(rgb("oklab(0 0 0)"), Color::BLACK);
    assert_eq!(rgb("oklch(0 0 0)"), Color::BLACK);
}

#[test]
fn tailwind_v4_palette_entries_match_their_hex_fallbacks() {
    // Tailwind v4 defines its palette in `oklch()` and publishes the nearest
    // 8-bit sRGB beside each entry.
    for (text, hex) in [
        ("oklch(63.7% 0.237 25.331)", [0xfb, 0x2c, 0x36, 0xff]), // red-500
        ("oklch(62.3% 0.214 259.815)", [0x2b, 0x7f, 0xff, 0xff]), // blue-500
        ("oklch(72.3% 0.219 149.579)", [0x00, 0xc9, 0x50, 0xff]), // green-500
        ("oklch(20.8% 0.042 265.755)", [0x0f, 0x17, 0x2b, 0xff]), // slate-900
    ] {
        assert_eq!(rgb(text).to_srgb8(), hex, "{text}");
    }
}

#[test]
fn a_colour_outside_srgb_keeps_its_extended_components() {
    // Tailwind's green-500 and blue-500 lie just outside sRGB. The parser
    // keeps them in extended sRGB (D-87); only an 8-bit target clamps.
    let green = rgb("oklch(72.3% 0.219 149.579)").to_straight();
    assert!(green[0] < -0.03, "red below zero: {green:?}");
    let blue = rgb("oklch(62.3% 0.214 259.815)").to_straight();
    assert!(blue[2] > 1.05, "blue above one: {blue:?}");
}

#[test]
fn an_out_of_gamut_oklch_fill_draws_clamped_into_8_bits() {
    // End to end: the extended colour passes validation and encodes; an
    // 8-bit target receives Tailwind's own fallback bytes, clamped, and a
    // float target keeps the negative red.
    let mut drawing = Drawing::new(8.0, 8.0);
    drawing.steps.push(Step::Rect {
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 8.0,
        radius: otf_2d_engine_draw::Radius::None,
        style: Style::fill(rgb("oklch(72.3% 0.219 149.579)")),
    });
    let mut scene = Scene::new();
    build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).unwrap();
    let mut pixmap = Pixmap::new(8, 8, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &RenderParams::new(8, 8))
        .unwrap();
    // Blue is 80.48 of 255 exactly, close to the rounding edge, where the
    // renderer's 8-bit encoder may land one code from `to_srgb8`.
    let got = pixmap.pixel(4, 4).unwrap();
    for (got, want) in got.iter().zip([0x00u8, 0xc9, 0x50, 0xff]) {
        assert!(got.abs_diff(want) <= 1, "{got:?}");
    }
    let mut float = Pixmap::new(8, 8, PixelFormat::Rgba32FPremul);
    CpuRenderer::new()
        .render(&scene, &mut float.as_target(), &RenderParams::new(8, 8))
        .unwrap();
    let pixel = float.pixel_f32(4, 4).unwrap();
    assert!(pixel[0] < -0.03, "{pixel:?}");
}

#[test]
fn oklab_and_oklch_read_every_css_spelling() {
    let base = rgb("oklch(0.6 0.15 30)");
    for text in [
        "oklch(60% 0.15 30)",
        "oklch(0.6 37.5% 30)",
        "oklch(0.6 0.15 30deg)",
        "oklch(0.6 0.15 0.0833333333333turn)",
        "oklch(0.6 0.15 390)",
        "oklch(0.6 0.15 -330)",
        "OKLCH(0.6 0.15 30 / 1)",
        "  oklch( 0.6  0.15  30 / 100% )  ",
    ] {
        assert!(near(rgb(text), base, 1e-6), "{text}");
    }
    // Lightness clamps to 0..=1, chroma at zero; a and b do not clamp.
    assert_eq!(rgb("oklch(150% 0 0)"), rgb("oklch(1 0 0)"));
    assert_eq!(rgb("oklab(-0.5 0 0)"), Color::BLACK);
    assert_eq!(rgb("oklch(0.5 -0.1 40)"), rgb("oklch(0.5 0 0)"));
    assert!(near(
        rgb("oklab(0.6 100% -50%)"),
        rgb("oklab(0.6 0.4 -0.2)"),
        1e-6
    ));
    // `none` is zero, and a gray has no hue to matter.
    assert_eq!(rgb("oklch(0.5 none 200)"), rgb("oklch(0.5 0 0)"));
    assert_eq!(rgb("oklch(0.6 0.15 none)"), rgb("oklch(0.6 0.15 0)"));
    assert_eq!(rgb("oklab(0.5 none none)"), rgb("oklab(0.5 0 0)"));
    // Alpha, as in `rgb()`: a byte-valued alpha is that byte's.
    assert_eq!(rgb("oklch(0.6 0.15 30 / 50%)").a, 0.5);
    assert_eq!(rgb("oklab(0.6 0.1 0.1 / 0.2)").a, rgb("#0000ff33").a);
    assert_eq!(rgb("oklab(0.6 0.1 0.1 / 7)").a, 1.0, "alpha clamps");
}

#[test]
fn a_bad_colour_says_where() {
    for (text, offset, reason) in [
        ("", 0, "expected a colour"),
        ("#12", 1, "expected 3, 4, 6 or 8 hex digits"),
        ("  #ggg", 3, "expected a hex digit"),
        ("rgb(1 2)", 4, "expected 3 components"),
        ("rgb(1, 2 3)", 4, "mixes `,` with spaces or `/`"),
        ("rgb(1 2 3 / 4 5)", 4, "expected one alpha after `/`"),
        ("rgb(1 2 3", 9, "expected `)`"),
        ("rgb(1 x 3)", 6, "expected a number"),
        ("rgb(1px 2 3)", 5, "unknown unit"),
        (
            "rgb(1deg 2 3)",
            4,
            "an angle where a number or percentage belongs",
        ),
        ("hsl(10% 50% 50%)", 4, "a hue is a number or an angle"),
        ("device-cmyk(1 2 3)", 12, "expected 4 components"),
        ("lab(50 0 0)", 0, "unknown colour function"),
        ("oklab(0.5, 0, 0)", 6, "takes no commas"),
        ("oklch(0.5, 0.1, 30)", 6, "takes no commas"),
        ("oklch(0.5 0.1)", 6, "expected 3 components"),
        ("oklch(0.5 0.1 30% )", 14, "a hue is a number or an angle"),
        (
            "oklab(0.5deg 0 0)",
            6,
            "an angle where a number or percentage belongs",
        ),
        (
            "oklch(0.5 1turn 0)",
            10,
            "an angle where a number or percentage belongs",
        ),
        ("oklab(0.5 1e30 0)", 6, "a colour too far outside any gamut"),
        (
            "oklch(0.5 1e300 0)",
            6,
            "a colour too far outside any gamut",
        ),
        ("blurple", 0, "unknown colour name"),
        ("currentcolor", 0, "unknown colour name"),
    ] {
        assert_eq!(syntax(text), SyntaxError { offset, reason }, "{text:?}");
    }
    assert_eq!(
        syntax("#12").to_string(),
        "expected 3, 4, 6 or 8 hex digits at byte 1"
    );
}

// ------------------------------------------------------------ paths

fn longhand(build: impl FnOnce(&mut PathBuilder)) -> otf_2d_engine_geom::Path {
    let mut builder = PathBuilder::new();
    build(&mut builder);
    builder.build()
}

/// A component that starts with a multi-byte character is an error, not a
/// slice through the middle of it (the property test below found `(ኲ®)`).
#[test]
fn a_component_starting_mid_character_is_an_error_not_a_panic() {
    for text in [
        "(ኲ®)",
        "rgb(noኵ 0 0)",
        "rgb(nኵ, 0, 0)",
        "rgb(ኵone 0 0)",
        "hsl(0 noné 0)",
    ] {
        assert!(parse_color(text).is_err(), "{text:?} parsed");
    }
    // Still read as the keyword when it is one.
    assert!(parse_color("rgb(none 0 0)").is_ok());
}

#[test]
fn every_spelling_of_a_path_is_the_same_path() {
    let square = longhand(|b| {
        b.move_to(Point::new(10.0, 10.0))
            .line_to(Point::new(30.0, 10.0))
            .line_to(Point::new(30.0, 30.0))
            .line_to(Point::new(10.0, 30.0))
            .close();
    });
    for text in [
        "M10 10 L30 10 L30 30 L10 30 Z",
        "M 10,10 L 30,10 30,30 10,30 z",
        "M10 10 30 10 30 30 10 30Z",
        "m10 10 l20 0 0 20 -20 0 z",
        "M10 10 H30 V30 H10 Z",
        "m10,10h20v20h-20z",
        "M1e1 1E1 L3e+1 10 L30 30 L1e1 30 Z",
    ] {
        assert_eq!(parse_path(text).unwrap(), square, "{text}");
    }
    assert_eq!(
        parse_path("M0-1.5.5.5").unwrap(),
        longhand(|b| {
            b.move_to(Point::new(0.0, -1.5))
                .line_to(Point::new(0.5, 0.5));
        }),
        "numbers run together as SVG allows"
    );
    assert_eq!(parse_path("").unwrap(), PathBuilder::new().build());
}

#[test]
fn smooth_curves_reflect_the_last_control_point() {
    assert_eq!(
        parse_path("M0 0 C10 0 20 10 20 20 S30 40 40 40").unwrap(),
        parse_path("M0 0 C10 0 20 10 20 20 C20 30 30 40 40 40").unwrap()
    );
    assert_eq!(
        parse_path("M0 0 Q10 0 20 20 T40 40").unwrap(),
        parse_path("M0 0 Q10 0 20 20 Q30 40 40 40").unwrap()
    );
    // After a line there is nothing to reflect: the control is the point.
    assert_eq!(
        parse_path("M0 0 L10 0 S20 10 30 10").unwrap(),
        parse_path("M0 0 L10 0 C10 0 20 10 30 10").unwrap()
    );
    assert_eq!(
        parse_path("M0 0 C1 1 2 2 3 3 T9 9").unwrap(),
        parse_path("M0 0 C1 1 2 2 3 3 Q3 3 9 9").unwrap(),
        "a cubic's control is not a quadratic's"
    );
}

/// `(min y, max y)` of a path's control points.
fn vertical(path: &otf_2d_engine_geom::Path) -> (f64, f64) {
    let bounds = path.control_bounds();
    (bounds.y0, bounds.y1)
}

#[test]
fn arcs_bend_the_way_svg_says() {
    // From (0,0) to (10,0) on a radius of 5: the sweep flag picks the half
    // above (y < 0 on a y-down screen) or below.
    let (top, bottom) = vertical(&parse_path("M0 0 A5 5 0 0 1 10 0").unwrap());
    assert!(
        (top + 5.0).abs() < 1e-9 && bottom.abs() < 1e-9,
        "{top} {bottom}"
    );
    let (top, bottom) = vertical(&parse_path("M0 0 A5 5 0 0 0 10 0").unwrap());
    assert!(
        top.abs() < 1e-9 && (bottom - 5.0).abs() < 1e-9,
        "{top} {bottom}"
    );
    // Radii too small to span the chord grow until they just do.
    assert_eq!(
        parse_path("M0 0 A1 1 0 0 1 10 0").unwrap(),
        parse_path("M0 0 A5 5 0 0 1 10 0").unwrap()
    );
    // The large-arc flag takes the long way round: on a radius of 10 over a
    // chord of 10, well beyond the chord.
    let (top, _) = vertical(&parse_path("M0 0 A10 10 0 1 1 10 0").unwrap());
    assert!(top < -15.0, "{top}");
    // A zero radius is a line; an arc to where it starts is nothing.
    assert_eq!(
        parse_path("M0 0 A0 5 0 0 1 10 0").unwrap(),
        parse_path("M0 0 L10 0").unwrap()
    );
    assert_eq!(
        parse_path("M3 3 A5 5 0 0 1 3 3").unwrap(),
        parse_path("M3 3").unwrap()
    );
    // It ends where it was told to.
    let path = parse_path("M0 0 a5 5 30 1 0 10 4").unwrap();
    let end = *path.points().last().unwrap();
    assert!((end.x - 10.0).abs() < 1e-9 && (end.y - 4.0).abs() < 1e-9);
}

#[test]
fn a_command_after_close_starts_where_the_subpath_did() {
    let path = parse_path("M10 10 L20 10 Z l5 5").unwrap();
    assert_eq!(
        path.verbs(),
        &[
            PathVerb::MoveTo,
            PathVerb::LineTo,
            PathVerb::ClosePath,
            PathVerb::MoveTo,
            PathVerb::LineTo
        ]
    );
    assert_eq!(path.points()[2], Point::new(10.0, 10.0));
    assert_eq!(path.points()[3], Point::new(15.0, 15.0));
}

#[test]
fn a_bad_path_says_where() {
    for (text, offset, reason) in [
        ("L0 0", 0, "path data must start with `M` or `m`"),
        ("  10 10", 2, "expected a command"),
        ("M0 0 L1", 7, "expected a number"),
        ("M0 0 L1,,2", 8, "expected a number"),
        ("M0 0 A1 1 0 2 1 3 3", 12, "expected an arc flag, 0 or 1"),
        ("M0 0 X1 1", 5, "unknown path command"),
        ("M0 0 Z 1 1", 7, "expected a command"),
        ("M0 0 L1e999 0", 6, "expected a number"),
    ] {
        assert_eq!(
            parse_path(text).unwrap_err(),
            SyntaxError { offset, reason },
            "{text:?}"
        );
    }
}

#[test]
fn a_drawing_with_bad_path_data_names_the_field_and_the_byte() {
    let mut drawing = Drawing::new(10.0, 10.0);
    drawing.steps.push(Step::Path {
        data: "M0 0 L5".into(),
        style: Style::fill(Color::BLACK),
    });
    let mut scene = Scene::new();
    let error = build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "steps[0].data: expected a number at byte 7"
    );
    assert!(scene.is_empty());

    // The command limit counts the commands written.
    drawing.steps[0] = Step::Path {
        data: "M0 0 L1 1 2 2 3 3".into(),
        style: Style::fill(Color::BLACK),
    };
    let limits = Limits {
        path_commands: 3,
        ..Limits::default()
    };
    let error = build(&drawing, &mut scene, &Resources::NONE, &limits).unwrap_err();
    assert_eq!(error.problem, Problem::TooMany { limit: 3 });
    build(
        &drawing,
        &mut scene,
        &Resources::NONE,
        &Limits {
            path_commands: 4,
            ..Limits::default()
        },
    )
    .expect("at the limit");
}

#[test]
fn svg_data_draws_as_the_path_it_parses_to() {
    let text = "M48 84 C20 64 8 46 8 30 A20 20 0 0 1 48 22 A20 20 0 0 1 88 30 C88 46 76 64 48 84Z";
    let render = |data: PathData| {
        let mut drawing = Drawing::new(96.0, 96.0);
        drawing.steps.push(Step::Path {
            data,
            style: Style::fill(Color::BLACK),
        });
        let mut scene = Scene::new();
        build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).unwrap();
        let mut pixmap = Pixmap::new(96, 96, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &RenderParams::new(96, 96))
            .unwrap();
        pixmap.into_data()
    };
    assert!(render(text.into()) == render(PathData::Path(parse_path(text).unwrap())));
}

// ------------------------------------------------------------ hostile input

/// `text`, now and then with one character changed, put in or taken out.
fn nearly(text: impl Strategy<Value = String>) -> impl Strategy<Value = String> {
    let slip = (
        any::<prop::sample::Index>(),
        prop::option::of(any::<char>()),
        any::<bool>(),
    );
    (text, prop::option::weighted(0.4, slip)).prop_map(|(text, slip)| {
        let Some((at, new, keep)) = slip else {
            return text;
        };
        let mut chars: Vec<char> = text.chars().collect();
        let at = at.index(chars.len() + 1);
        if !keep && at < chars.len() {
            chars.remove(at);
        }
        if let Some(new) = new {
            chars.insert(at.min(chars.len()), new);
        }
        chars.into_iter().collect()
    })
}

/// Any string, one of the characters colours are written in, or nearly a
/// colour.
fn colour_text() -> impl Strategy<Value = String> {
    let written = prop_oneof![
        "#([0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})",
        "rgba?\\([0-9]{1,3}, [0-9]{1,3}, [0-9]{1,3}(, 0?\\.[0-9]{1,3})?\\)",
        "hsl\\(-?[0-9]{1,3}(deg)? [0-9]{1,2}% [0-9]{1,2}%( / [0-9]{1,2}%)?\\)",
        "oklab\\(0\\.[0-9]{1,3} -?0\\.[0-9]{1,3} -?0\\.[0-9]{1,3}\\)",
        "oklch\\([0-9]{1,2}% 0\\.[0-9]{1,3} [0-9]{1,3}\\.[0-9]{1,2}( / [01])?\\)",
        "device-cmyk\\([0-9]{1,2}% [0-9]{1,2}% [0-9]{1,2}% [0-9]{1,2}%\\)",
        "(red|RebeccaPurple|transparent|white)",
    ];
    prop_oneof![
        "\\PC{0,24}",
        "(#|rgb\\(|hsl\\(|oklab\\(|oklch\\(|device-cmyk\\()[0-9a-f.,/% +-eEdgrntu]{0,20}\\)?",
        nearly(written),
    ]
}

/// Any string, one of the characters paths are written in, or nearly a path.
fn path_text() -> impl Strategy<Value = String> {
    let command = prop_oneof![
        "[MLTmlt]-?[0-9]{1,3} [0-9]{1,3}",
        "[HVhv]-?[0-9]{1,3}(\\.[0-9]{1,2})?",
        "[Cc][0-9]{1,2},[0-9]{1,2} [0-9]{1,2},[0-9]{1,2} -?[0-9]{1,2}-[0-9]{1,2}",
        "[SQsq][0-9]{1,2} [0-9]{1,2} [0-9]{1,2}\\.[0-9]\\.[0-9]",
        "[Aa][0-9]{1,2} [0-9]{1,2} -?[0-9]{1,3} [01] [01] [0-9]{1,2} [0-9]{1,2}",
        "[Zz]",
    ];
    let written = prop::collection::vec(command, 0..8)
        .prop_map(|commands| format!("M10 10 {}", commands.join(" ")));
    prop_oneof![
        "\\PC{0,32}",
        "M[MmLlHhVvCcSsQqTtAaZz0-9.e, -]{0,60}",
        nearly(written),
    ]
}

/// Whatever the string, a colour or an error. Reached: a colour.
#[test]
fn no_string_panics_the_colour_parser() {
    let reach = Reach::new("no_string_panics_the_colour_parser");
    proptest!(ProptestConfig::with_cases(6144), |(text in colour_text())| {
        reach.input(parse_color(&text).is_ok());
    });
    reach.check();
}

/// Whatever the string, a path or an error; and whatever parses is finite or
/// refused by the drawing, never a panic. Reached: a path that is drawn.
#[test]
fn no_string_panics_the_path_parser() {
    let reach = Reach::new("no_string_panics_the_path_parser");
    proptest!(ProptestConfig::with_cases(6144), |(text in path_text())| {
        let mut drawn = false;
        if let Ok(path) = parse_path(&text) {
            let mut drawing = Drawing::new(32.0, 32.0);
            drawing.steps.push(Step::Path { data: PathData::Path(path), style: Style::fill(Color::BLACK) });
            let mut scene = Scene::new();
            if build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).is_ok() {
                let mut pixmap = Pixmap::new(32, 32, PixelFormat::Rgba8Premul);
                CpuRenderer::new()
                    .render(&scene, &mut pixmap.as_target(), &RenderParams::new(32, 32))
                    .unwrap();
                drawn = !scene.is_empty();
            }
        }
        reach.input(drawn);
    });
    reach.check();
}

// ------------------------------------------------------------ golden

fn icons(_bypass_caches: bool) -> Result<Image, String> {
    let mut scene = Scene::new();
    build(
        &icons_drawing(),
        &mut scene,
        &Resources::NONE,
        &Limits::default(),
    )
    .map_err(|e| e.to_string())?;
    let mut pixmap = Pixmap::new(96, 96, PixelFormat::Rgba8Premul);
    let params = RenderParams::new(96, 96);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .map_err(|e| e.to_string())?;
    tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)?;
    Image::from_rgba8(96, 96, pixmap.into_data()).map_err(|e| e.to_string())
}

fn icons_drawing() -> Drawing {
    // A heart from arcs and curves, a rounded tick from relative lines, and
    // a ring from two arcs with even-looking non-zero winding.
    let mut drawing = Drawing::new(96.0, 96.0);
    drawing.background = Some(Color::WHITE.into());
    let fill = |text: &str, color: &str| Step::Path {
        data: text.into(),
        style: Style::fill(parse_color(color).unwrap()),
    };
    drawing.steps.push(fill(
        "M30 52 C14 40 6 30 6 20 A12 12 0 0 1 30 15 A12 12 0 0 1 54 20 C54 30 46 40 30 52Z",
        "crimson",
    ));
    drawing.steps.push(Step::Path {
        data: "m58 22 l8 8 l16 -16".into(),
        style: Style::stroke(otf_2d_engine_draw::Stroke {
            cap: otf_2d_engine_draw::Cap::Round,
            join: otf_2d_engine_draw::Join::Round,
            ..otf_2d_engine_draw::Stroke::new(parse_color("hsl(150 60% 35%)").unwrap(), 5.0)
        }),
    });
    drawing.steps.push(fill(
        "M48 58 a18 18 0 1 0 0.01 0 Z M48 66 a10 10 0 1 1 -0.01 0 Z",
        "#0f172acc",
    ));
    let rect = PathBuilder::new()
        .rect(Rect::new(4.0, 82.0, 92.0, 92.0))
        .build();
    drawing.steps.push(Step::Path {
        data: PathData::Path(rect),
        style: Style::fill(parse_color("rgb(250 204 21 / 70%)").unwrap()),
    });
    drawing
}

/// The parsed paths and CSS colours, written to SVG and rendered back,
/// match their own render within the parity tolerance (cpu's
/// `svg_round_trip`).
#[test]
fn the_parse_golden_survives_svg() {
    let mut scene = Scene::with_unit(otf_2d_engine_scene::SceneUnit::Pixel);
    build(
        &icons_drawing(),
        &mut scene,
        &Resources::NONE,
        &Limits::default(),
    )
    .expect("build");
    svg_round_trip::round_trip(&scene, 96, 96, &Default::default()).expect("round trip");
}

#[test]
fn parse_golden_corpus() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("draw_svg_paths_and_css_colours", icons));
    suite.run_or_panic();
}

// ------------------------------------------------------------ CSS font

fn font(
    families: Vec<Family>,
    size: f32,
    weight: f32,
    style: FontStyle,
    stretch: f32,
    line_height: Option<f32>,
) -> CssFont {
    CssFont {
        font: FontSpec {
            families,
            size,
            weight,
            style,
            stretch,
        },
        line_height,
    }
}

fn named(name: &str) -> Family {
    Family::Named(name.into())
}

#[test]
fn the_font_shorthand_reads_as_css_does() {
    let cases = [
        (
            "16px Inter",
            font(
                vec![named("Inter")],
                16.0,
                400.0,
                FontStyle::Normal,
                100.0,
                None,
            ),
        ),
        (
            "italic bold 12pt/1.5 \"Noto Sans\", sans-serif",
            font(
                vec![named("Noto Sans"), Family::Generic(Generic::SansSerif)],
                16.0,
                700.0,
                FontStyle::Italic,
                100.0,
                Some(1.5),
            ),
        ),
        (
            "oblique 10deg 300 condensed 20px Open   Sans",
            font(
                vec![named("Open Sans")],
                20.0,
                300.0,
                FontStyle::Oblique { angle: Some(10.0) },
                75.0,
                None,
            ),
        ),
        (
            "oblique 20px serif",
            font(
                vec![Family::Generic(Generic::Serif)],
                20.0,
                400.0,
                FontStyle::Oblique { angle: None },
                100.0,
                None,
            ),
        ),
        (
            "normal normal 600 expanded medium/24px monospace",
            font(
                vec![Family::Generic(Generic::Monospace)],
                16.0,
                600.0,
                FontStyle::Normal,
                125.0,
                Some(1.5),
            ),
        ),
        (
            "bolder x-large/120% 'A\\'B', system-ui,emoji",
            font(
                vec![
                    named("A'B"),
                    Family::Generic(Generic::SystemUi),
                    Family::Generic(Generic::Emoji),
                ],
                24.0,
                700.0,
                FontStyle::Normal,
                100.0,
                Some(1.2),
            ),
        ),
        (
            "lighter 1in/normal Serif",
            font(
                vec![Family::Generic(Generic::Serif)],
                96.0,
                100.0,
                FontStyle::Normal,
                100.0,
                None,
            ),
        ),
        (
            "  BOLD 12PX  a b ,  c  ",
            font(
                vec![named("a b"), named("c")],
                12.0,
                700.0,
                FontStyle::Normal,
                100.0,
                None,
            ),
        ),
        (
            "16px தமிழ் Sans",
            font(
                vec![named("தமிழ் Sans")],
                16.0,
                400.0,
                FontStyle::Normal,
                100.0,
                None,
            ),
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(parse_font(text), Ok(expected.clone()), "{text}");
        assert_eq!(text.parse::<CssFont>(), Ok(expected), "{text}");
    }
}

#[test]
fn a_bad_font_shorthand_names_the_byte_at_fault() {
    let cases = [
        ("", 0, "expected a font size"),
        ("16px", 4, "expected a font family"),
        ("16px Inter,", 11, "expected a font family"),
        (
            "16px Inter Sans; x",
            11,
            "an unquoted font family must be identifiers",
        ),
        (
            "1.5em Inter",
            3,
            "a relative length needs a context this crate does not have",
        ),
        (
            "50% Inter",
            2,
            "a relative length needs a context this crate does not have",
        ),
        (
            "larger Inter",
            0,
            "expected a font style, weight, stretch or size",
        ),
        (
            "16 Inter",
            3,
            "expected a font style, weight, stretch or size",
        ),
        ("16furlongs Inter", 2, "unknown unit"),
        (
            "bold bold 16px a",
            5,
            "expected a font style, weight, stretch or size",
        ),
        ("small-caps 12px a", 0, "`small-caps` is not supported"),
        ("1200 16px a", 0, "a font weight must be between 1 and 1000"),
        (
            "oblique 95deg 16px a",
            8,
            "an oblique angle must be between -90deg and 90deg",
        ),
        ("-2px a", 0, "a font size must be greater than 0"),
        ("0px a", 0, "a font size must be greater than 0"),
        ("16px/ a", 6, "expected a number"),
        ("16px/-1 a", 5, "a line height must not be negative"),
        ("16px \"Inter", 11, "unclosed quoted font family"),
        ("16px \"\"", 5, "a font family name must not be empty"),
        ("16px inherit", 5, "a CSS-wide keyword is not a font family"),
        ("16px 3d", 5, "an unquoted font family must be identifiers"),
        (
            "16px a \"b\"",
            7,
            "an unquoted font family must be identifiers",
        ),
        ("caption", 0, "system fonts are not supported"),
        ("inherit", 0, "a CSS-wide keyword needs a context"),
        (
            "normal normal normal normal normal 16px a",
            28,
            "expected a font size",
        ),
    ];
    for (text, offset, reason) in cases {
        assert_eq!(
            parse_font(text),
            Err(SyntaxError { offset, reason }),
            "{text}"
        );
    }
}

/// Any string, or nearly a font shorthand. Reached: a font.
#[test]
fn no_string_makes_the_font_parser_panic() {
    let near = "(italic |oblique -?[0-9]{1,3}deg |bold |[0-9]{1,4} |condensed )*[0-9.]{1,4}(px|pt|em|%|)(/[0-9.]{0,3}(px|%|))? ?(\"[a-z ]*\"?|[a-z-]*)(, ?[a-z-]*)*";
    let written = "(italic |oblique -?[0-8][0-9]deg )?(bold |[1-9]00 )?(condensed )?[1-9][0-9]?(\\.[0-9])?(px|pt)(/1\\.[0-9]|/[1-9]0px)? (\"[a-z ]{1,9}\"|[a-z]{1,9})(, ?[a-z]{1,9}){0,3}";
    let reach = Reach::new("no_string_makes_the_font_parser_panic");
    let text = prop_oneof![1 => any::<String>(), 1 => near, 2 => nearly(written)];
    proptest!(ProptestConfig::with_cases(1024), |(text in text)| {
        reach.input(parse_font(&text).is_ok());
    });
    reach.check();
}
