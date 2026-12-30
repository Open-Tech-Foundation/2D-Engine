//! What the writer emits for each kind of item, what it refuses, and the
//! promises about its output: well-formed, deterministic, escaped, and free
//! of scripts and outside links. The golden corpus round trip lives with
//! the corpus, in `otf-2d-engine-cpu/tests`.

use otf_2d_engine_color::{BlendMode, Cmyk, Color};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Size};
use otf_2d_engine_scene::{
    BlendSpace, Cap, ColorStop, ContentTag, Dash, DrawOptions, Extend, FillRule, FontIdentity,
    FontRef, Glyph, GlyphOptions, ImageRef, Join, LayerOptions, MaskKind, OverprintMode, Paint,
    PaintColor, Sampling, Scene, SceneBuilder, SceneUnit, StrokeStyle, TextRenderMode, TextRun,
    Tiling, TransformRef,
};
use otf_2d_engine_svg::otf_fonts_core::Font;
use otf_2d_engine_svg::{EncodedImage, SvgError, SvgOptions, Unsupported, render_svg};
use otf_2d_engine_testing::fonts;

fn scene_in(unit: SceneUnit, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(unit);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    scene_in(SceneUnit::Pixel, build)
}

fn square() -> otf_2d_engine_geom::Path {
    PathBuilder::new()
        .rect(Rect::new(10.0, 10.0, 30.0, 30.0))
        .build()
}

fn red() -> Paint {
    Paint::Solid(Color::from_srgb8(255, 0, 0, 255).into())
}

fn write(scene: &Scene) -> Result<String, SvgError> {
    write_with(scene, &SvgOptions::new())
}

fn write_with(scene: &Scene, options: &SvgOptions<'_>) -> Result<String, SvgError> {
    let svg = render_svg(scene, Size::new(40.0, 40.0), options)?;
    roxmltree::Document::parse(&svg).unwrap_or_else(|e| panic!("not well-formed: {e}\n{svg}"));
    Ok(svg)
}

fn refused(result: Result<String, SvgError>) -> Unsupported {
    match result {
        Err(SvgError::Unsupported { feature, .. }) => feature,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// -------------------------------------------------------------- blend modes

/// Layers nested in order, a square in the innermost.
fn layers(list: &[(BlendMode, f32)]) -> Scene {
    scene(|sb| {
        for &(mode, alpha) in list {
            sb.push_layer(mode, alpha, Affine::IDENTITY, None).unwrap();
        }
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
        for _ in list {
            sb.pop_layer().unwrap();
        }
    })
}

#[test]
fn a_blend_mode_is_mix_blend_mode() {
    for mode in BlendMode::ALL {
        let svg = write(&layers(&[(mode, 0.5)])).unwrap();
        let style = format!(" style=\"mix-blend-mode:{}\"", mode.css_name());
        assert_eq!(svg.contains(&style), mode != BlendMode::SrcOver, "{svg}");
        assert!(svg.contains("opacity=\"0.5\""), "{svg}");
    }
}

#[test]
fn a_blend_through_a_group_svg_isolates_is_refused() {
    let (plain, screen) = (BlendMode::SrcOver, BlendMode::Screen);
    // A bare group isolates nothing.
    assert!(write(&layers(&[(plain, 1.0), (screen, 0.5)])).is_ok());
    for outer in [(plain, 0.5), (screen, 1.0)] {
        let nested = layers(&[outer, (plain, 1.0), (screen, 1.0)]);
        assert_eq!(refused(write(&nested)), Unsupported::BlendThroughGroup);
    }
}

fn grouped(options: LayerOptions, inside: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    scene(|sb| {
        sb.push_layer_with(&options, Affine::IDENTITY, None)
            .unwrap();
        inside(sb);
        sb.pop_layer().unwrap();
    })
}

fn blend_square(sb: &mut SceneBuilder<'_>, mode: BlendMode, alpha: u8) {
    sb.push_layer(mode, 1.0, Affine::IDENTITY, None).unwrap();
    fill_square(sb, alpha);
    sb.pop_layer().unwrap();
}

fn fill_square(sb: &mut SceneBuilder<'_>, alpha: u8) {
    let paint = Paint::Solid(Color::from_srgb8(9, 90, 200, alpha).into());
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
        .unwrap();
}

#[test]
fn an_isolated_group_is_isolation_isolate() {
    let isolated = LayerOptions {
        isolated: true,
        ..LayerOptions::default()
    };
    let svg = write(&grouped(isolated, |sb| fill_square(sb, 255))).unwrap();
    assert!(svg.contains("<g style=\"isolation:isolate\">"), "{svg}");
    // SVG isolates it as the scene does, so a blend inside is exact.
    let both = LayerOptions {
        alpha: 0.5,
        blend: BlendMode::Darken,
        ..isolated
    };
    let svg = write(&grouped(both, |sb| {
        blend_square(sb, BlendMode::Screen, 255)
    }))
    .unwrap();
    assert!(
        svg.contains("style=\"mix-blend-mode:darken;isolation:isolate\""),
        "{svg}"
    );
}

#[test]
fn a_knockout_group_is_written_only_when_painting_over_is_the_same() {
    let knockout = LayerOptions {
        knockout: true,
        ..LayerOptions::default()
    };
    type Draw = fn(&mut SceneBuilder<'_>);
    let written: [Draw; 3] = [
        // One element, whatever it is.
        |sb| fill_square(sb, 90),
        |sb| {
            blend_square(sb, BlendMode::Screen, 90);
            fill_square(sb, 255);
        },
        |_| {},
    ];
    for draw in written {
        write(&grouped(knockout, draw)).expect("the same as an ordinary group");
    }
    let refused_ones: [Draw; 3] = [
        |sb| {
            fill_square(sb, 255);
            fill_square(sb, 254);
        },
        |sb| {
            fill_square(sb, 255);
            blend_square(sb, BlendMode::SrcOver, 255);
        },
        |sb| {
            fill_square(sb, 255);
            sb.draw_image(ImageRef::new(0), Affine::IDENTITY, Sampling::Bilinear, 1.0)
                .unwrap();
        },
    ];
    for draw in refused_ones {
        let svg = write(&grouped(knockout, draw));
        assert_eq!(refused(svg), Unsupported::Knockout);
    }
}

// ------------------------------------------------------------- the document

#[test]
fn a_filled_square_is_one_path_in_a_sized_document() {
    let svg = write(&scene(|sb| {
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
    }))
    .unwrap();
    assert_eq!(
        svg,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         version=\"1.1\" width=\"40\" height=\"40\" viewBox=\"0 0 40 40\">\n\
         <path d=\"M 10 10 L 30 10 L 30 30 L 10 30 Z\" fill=\"#ff0000\"/>\n\
         </svg>\n"
    );
}

#[test]
fn the_unit_is_written_and_a_logical_scene_is_refused() {
    let draw = |sb: &mut SceneBuilder<'_>| {
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
    };
    let points = write(&scene_in(SceneUnit::Point, draw)).unwrap();
    assert!(points.contains("width=\"40pt\" height=\"40pt\" viewBox=\"0 0 40 40\""));
    let millimetres = write(&scene_in(SceneUnit::Millimeter, draw)).unwrap();
    assert!(millimetres.contains("width=\"40mm\""));
    assert_eq!(
        write(&scene_in(SceneUnit::Logical, draw)),
        Err(SvgError::UnitRequired)
    );
}

#[test]
fn a_bad_extent_or_id_prefix_is_refused() {
    let empty = scene(|_| {});
    for size in [
        Size::new(0.0, 10.0),
        Size::new(10.0, -1.0),
        Size::new(f64::NAN, 10.0),
        Size::new(10.0, f64::INFINITY),
    ] {
        assert_eq!(
            render_svg(&empty, size, &SvgOptions::new()),
            Err(SvgError::InvalidExtent)
        );
    }
    for prefix in ["1a", "a b", "\"x"] {
        assert_eq!(
            write_with(&empty, &SvgOptions::new().with_id_prefix(prefix)),
            Err(SvgError::InvalidIdPrefix)
        );
    }
}

#[test]
fn the_same_scene_gives_the_same_bytes() {
    let build = |sb: &mut SceneBuilder<'_>| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(10, 20, 30, 255)),
                ColorStop::new(1.0, Color::from_srgb8(200, 100, 0, 128)),
            ])
            .unwrap();
        let paint = Paint::LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(40.0, 0.0),
            stops,
            extend: Extend::Reflect,
        };
        sb.push_layer(
            BlendMode::SrcOver,
            0.5,
            Affine::rotate(0.3),
            Some(&square()),
        )
        .unwrap();
        sb.fill(
            FillRule::EvenOdd,
            Affine::scale(1.0 / 3.0),
            &paint,
            &square(),
        )
        .unwrap();
        sb.pop_layer().unwrap();
    };
    let first = write(&scene(build)).unwrap();
    assert_eq!(first, write(&scene(build)).unwrap());
    assert!(first.contains("fill-rule=\"evenodd\""));
    assert!(first.contains("transform=\"matrix(0.333333 0 0 0.333333 0 0)\""));
}

// ------------------------------------------------------------- paints

#[test]
fn colours_are_srgb_hex_with_a_separate_opacity() {
    let svg = write(&scene(|sb| {
        let translucent = Paint::Solid(Color::from_srgb8(0x2b, 0x7f, 0xff, 128).into());
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &translucent, &square())
            .unwrap();
    }))
    .unwrap();
    assert!(
        svg.contains("fill=\"#2b7fff\" fill-opacity=\"0.502\""),
        "{svg}"
    );
}

#[test]
fn cmyk_and_spot_colours_fall_back_to_srgb() {
    let cmyk = Cmyk::new(0.0, 1.0, 1.0, 0.0);
    let expected = PaintColor::from(cmyk).to_rgb(None).to_srgb8();
    let svg = write(&scene(|sb| {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(cmyk.into()),
            &square(),
        )
        .unwrap();
        let spot = sb.spot("PANTONE 485 C").unwrap();
        let paint = Paint::Solid(PaintColor::Spot {
            spot,
            tint: 1.0,
            alternate: Color::from_srgb8(0, 128, 0, 255).into(),
        });
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    }))
    .unwrap();
    let hex = format!(
        "fill=\"#{:02x}{:02x}{:02x}\"",
        expected[0], expected[1], expected[2]
    );
    assert!(svg.contains(&hex), "{svg}");
    assert!(svg.contains("fill=\"#008000\""), "{svg}");
    assert!(!svg.contains("PANTONE"), "spot names are not written");
}

#[test]
fn gradients_are_defined_once_and_shared() {
    let svg = write(&scene(|sb| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(255, 0, 0, 255)),
                ColorStop::new(1.0, Color::from_srgb8(0, 0, 255, 255)),
            ])
            .unwrap();
        let linear = Paint::LinearGradient {
            start: Point::new(10.0, 0.0),
            end: Point::new(30.0, 0.0),
            stops,
            extend: Extend::Repeat,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &linear, &square())
            .unwrap();
        sb.stroke(&StrokeStyle::new(2.0), Affine::IDENTITY, &linear, &square())
            .unwrap();
        let radial = Paint::RadialGradient {
            center: Point::new(20.0, 20.0),
            radius: 10.0,
            focal: Some(Point::new(22.0, 18.0)),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &radial, &square())
            .unwrap();
    }))
    .unwrap();
    assert_eq!(svg.matches("<linearGradient").count(), 1, "{svg}");
    assert!(svg.contains(
        "<linearGradient id=\"g0\" gradientUnits=\"userSpaceOnUse\" x1=\"10\" y1=\"0\" \
         x2=\"30\" y2=\"0\" spreadMethod=\"repeat\">"
    ));
    assert!(svg.contains("fill=\"url(#g0)\"") && svg.contains("stroke=\"url(#g0)\""));
    assert!(svg.contains(
        "<radialGradient id=\"g1\" gradientUnits=\"userSpaceOnUse\" cx=\"20\" cy=\"20\" r=\"10\" \
         fx=\"22\" fy=\"18\">"
    ));
    // Opaque stops: no extra stops are needed.
    assert_eq!(svg.matches("<stop").count(), 4, "{svg}");
}

#[test]
fn a_fade_in_alpha_gets_stops_that_follow_premultiplied_interpolation() {
    let svg = write(&scene(|sb| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(255, 0, 0, 255)),
                ColorStop::new(1.0, Color::from_srgb8(0, 0, 255, 0)),
            ])
            .unwrap();
        let paint = Paint::LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(40.0, 0.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    }))
    .unwrap();
    assert_eq!(svg.matches("<stop").count(), 17, "{svg}");
    // Halfway, premultiplied: still pure red, half opaque. Straight
    // interpolation would have made it purple.
    assert!(
        svg.contains("<stop offset=\"0.5\" stop-color=\"#ff0000\" stop-opacity=\"0.502\"/>"),
        "{svg}"
    );
}

#[test]
fn unexpressible_gradients_are_refused() {
    let focal_outside = scene(|sb| {
        let stops = sb
            .intern_stops(&[ColorStop::new(0.0, Color::from_srgb8(0, 0, 0, 255))])
            .unwrap();
        let paint = Paint::RadialGradient {
            center: Point::new(20.0, 20.0),
            radius: 5.0,
            focal: Some(Point::new(2.0, 20.0)),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    });
    assert_eq!(
        refused(write(&focal_outside)),
        Unsupported::FocalOutsideCircle
    );
}

#[test]
fn a_conic_gradient_is_refused() {
    let svg = write(&scene(|sb| {
        let stops = sb
            .intern_stops(&[ColorStop::new(0.0, Color::from_srgb8(0, 0, 0, 255))])
            .unwrap();
        let paint = Paint::ConicGradient {
            center: Point::new(20.0, 20.0),
            start_angle: 0.0,
            turns: (0.0, 1.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    }));
    assert_eq!(refused(svg), Unsupported::ConicGradient);
    assert_eq!(Unsupported::ConicGradient.to_string(), "a conic gradient");
}

#[test]
fn an_image_paint_is_refused() {
    let svg = write(&scene(|sb| {
        let transform = sb.intern_transform(Affine::IDENTITY).unwrap();
        let paint = Paint::Image {
            image: ImageRef::new(0),
            sampling: Sampling::Bilinear,
            transform,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    }));
    assert_eq!(refused(svg), Unsupported::ImagePaint);
}

#[test]
fn overprint_is_refused() {
    let svg = write(&scene(|sb| {
        sb.fill_with(
            FillRule::NonZero,
            Affine::IDENTITY,
            &red(),
            &square(),
            &DrawOptions::overprint(OverprintMode::Standard),
        )
        .unwrap();
    }));
    assert_eq!(refused(svg), Unsupported::Overprint);
}

// ------------------------------------------------------------- strokes

#[test]
fn a_stroke_keeps_its_style() {
    let svg = write(&scene(|sb| {
        let style = StrokeStyle {
            width: 3.0,
            join: Join::Miter { limit: 7.5 },
            start_cap: Cap::Round,
            end_cap: Cap::Round,
            dash: Some(Dash::new(&[4.0, 2.5], 1.0)),
        };
        sb.stroke(&style, Affine::IDENTITY, &red(), &square())
            .unwrap();
        let bevel = StrokeStyle {
            join: Join::Bevel,
            start_cap: Cap::Square,
            end_cap: Cap::Square,
            ..StrokeStyle::new(1.0)
        };
        sb.stroke(&bevel, Affine::IDENTITY, &red(), &square())
            .unwrap();
    }))
    .unwrap();
    assert!(
        svg.contains(
            "fill=\"none\" stroke=\"#ff0000\" stroke-width=\"3\" stroke-miterlimit=\"7.5\" \
         stroke-linecap=\"round\" stroke-dasharray=\"4,2.5\" stroke-dashoffset=\"1\""
        ),
        "{svg}"
    );
    assert!(
        svg.contains("stroke-linejoin=\"bevel\" stroke-linecap=\"square\""),
        "{svg}"
    );
}

#[test]
fn different_start_and_end_caps_are_refused() {
    let svg = write(&scene(|sb| {
        let style = StrokeStyle {
            start_cap: Cap::Round,
            end_cap: Cap::Butt,
            ..StrokeStyle::new(2.0)
        };
        sb.stroke(&style, Affine::IDENTITY, &red(), &square())
            .unwrap();
    }));
    assert_eq!(refused(svg), Unsupported::MixedCaps);
}

#[test]
fn curves_stay_curves() {
    let svg = write(&scene(|sb| {
        let mut b = PathBuilder::new();
        b.move_to(Point::new(0.0, 0.0));
        b.quad_to(Point::new(10.0, 20.0), Point::new(20.0, 0.0));
        b.curve_to(
            Point::new(25.0, 5.0),
            Point::new(30.0, 5.0),
            Point::new(35.5, 0.25),
        );
        sb.stroke(&StrokeStyle::new(1.0), Affine::IDENTITY, &red(), &b.build())
            .unwrap();
    }))
    .unwrap();
    assert!(
        svg.contains("d=\"M 0 0 Q 10 20 20 0 C 25 5 30 5 35.5 0.25\""),
        "{svg}"
    );
}

// ------------------------------------------------------------- layers and clips

#[test]
fn a_layer_is_a_group_with_its_clip_and_opacity() {
    let svg = write(&scene(|sb| {
        sb.push_layer(BlendMode::SrcOver, 0.25, Affine::IDENTITY, Some(&square()))
            .unwrap();
        let circle = PathBuilder::new()
            .circle(Point::new(20.0, 20.0), 8.0)
            .build();
        sb.push_layer(BlendMode::SrcOver, 1.0, Affine::rotate(0.5), Some(&circle))
            .unwrap();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
    }))
    .unwrap();
    assert!(
        svg.contains(
            "<clipPath id=\"c0\" clipPathUnits=\"userSpaceOnUse\"><rect x=\"10\" y=\"10\" \
         width=\"20\" height=\"20\"/></clipPath>"
        ),
        "{svg}"
    );
    assert!(
        svg.contains("<g clip-path=\"url(#c0)\" opacity=\"0.25\">"),
        "{svg}"
    );
    assert!(svg.contains("<g clip-path=\"url(#c1)\">"), "{svg}");
    assert!(
        svg.contains("<clipPath id=\"c1\" clipPathUnits=\"userSpaceOnUse\"><path d=\"M "),
        "{svg}"
    );
    assert_eq!(svg.matches("</g>").count(), 2);
}

// ------------------------------------------------------------- tags

/// D-109: the group names the mask, whose definition says which kind it is.
#[test]
fn a_masked_layer_is_a_group_with_a_mask() {
    let draw = |kind, space, blends: bool| {
        write(&scene(|sb| {
            sb.set_blend_space(space).unwrap();
            sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
                .unwrap();
            if blends {
                blend_square(sb, BlendMode::Multiply, 255);
            }
            fill_square(sb, 255);
            sb.push_mask(kind).unwrap();
            fill_square(sb, 128);
            sb.pop_layer().unwrap();
            sb.pop_layer().unwrap();
            fill_square(sb, 255);
        }))
    };
    for (kind, space, attribute) in [
        (
            MaskKind::Alpha,
            BlendSpace::Srgb,
            " style=\"mask-type:alpha\"",
        ),
        (
            MaskKind::Alpha,
            BlendSpace::LinearLight,
            " style=\"mask-type:alpha\"",
        ),
        (MaskKind::Luminosity, BlendSpace::Srgb, ""),
        (
            MaskKind::Luminosity,
            BlendSpace::LinearLight,
            " color-interpolation=\"linearRGB\"",
        ),
    ] {
        let svg = draw(kind, space, false).unwrap();
        let mask = format!(
            "<mask id=\"m0\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" \
             width=\"40\" height=\"40\"{attribute}>\n<path"
        );
        assert!(svg.contains(&mask), "{svg}");
        assert!(
            svg.contains("<g mask=\"url(#m0)\" opacity=\"0.5\">\n<path"),
            "{svg}"
        );
        let body = &svg[svg.find("</defs>").unwrap()..];
        assert_eq!(
            body.matches("<path").count(),
            2,
            "the mask is not drawn: {svg}"
        );
        // SVG isolates what it masks.
        assert!(matches!(
            refused(draw(kind, space, true)),
            Unsupported::BlendThroughGroup
        ));
    }
}

#[test]
fn a_tag_is_a_group_with_its_id_language_and_title() {
    let svg = write(&scene(|sb| {
        sb.push_tag(&ContentTag {
            role: None,
            id: Some("card-1"),
            alt: Some("Tom & \"Jerry\" <script>alert(1)</script>"),
            lang: Some("ta-IN"),
        })
        .unwrap();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
        sb.pop_tag().unwrap();
    }))
    .unwrap();
    assert!(
        svg.contains(
            "<g id=\"card-1\" xml:lang=\"ta-IN\"><title>Tom &amp; &quot;Jerry&quot; \
         &lt;script&gt;alert(1)&lt;/script&gt;</title>"
        ),
        "{svg}"
    );
    assert!(!svg.contains("<script"));
}

#[test]
fn a_tag_role_is_refused_unless_left_out() {
    let tagged = scene(|sb| {
        sb.push_tag(&ContentTag::role("Figure").with_id("fig"))
            .unwrap();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
        sb.pop_tag().unwrap();
    });
    assert_eq!(refused(write(&tagged)), Unsupported::TagRole);
    let svg = write_with(&tagged, &SvgOptions::new().omitting_tag_roles()).unwrap();
    assert!(
        svg.contains("<g id=\"fig\">") && !svg.contains("Figure"),
        "{svg}"
    );
}

#[test]
fn tag_ids_are_checked_and_never_collide_with_made_up_ones() {
    let ids = |first: &'static str, second: &'static str| {
        scene(move |sb| {
            for id in [first, second] {
                sb.push_tag(&ContentTag::id(id)).unwrap();
                sb.pop_tag().unwrap();
            }
        })
    };
    assert_eq!(
        write(&ids("a\"b", "c")),
        Err(SvgError::InvalidId("a\"b".into()))
    );
    assert_eq!(
        write(&ids("x", "x")),
        Err(SvgError::DuplicateId("x".into()))
    );
    // A tag already named `c0`: the clip takes the next free ID.
    let svg = write(&scene(|sb| {
        sb.push_tag(&ContentTag::id("c0")).unwrap();
        sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&square()))
            .unwrap();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &red(), &square())
            .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_tag().unwrap();
    }))
    .unwrap();
    assert!(svg.contains("<clipPath id=\"c1\""), "{svg}");
    let prefixed = write_with(
        &scene(|sb| {
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&square()))
                .unwrap();
            sb.pop_layer().unwrap();
        }),
        &SvgOptions::new().with_id_prefix("card-"),
    )
    .unwrap();
    assert!(prefixed.contains("<clipPath id=\"card-c0\""), "{prefixed}");
}

#[test]
fn text_xml_cannot_carry_is_refused() {
    let svg = write(&scene(|sb| {
        sb.push_tag(&ContentTag {
            role: None,
            id: Some("bell"),
            alt: Some("bell \u{7}"),
            lang: None,
        })
        .unwrap();
        sb.pop_tag().unwrap();
    }));
    assert_eq!(svg, Err(SvgError::InvalidText));
}

// ------------------------------------------------------------- images

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes
}

#[test]
fn an_image_is_its_file_as_a_data_uri() {
    let png = png_header(4, 2);
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
    let files = vec![
        EncodedImage::new(&png, 4, 2),
        EncodedImage::new(&jpeg, 3, 3),
    ];
    let scene = scene(|sb| {
        sb.draw_image(ImageRef::new(0), Affine::scale(2.0), Sampling::Nearest, 0.5)
            .unwrap();
        sb.draw_image(ImageRef::new(1), Affine::IDENTITY, Sampling::Bilinear, 1.0)
            .unwrap();
    });
    let svg = write_with(&scene, &SvgOptions::new().with_images(&files)).unwrap();
    let mut encoded = String::new();
    for chunk in png.chunks(3) {
        // A small reference encoder, so the test does not trust the one under test.
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for i in 0..=chunk.len() {
            encoded.push(char::from(alphabet[(n >> (18 - 6 * i) & 63) as usize]));
        }
        for _ in chunk.len()..3 {
            encoded.push('=');
        }
    }
    assert!(
        svg.contains(&format!(
            "<image width=\"4\" height=\"2\" preserveAspectRatio=\"none\" \
         transform=\"matrix(2 0 0 2 0 0)\" opacity=\"0.5\" image-rendering=\"optimizeSpeed\" \
         xlink:href=\"data:image/png;base64,{encoded}\"/>"
        )),
        "{svg}"
    );
    assert!(
        svg.contains("xlink:href=\"data:image/jpeg;base64,/9j/4AECAw==\""),
        "{svg}"
    );
}

#[test]
fn a_missing_or_unknown_image_is_refused() {
    let scene = scene(|sb| {
        sb.draw_image(ImageRef::new(0), Affine::IDENTITY, Sampling::Bilinear, 1.0)
            .unwrap();
    });
    assert_eq!(write(&scene), Err(SvgError::MissingImage(ImageRef::new(0))));
    let svg_file = b"<svg onload=\"alert(1)\"/>";
    let gif = b"GIF89a\x01\x00\x01\x00";
    let png = png_header(5, 5);
    for (bytes, width) in [(&svg_file[..], 1), (&gif[..], 1), (&png[..], 4)] {
        let files = vec![EncodedImage::new(bytes, width, 5)];
        assert_eq!(
            write_with(&scene, &SvgOptions::new().with_images(&files)),
            Err(SvgError::InvalidImage(ImageRef::new(0)))
        );
    }
}

// ------------------------------------------------------------- glyphs

fn font(name: &str) -> Font {
    Font::from_bytes(fonts::bytes(name), 0).unwrap()
}

/// Which face `font` is, as a scene records it (D-97).
fn identity(font: &Font) -> FontIdentity {
    FontIdentity::new(font.fingerprint(), font.index())
}

fn run(sb: &mut SceneBuilder<'_>, options: GlyphOptions) {
    sb.add_font(FontRef::new(0), identity(&font(fonts::TRUETYPE_VARIABLE)))
        .unwrap();
    let glyphs = [
        Glyph {
            id: 36,
            x: 2.0,
            y: 30.0,
        },
        Glyph {
            id: 37,
            x: 18.0,
            y: 30.0,
        },
    ];
    sb.draw_glyphs(
        FontRef::new(0),
        24.0,
        Affine::IDENTITY,
        &red(),
        &glyphs,
        options,
        None,
    )
    .unwrap();
}

#[test]
fn glyphs_are_written_as_outlines_and_bold_as_a_stroke() {
    let fonts = vec![font(fonts::TRUETYPE_VARIABLE)];
    let options = SvgOptions::new().with_fonts(&fonts);
    let plain = write_with(&scene(|sb| run(sb, GlyphOptions::default())), &options).unwrap();
    assert!(
        !plain.contains("<text") && !plain.contains("<font"),
        "{plain}"
    );
    assert_eq!(plain.matches("<path d=\"M ").count(), 1, "{plain}");
    assert!(!plain.contains("stroke"), "{plain}");

    let bold = GlyphOptions {
        synthetic_bold: 0.05,
        ..GlyphOptions::default()
    };
    let svg = write_with(&scene(|sb| run(sb, bold)), &options).unwrap();
    assert!(
        svg.contains("stroke=\"#ff0000\" stroke-width=\"1.2\" stroke-linejoin=\"round\""),
        "{svg}"
    );
}

#[test]
fn glyphs_need_their_font_and_colour_glyphs_are_refused() {
    let scene = scene(|sb| run(sb, GlyphOptions::default()));
    assert_eq!(write(&scene), Err(SvgError::MissingFont(FontRef::new(0))));

    let colr = vec![font(fonts::COLR)];
    // The test font paints 'b' in colour (cpu's colour-glyph sheet).
    let color_glyph = colr[0].glyph_id('b').expect("glyph").0;
    let scene = scene_in(SceneUnit::Pixel, |sb| {
        sb.add_font(FontRef::new(0), identity(&colr[0])).unwrap();
        sb.draw_glyphs(
            FontRef::new(0),
            24.0,
            Affine::IDENTITY,
            &red(),
            &[Glyph {
                id: color_glyph,
                x: 2.0,
                y: 30.0,
            }],
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    });
    let result = write_with(&scene, &SvgOptions::new().with_fonts(&colr));
    assert!(
        matches!(
            result,
            Err(SvgError::Unsupported {
                feature: Unsupported::ColorGlyph { .. },
                ..
            })
        ),
        "{result:?}"
    );
}

/// A font collection is a source by face, as the drawing API numbers the
/// faces it matched: the same document as from the fonts listed in face
/// order, and a face it lacks is a missing font.
#[test]
fn a_font_collection_is_a_source_by_face() {
    use otf_2d_engine_svg::otf_fonts_core::Collection;
    let fonts = vec![font(fonts::CFF), font(fonts::TRUETYPE_VARIABLE)];
    let mut collection = Collection::new();
    for font in &fonts {
        collection.add(font.clone());
    }
    let one = |face: u32| {
        scene(|sb| {
            // Face 2 is not in the collection: a missing font.
            let recorded = fonts.get(face as usize).unwrap_or(&fonts[0]);
            sb.add_font(FontRef::new(face), identity(recorded)).unwrap();
            sb.draw_glyphs(
                FontRef::new(face),
                24.0,
                Affine::IDENTITY,
                &red(),
                &[Glyph {
                    id: 3,
                    x: 2.0,
                    y: 30.0,
                }],
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        })
    };
    for face in [0, 1] {
        assert_eq!(
            write_with(&one(face), &SvgOptions::new().with_fonts(&collection)),
            write_with(&one(face), &SvgOptions::new().with_fonts(&fonts))
        );
    }
    assert_eq!(
        write_with(&one(2), &SvgOptions::new().with_fonts(&collection)),
        Err(SvgError::MissingFont(FontRef::new(2)))
    );
}

/// Each font lent is checked against the face the scene recorded (D-97),
/// from a list or a collection alike: a list in another order, or another
/// collection with enough faces, writes no document.
#[test]
fn fonts_that_are_not_the_faces_the_scene_records_are_refused() {
    use otf_2d_engine_svg::otf_fonts_core::Collection;
    let fonts = vec![font(fonts::CFF), font(fonts::TRUETYPE_VARIABLE)];
    let collection = |list: &[Font]| {
        let mut collection = Collection::new();
        for font in list {
            collection.add(font.clone());
        }
        collection
    };
    let both = scene(|sb| {
        for (face, font) in fonts.iter().enumerate() {
            let face = FontRef::new(face as u32);
            sb.add_font(face, identity(font)).unwrap();
            sb.draw_glyphs(
                face,
                24.0,
                Affine::IDENTITY,
                &red(),
                &[Glyph {
                    id: 3,
                    x: 2.0,
                    y: 30.0,
                }],
                GlyphOptions::default(),
                None,
            )
            .unwrap();
        }
    });
    let right = write_with(&both, &SvgOptions::new().with_fonts(&fonts)).expect("writes");
    let reloaded = vec![font(fonts::CFF), font(fonts::TRUETYPE_VARIABLE)];
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&reloaded)),
        Ok(right.clone())
    );
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&collection(&fonts))),
        Ok(right)
    );

    let swapped = vec![fonts[1].clone(), fonts[0].clone()];
    let other = vec![font(fonts::HEBREW), font(fonts::TAMIL)];
    let mismatch = |found: &Font| {
        Err(SvgError::FontMismatch {
            font: FontRef::new(0),
            expected: Some(identity(&fonts[0])),
            found: identity(found),
        })
    };
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&swapped)),
        mismatch(&fonts[1])
    );
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&collection(&swapped))),
        mismatch(&fonts[1])
    );
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&other)),
        mismatch(&other[0])
    );
    assert_eq!(
        write_with(&both, &SvgOptions::new().with_fonts(&collection(&other))),
        mismatch(&other[0])
    );
}

#[test]
fn errors_describe_themselves() {
    let cases = [
        (SvgError::UnitRequired, "physical unit"),
        (SvgError::MissingFont(FontRef::new(2)), "font 2"),
        (
            SvgError::FontMismatch {
                font: FontRef::new(2),
                expected: Some(FontIdentity::new(1, 0)),
                found: FontIdentity::new(2, 0),
            },
            "font 2 is not the face",
        ),
        (
            SvgError::FontMismatch {
                font: FontRef::new(2),
                expected: None,
                found: FontIdentity::new(2, 0),
            },
            "records no face for font 2",
        ),
        (SvgError::InvalidImage(ImageRef::new(1)), "image 1"),
        (
            SvgError::Unsupported {
                item: 4,
                feature: Unsupported::MixedCaps,
            },
            "item 4: SVG 1.1 cannot express a stroke with different start and end caps",
        ),
    ];
    for (error, text) in cases {
        assert!(error.to_string().contains(text), "{error}");
    }
}

// ----------------------------------------------------------- tiling patterns

/// A square filled with a pattern of one square.
fn tiled(tiling: Tiling, color: Option<Color>, transform: Affine) -> Scene {
    scene(|sb| {
        sb.push_pattern(&tiling).unwrap();
        fill_square(sb, 102);
        let paint = Paint::Pattern {
            pattern: sb.pop_pattern().unwrap(),
            transform: sb.intern_transform(transform).unwrap(),
            color: color.map(Into::into),
        };
        for _ in 0..2 {
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
                .unwrap();
        }
    })
}

#[test]
fn a_pattern_is_written_once_with_its_transform() {
    let tiling = Tiling::new(Rect::new(1.0, 2.0, 41.0, 37.5));
    let svg = write(&tiled(tiling, None, Affine::scale(0.25))).unwrap();
    assert_eq!(svg.matches("<pattern ").count(), 1, "{svg}");
    assert!(
        svg.contains(
            "patternUnits=\"userSpaceOnUse\" x=\"1\" y=\"2\" width=\"40\" height=\"35.5\" \
             viewBox=\"1 2 40 35.5\" patternTransform=\"matrix(0.25 0 0 0.25 0 0)\">"
        ),
        "{svg}"
    );
    assert_eq!(svg.matches("fill=\"url(#p0)\"").count(), 2, "{svg}");
    assert!(!svg.contains("clip-path"), "tiles edge to edge: {svg}");
}

/// SVG measures a pattern's content from the corner of its tile: a `viewBox`
/// that is the tile keeps it where the scene has it, whatever the corner, and
/// a tile at the origin needs none.
#[test]
fn a_tile_away_from_the_origin_gets_a_view_box() {
    let written = |x: f64, y: f64| {
        let tiling = Tiling {
            x_step: 50.0,
            ..Tiling::new(Rect::new(x, y, x + 40.0, y + 40.0))
        };
        write(&tiled(tiling, None, Affine::IDENTITY)).unwrap()
    };
    for (x, y, view_box) in [
        (3.0, 0.0, "3 0 50 40"),
        (0.0, -7.0, "0 -7 50 40"),
        (-2.5, 0.125, "-2.5 0.125 50 40"),
    ] {
        let svg = written(x, y);
        assert!(svg.contains(&format!(" viewBox=\"{view_box}\">")), "{svg}");
    }
    let pattern = written(0.0, -0.0);
    let pattern = &pattern[pattern.find("<pattern").unwrap()..];
    assert!(!pattern.contains("viewBox"), "{pattern}");
}

/// SVG has no step: the pattern's box is the step, and the tile is cut to
/// its own box, once for each step it reaches over.
#[test]
fn gaps_and_overlaps_are_written_with_a_clip() {
    let tiling = |x_step, y_step| Tiling {
        x_step,
        y_step,
        ..Tiling::new(Rect::new(0.0, 0.0, 40.0, 40.0))
    };
    let count = |tiling| {
        let svg = write(&tiled(tiling, None, Affine::IDENTITY)).unwrap();
        svg.matches("<g").count()
    };
    assert_eq!(count(tiling(50.0, 60.0)), 1);
    assert_eq!(count(tiling(30.0, 40.0)), 2);
    assert_eq!(count(tiling(15.0, 25.0)), 6);
}

#[test]
fn a_stencil_is_written_in_the_colour_it_is_used_with() {
    let tiling = Tiling {
        uncolored: true,
        ..Tiling::new(Rect::new(0.0, 0.0, 40.0, 40.0))
    };
    let ink = Color::from_srgb8(200, 30, 60, 128);
    let svg = write(&tiled(tiling, Some(ink), Affine::IDENTITY)).unwrap();
    assert!(!svg.contains("#095ac8"), "its own colour: {svg}");
    // 102/255 of 128/255.
    assert!(
        svg.contains("fill=\"#c81e3c\" fill-opacity=\"0.2008\""),
        "{svg}"
    );
}

#[test]
fn what_svg_cannot_show_is_refused_inside_a_pattern_too() {
    let scene = scene(|sb| {
        sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 40.0, 40.0)))
            .unwrap();
        let image = Paint::Image {
            image: ImageRef::new(0),
            sampling: Sampling::Nearest,
            transform: TransformRef::NONE,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &image, &square())
            .unwrap();
        let paint = Paint::Pattern {
            pattern: sb.pop_pattern().unwrap(),
            transform: TransformRef::NONE,
            color: None,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    });
    assert_eq!(refused(write(&scene)), Unsupported::ImagePaint);
}

// --------------------------------------------------------- text render modes

/// One glyph in `mode`, and a clip to it when the mode clips.
fn text_in(mode: TextRenderMode, options: GlyphOptions) -> Result<String, SvgError> {
    let font = Font::from_bytes(fonts::bytes(fonts::HEBREW), 0).expect("font");
    let scene = scene(|sb| {
        sb.add_font(
            FontRef::new(0),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .unwrap();
        let (style, ink) = (StrokeStyle::new(1.5), Paint::hex(0x00ff00ff));
        sb.draw_text_run(&TextRun {
            options,
            mode,
            stroke: mode.strokes().then_some((&style, &ink)),
            ..TextRun::new(FontRef::new(0), 20.0, &red(), &[Glyph::new(10, 5.0, 30.0)])
        })
        .unwrap();
        if mode.clips() {
            sb.push_text_clip().unwrap();
            fill_square(sb, 255);
            sb.pop_layer().unwrap();
        }
    });
    let fonts = vec![font];
    write_with(&scene, &SvgOptions::new().with_fonts(&fonts))
}

#[test]
fn a_text_mode_is_a_fill_a_stroke_and_a_clip_path() {
    for mode in TextRenderMode::ALL {
        let svg = text_in(mode, GlyphOptions::default()).unwrap();
        let has = |part: &str| svg.contains(part);
        assert_eq!(has("fill=\"#ff0000\""), mode.fills(), "{mode:?}: {svg}");
        assert_eq!(
            has("fill=\"none\" stroke=\"#00ff00\" stroke-width=\"1.5\""),
            mode.strokes(),
            "{mode:?}: {svg}"
        );
        assert_eq!(has("<clipPath "), mode.clips(), "{mode:?}: {svg}");
        assert_eq!(has("<g clip-path=\"url(#c0)\">"), mode.clips(), "{svg}");
    }
}

#[test]
fn a_clip_to_bold_text_is_refused() {
    let bold = GlyphOptions {
        synthetic_bold: GlyphOptions::SYNTHETIC_BOLD,
        ..GlyphOptions::default()
    };
    let result = text_in(TextRenderMode::Clip, bold);
    assert_eq!(refused(result), Unsupported::BoldTextClip);
    // The bold is the fill's; the stroke keeps the outline.
    let svg = text_in(TextRenderMode::FillStroke, bold).unwrap();
    assert_eq!(svg.matches("<path ").count(), 2, "{svg}");
}
