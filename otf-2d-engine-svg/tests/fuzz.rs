//! The writer's fuzz target: random scenes, written.
//!
//! Proptest rather than `cargo-fuzz`, as for the scene builder
//! (`otf-2d-engine-scene/tests/builder_fuzz.rs`): the input is a sequence
//! of typed builder calls, and coverage-guided fuzzing would need nightly.
//! Values are hostile on purpose — NaN and huge transforms, stops out of
//! range, focal points anywhere, any Unicode in tags, image bytes that are
//! not images, glyph IDs past the font's end, variation values for axes
//! the font lacks.
//!
//! The property: writing never panics; it returns an error or a document,
//! and a document is well-formed XML, the same bytes when written again,
//! and links only to its own IDs and to `data:` images.

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_geom::{
    Affine, CornerRadii, Path, PathBuilder, Point, Rect, RectRadii, Size, Vec2,
};
use otf_2d_engine_scene::{
    BoxShadow, Cap, ColorStop, ContentTag, Dash, DropShadow, Extend, FillRule, FontIdentity,
    FontRef, Glyph, GlyphOptions, ImageRef, Join, LayerOptions, MaskKind, Paint, Sampling, Scene,
    SceneBuilder, SceneUnit, StrokeStyle, TextRenderMode, TextRun, Tiling, TransformRef,
};
use otf_2d_engine_svg::otf_fonts_core::Font;
use otf_2d_engine_svg::{EncodedImage, SvgOptions, render_svg};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::reach::Reach;
use proptest::prelude::*;

/// Drop shadows as offset, deviation and colour (D-110).
type Shadows = Vec<(f64, f64, f64, [u8; 4])>;

fn build_shadows(shadows: &Shadows) -> Vec<DropShadow> {
    shadows
        .iter()
        .map(|&(x, y, sigma, [r, g, b, a])| DropShadow {
            offset: Vec2::new(x, y),
            sigma,
            ..DropShadow::new(Color::from_srgb8(r, g, b, a))
        })
        .collect()
}

#[derive(Debug, Clone)]
enum Op {
    Fill {
        even_odd: bool,
        transform: [f64; 6],
        paint: PaintSpec,
        path: Vec<(u8, f64, f64)>,
    },
    Stroke {
        width: f32,
        join: u8,
        limit: f32,
        caps: (u8, u8),
        dash: Option<(Vec<f32>, f32)>,
        transform: [f64; 6],
        paint: PaintSpec,
        path: Vec<(u8, f64, f64)>,
    },
    Push {
        blend: BlendMode,
        /// Isolated, knockout (D-104).
        group: (bool, bool),
        shadows: Shadows,
        alpha: f32,
        clip: Option<Vec<(u8, f64, f64)>>,
        transform: [f64; 6],
    },
    Pop,
    Tag {
        role: Option<String>,
        id: Option<String>,
        alt: Option<String>,
        lang: Option<String>,
    },
    Untag,
    Image {
        image: u32,
        transform: [f64; 6],
        nearest: bool,
        alpha: f32,
    },
    /// A layer clipped to the text before it (D-106).
    TextClip,
    /// A mask for the innermost layer (D-109); the flag is its kind.
    Mask(bool),
    Glyphs {
        ids: Vec<u32>,
        size: f32,
        /// A text render mode, and its stroke's width and paint (D-106).
        mode: u32,
        stroke: (f32, PaintSpec),
        bold: f32,
        skew: f32,
        variations: Vec<f32>,
        transform: [f64; 6],
    },
    /// A box shadow (D-99): box, radii, offset, blur, spread, any of them
    /// out of range.
    Shadow {
        values: [f64; 12],
        /// How many times its width each corner is tall (D-119).
        down: f64,
        inset: bool,
        transform: [f64; 6],
        alpha: u8,
    },
}

/// A colour and a path.
type Shape = ([u8; 4], Vec<(u8, f64, f64)>);

#[derive(Debug, Clone)]
enum PaintSpec {
    /// A tiling pattern (D-105): tile size, overlap or gap, transform, an
    /// uncoloured one's colour, and shapes; `nested` fills one more with it.
    Pattern {
        size: (f64, f64),
        step: (f64, f64),
        transform: [f64; 6],
        color: Option<[u8; 4]>,
        shapes: Vec<Shape>,
        nested: bool,
    },
    Solid([u8; 4]),
    Linear {
        a: (f64, f64),
        b: (f64, f64),
        stops: Vec<(f32, [u8; 4])>,
        extend: u8,
    },
    Radial {
        c: (f64, f64),
        r: f64,
        focal: Option<(f64, f64)>,
        stops: Vec<(f32, [u8; 4])>,
        extend: u8,
    },
    /// SVG has none: always refused (D-118).
    Conic((f64, f64), f64),
}

fn number() -> impl Strategy<Value = f64> {
    prop_oneof![
        8 => -100.0..200.0f64,
        1 => Just(0.0),
        1 => prop::sample::select(vec![f64::NAN, f64::INFINITY, -1e30, 1e30, 1e-30]),
    ]
}

fn transform() -> impl Strategy<Value = [f64; 6]> {
    prop_oneof![
        4 => Just([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        3 => (0.1..4.0f64, -1.0..1.0f64, -50.0..50.0f64, -50.0..50.0f64)
            .prop_map(|(s, r, x, y)| [s * r.cos(), s * r.sin(), -s * r.sin(), s * r.cos(), x, y]),
        1 => prop::array::uniform6(number()),
    ]
}

fn path() -> impl Strategy<Value = Vec<(u8, f64, f64)>> {
    prop::collection::vec((0u8..5, number(), number()), 0..12)
}

/// Mostly in range and in order, as a caller writes them; now and then
/// out of range, out of order or empty.
fn stops() -> impl Strategy<Value = Vec<(f32, [u8; 4])>> {
    let offset = prop_oneof![9 => 0.0f32..=1.0, 1 => -0.5f32..1.5];
    (
        prop::collection::vec((offset, any::<[u8; 4]>()), 0..5),
        prop::bool::weighted(0.9),
    )
        .prop_map(|(mut stops, sorted)| {
            if sorted {
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            stops
        })
}

/// Boxed, so the nested strategy stays off a debug build's stack.
fn pattern() -> BoxedStrategy<PaintSpec> {
    let shape = prop::collection::vec((0u8..5, -4.0..34.0f64, -4.0..34.0f64), 2..7);
    (
        (1.0..30.0f64, 1.0..30.0f64),
        (0.3..1.7f64, 0.3..1.7f64),
        transform(),
        prop::option::of(any::<[u8; 4]>()),
        prop::collection::vec((any::<[u8; 4]>(), shape), 0..3),
        any::<bool>(),
    )
        .prop_map(
            |(size, step, transform, color, shapes, nested)| PaintSpec::Pattern {
                size,
                step,
                transform,
                color,
                shapes,
                nested,
            },
        )
        .boxed()
}

/// Boxed, as `shadow` is.
fn paint() -> BoxedStrategy<PaintSpec> {
    prop_oneof![
        1 => pattern(),
        1 => ((number(), number()), number()).prop_map(|(c, a)| PaintSpec::Conic(c, a)),
        3 => any::<[u8; 4]>().prop_map(PaintSpec::Solid),
        1 => ((number(), number()), (number(), number()), stops(), 0u8..3)
            .prop_map(|(a, b, stops, extend)| PaintSpec::Linear { a, b, stops, extend }),
        1 => ((number(), number()), number(), prop::option::of((number(), number())), stops(), 0u8..3)
            .prop_map(|(c, r, focal, stops, extend)| PaintSpec::Radial { c, r, focal, stops, extend }),
    ]
    .boxed()
}

fn text() -> impl Strategy<Value = Option<String>> {
    prop::option::of(prop_oneof![
        4 => "[a-z][a-z0-9-]{0,6}",
        1 => any::<String>(),
        1 => Just("<script>alert(\"x\")</script> & 'y'".to_owned()),
    ])
}

/// Boxed: in a debug build the nested strategy would otherwise sit whole on
/// the test thread's stack, and twelve values tip it over.
fn shadow() -> BoxedStrategy<Op> {
    (
        prop::collection::vec(prop_oneof![12 => -40.0f64..240.0, 1 => any::<f64>()], 12),
        prop_oneof![Just(1.0), 0.0..3.0f64],
        any::<bool>(),
        transform(),
        any::<u8>(),
    )
        .prop_map(|(values, down, inset, transform, alpha)| Op::Shadow {
            values: values.try_into().expect("twelve"),
            down,
            inset,
            transform,
            alpha,
        })
        .boxed()
}

/// Any blend mode, source-over half the time (D-103).
fn blend() -> impl Strategy<Value = BlendMode> {
    prop_oneof![
        Just(BlendMode::SrcOver),
        (0..BlendMode::ALL.len()).prop_map(|i| BlendMode::ALL[i]),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (any::<bool>(), transform(), paint(), path())
            .prop_map(|(even_odd, transform, paint, path)| Op::Fill { even_odd, transform, paint, path }),
        3 => (
            -1.0f32..8.0, 0u8..3, -1.0f32..10.0,
            prop_oneof![4 => (0u8..3).prop_map(|c| (c, c)), 1 => (0u8..3, 0u8..3)],
            prop::option::of((prop::collection::vec(-1.0f32..10.0, 0..5), -5.0f32..5.0)),
            transform(), paint(), path(),
        )
            .prop_map(|(width, join, limit, caps, dash, transform, paint, path)| Op::Stroke {
                width, join, limit, caps, dash, transform, paint, path,
            }),
        2 => (blend(), (any::<(bool, bool)>(), prop_oneof![2 => Just(Vec::new()), 1 => prop::collection::vec((number(), number(), prop_oneof![4 => 0.0f64..30.0, 1 => number()], any::<[u8; 4]>()), 1..3)]), -0.5f32..1.5, prop::option::of(path()), transform())
            .prop_map(|(blend, (group, shadows), alpha, clip, transform)| Op::Push { blend, group, shadows, alpha, clip, transform }),
        2 => Just(Op::Pop),
        1 => (text(), text(), text(), text())
            .prop_map(|(role, id, alt, lang)| Op::Tag { role, id, alt, lang }),
        1 => Just(Op::Untag),
        1 => (0u32..4, transform(), any::<bool>(), -0.5f32..1.5)
            .prop_map(|(image, transform, nearest, alpha)| Op::Image { image, transform, nearest, alpha }),
        1 => (
            prop::collection::vec(0u32..400, 0..6), 0.5f32..80.0, -0.2f32..1.5, -1.0f32..1.0,
            prop::collection::vec(-1000.0f32..1000.0, 0..3), transform(),
            0u32..8, (-1.0f32..5.0, paint()),
        )
            .prop_map(|(ids, size, bold, skew, variations, transform, mode, stroke)| Op::Glyphs {
                ids, size, bold: if mode > 3 { 0.0 } else { bold }, skew, variations, transform, mode, stroke,
            }),
        1 => Just(Op::TextClip),
        1 => any::<bool>().prop_map(Op::Mask),
        2 => shadow(),
    ]
}

fn build_path(spec: &[(u8, f64, f64)]) -> Path {
    let mut b = PathBuilder::new();
    let mut started = false;
    for &(verb, x, y) in spec {
        let p = Point::new(x, y);
        match (verb, started) {
            (0, _) | (_, false) => {
                b.move_to(p);
                started = true;
            }
            (1, _) => {
                b.line_to(p);
            }
            (2, _) => {
                b.quad_to(Point::new(y, x), p);
            }
            (3, _) => {
                b.curve_to(Point::new(x, x), Point::new(y, y), p);
            }
            _ => {
                b.close();
            }
        }
    }
    b.build()
}

fn rgba(c: [u8; 4]) -> Color {
    Color::from_srgb8(c[0], c[1], c[2], c[3])
}

fn extend(e: u8) -> Extend {
    [Extend::Pad, Extend::Repeat, Extend::Reflect][e as usize % 3]
}

fn make_pattern(sb: &mut SceneBuilder<'_>, spec: &PaintSpec) -> Option<Paint> {
    let PaintSpec::Pattern {
        size,
        step,
        transform,
        color,
        shapes,
        nested,
    } = spec
    else {
        return None;
    };
    // Whole steps now and then, where cells map to pixels one to one.
    let along = |size: f64, step: f64| (size * step).max(0.5);
    let tiling = Tiling {
        x_step: along(size.0, step.0),
        y_step: along(size.1, step.1).ceil(),
        uncolored: color.is_some(),
        ..Tiling::new(Rect::new(1.5, -2.0, 1.5 + size.0, -2.0 + size.1))
    };
    sb.push_pattern(&tiling).ok()?;
    for (shade, shape) in shapes {
        let paint = Paint::Solid(rgba(*shade).into());
        let _ = sb.fill(
            FillRule::EvenOdd,
            Affine::IDENTITY,
            &paint,
            &build_path(shape),
        );
    }
    let inner = Paint::Pattern {
        pattern: sb.pop_pattern().ok()?,
        transform: sb.intern_transform(Affine::new(*transform)).ok()?,
        color: color.map(|c| rgba(c).into()),
    };
    if !nested {
        return Some(inner);
    }
    sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 23.0, 17.5)))
        .ok()?;
    let disc = PathBuilder::new()
        .circle(Point::new(11.0, 9.0), 8.0)
        .build();
    let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &inner, &disc);
    Some(Paint::Pattern {
        pattern: sb.pop_pattern().ok()?,
        transform: TransformRef::NONE,
        color: None,
    })
}

fn make_paint(sb: &mut SceneBuilder<'_>, spec: &PaintSpec) -> Option<Paint> {
    if matches!(spec, PaintSpec::Pattern { .. }) {
        return make_pattern(sb, spec);
    }
    let mut intern = |stops: &[(f32, [u8; 4])]| {
        let stops: Vec<ColorStop> = stops
            .iter()
            .map(|&(o, c)| ColorStop::new(o, rgba(c)))
            .collect();
        sb.intern_stops(&stops).ok()
    };
    Some(match spec {
        PaintSpec::Pattern { .. } => return None,
        PaintSpec::Solid(c) => Paint::Solid(rgba(*c).into()),
        PaintSpec::Linear {
            a,
            b,
            stops,
            extend: e,
        } => Paint::LinearGradient {
            start: Point::new(a.0, a.1),
            end: Point::new(b.0, b.1),
            stops: intern(stops)?,
            extend: extend(*e),
        },
        PaintSpec::Radial {
            c,
            r,
            focal,
            stops,
            extend: e,
        } => Paint::RadialGradient {
            center: Point::new(c.0, c.1),
            radius: *r,
            focal: focal.map(|f| Point::new(f.0, f.1)),
            stops: intern(stops)?,
            extend: extend(*e),
        },
        PaintSpec::Conic(c, start_angle) => Paint::ConicGradient {
            center: Point::new(c.0, c.1),
            start_angle: *start_angle,
            turns: (0.0, 1.0),
            stops: intern(&[(0.0, [9, 8, 7, 255]), (1.0, [90, 80, 70, 255])])?,
            extend: Extend::Pad,
        },
    })
}

fn cap(c: u8) -> Cap {
    [Cap::Butt, Cap::Round, Cap::Square][c as usize % 3]
}

/// Builds what the builder accepts of `ops`; whatever it refuses is
/// skipped, as a caller would see the error and move on.
fn scene(ops: &[Op]) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        let font = &fonts()[0];
        sb.add_font(
            FontRef::new(0),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .expect("a font");
        let (mut layers, mut tags) = (0, 0);
        for op in ops {
            match op {
                Op::Fill {
                    even_odd,
                    transform,
                    paint,
                    path,
                } => {
                    if let Some(paint) = make_paint(&mut sb, paint) {
                        let rule = if *even_odd {
                            FillRule::EvenOdd
                        } else {
                            FillRule::NonZero
                        };
                        let _ = sb.fill(rule, Affine::new(*transform), &paint, &build_path(path));
                    }
                }
                Op::Stroke {
                    width,
                    join,
                    limit,
                    caps,
                    dash,
                    transform,
                    paint,
                    path,
                } => {
                    if let Some(paint) = make_paint(&mut sb, paint) {
                        let style = StrokeStyle {
                            width: *width,
                            join: match join {
                                0 => Join::Miter { limit: *limit },
                                1 => Join::Round,
                                _ => Join::Bevel,
                            },
                            start_cap: cap(caps.0),
                            end_cap: cap(caps.1),
                            dash: dash.as_ref().map(|(p, o)| Dash::new(p, *o)),
                        };
                        let _ =
                            sb.stroke(&style, Affine::new(*transform), &paint, &build_path(path));
                    }
                }
                Op::Push {
                    blend,
                    group,
                    shadows,
                    alpha,
                    clip,
                    transform,
                } => {
                    let clip = clip.as_ref().map(|c| build_path(c));
                    if sb
                        .push_layer_with_shadows(
                            &LayerOptions {
                                blend: *blend,
                                alpha: *alpha,
                                isolated: group.0,
                                knockout: group.1,
                            },
                            &build_shadows(shadows),
                            Affine::new(*transform),
                            clip.as_ref(),
                        )
                        .is_ok()
                    {
                        layers += 1;
                    }
                }
                Op::Mask(light) => {
                    let kind = if *light {
                        MaskKind::Luminosity
                    } else {
                        MaskKind::Alpha
                    };
                    if sb.push_mask(kind).is_ok() {
                        layers += 1;
                    }
                }
                Op::TextClip => {
                    if sb.push_text_clip().is_ok() {
                        layers += 1;
                    }
                }
                Op::Pop => {
                    if layers > 0 && sb.pop_layer().is_ok() {
                        layers -= 1;
                    }
                }
                Op::Tag {
                    role,
                    id,
                    alt,
                    lang,
                } => {
                    let tag = ContentTag {
                        role: role.as_deref(),
                        id: id.as_deref(),
                        alt: alt.as_deref(),
                        lang: lang.as_deref(),
                    };
                    if sb.push_tag(&tag).is_ok() {
                        tags += 1;
                    }
                }
                Op::Untag => {
                    if tags > 0 && sb.pop_tag().is_ok() {
                        tags -= 1;
                    }
                }
                Op::Image {
                    image,
                    transform,
                    nearest,
                    alpha,
                } => {
                    let sampling = if *nearest {
                        Sampling::Nearest
                    } else {
                        Sampling::Bilinear
                    };
                    let _ = sb.draw_image(
                        ImageRef::new(*image),
                        Affine::new(*transform),
                        sampling,
                        *alpha,
                    );
                }
                Op::Glyphs {
                    ids,
                    size,
                    bold,
                    skew,
                    variations,
                    transform,
                    mode,
                    stroke,
                } => {
                    let glyphs: Vec<Glyph> = ids
                        .iter()
                        .enumerate()
                        .map(|(i, &id)| Glyph {
                            id,
                            x: i as f32 * 10.0,
                            y: 30.0,
                        })
                        .collect();
                    let options = GlyphOptions {
                        synthetic_bold: *bold,
                        synthetic_skew: *skew,
                        ..GlyphOptions::default()
                    };
                    let options = match sb.intern_variations(variations) {
                        Ok(v) if !variations.is_empty() => GlyphOptions {
                            variations: v,
                            ..options
                        },
                        _ => options,
                    };
                    let paint = Paint::Solid(Color::from_srgb8(0, 0, 0, 255).into());
                    let mode = TextRenderMode::from_u32(*mode).expect("a mode");
                    let style = StrokeStyle::new(stroke.0);
                    let Some(ink) = make_paint(&mut sb, &stroke.1) else {
                        continue;
                    };
                    let _ = sb.draw_text_run(&TextRun {
                        transform: Affine::new(*transform),
                        options,
                        mode,
                        stroke: mode.strokes().then_some((&style, &ink)),
                        ..TextRun::new(FontRef::new(0), *size, &paint, &glyphs)
                    });
                }
                Op::Shadow {
                    values,
                    down,
                    inset,
                    transform,
                    alpha,
                } => {
                    let [x0, y0, w, h, tl, tr, br, bl, dx, dy, blur, spread] = *values;
                    let shadow = BoxShadow {
                        offset: Vec2::new(dx / 4.0, dy / 4.0),
                        // Radii and blur mostly small, sometimes negative.
                        blur: blur / 4.0,
                        spread: spread / 8.0,
                        inset: *inset,
                        ..BoxShadow::new(
                            Rect::new(x0, y0, x0 + w, y0 + h),
                            CornerRadii::from(RectRadii::new(
                                tl / 4.0,
                                tr / 4.0,
                                br / 4.0,
                                bl / 4.0,
                            ))
                            .map(|r| Vec2::new(r.x, r.y * down)),
                        )
                    };
                    let color = Color::from_srgb8(0, 0, 0, *alpha);
                    let _ = sb.box_shadow(&shadow, Affine::new(*transform), color.into());
                }
            }
        }
        while tags > 0 && sb.pop_tag().is_ok() {
            tags -= 1;
        }
        while layers > 0 && sb.pop_layer().is_ok() {
            layers -= 1;
        }
        let _ = sb.finish();
    }
    scene
}

fn fonts() -> &'static Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).unwrap()])
}

/// The links a document may hold: its own IDs, and `data:` images.
fn check(svg: &str) {
    let doc = roxmltree::Document::parse(svg).unwrap_or_else(|e| panic!("not well-formed: {e}"));
    let ids: std::collections::HashSet<&str> = doc
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    for node in doc.descendants().filter(|n| n.is_element()) {
        assert_ne!(node.tag_name().name(), "script");
        assert_ne!(node.tag_name().name(), "foreignObject");
        for attribute in node.attributes() {
            assert!(!attribute.name().starts_with("on"), "event attribute");
            let value = attribute.value();
            if attribute.name() == "href" {
                assert!(
                    value.starts_with("data:image/png;base64,")
                        || value.starts_with("data:image/jpeg;base64,")
                        || value.strip_prefix('#').is_some_and(|id| ids.contains(id)),
                    "link {value:?}"
                );
            }
            if let Some(at) = value.find("url(#") {
                let id = value[at + 5..].trim_end_matches(')');
                assert!(ids.contains(id), "reference to a missing {id:?}");
            }
        }
    }
}

#[test]
fn any_scene_is_written_or_refused_never_half_written() {
    let reach = Reach::new("any_scene_is_written_or_refused_never_half_written");
    proptest!(ProptestConfig::with_cases(512), |(
        ops in prop::collection::vec(op(), 0..14),
        width in prop_oneof![20 => 1.0..500.0f64, 1 => Just(f64::NAN), 1 => Just(0.0)],
        prefix in prop_oneof![12 => Just(""), 4 => Just("p-"), 2 => Just("_x"), 1 => Just("bad prefix")],
        omit in any::<bool>(),
        image_bytes in prop::collection::vec(any::<u8>(), 0..40),
    )| {
        let scene = scene(&ops);
        let png: Vec<u8> = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x02\x08\x06\0\0\0".to_vec();
        let jpeg = [0xFF, 0xD8, 0xFF, 0xDB];
        let files = vec![
            EncodedImage::new(&png, 2, 2),
            EncodedImage::new(&jpeg, 5, 7),
            EncodedImage::new(&image_bytes, 3, 3),
        ];
        let mut options = SvgOptions::new()
            .with_fonts(fonts())
            .with_images(&files)
            .with_id_prefix(prefix);
        if omit {
            options = options.omitting_tag_roles();
        }
        let size = Size::new(width, 64.0);
        let first = render_svg(&scene, size, &options);
        let second = render_svg(&scene, size, &options);
        prop_assert_eq!(&first, &second);
        // Reached: the scene was written, with something in it.
        reach.input(first.as_ref().is_ok_and(|svg| {
            ["<path ", "<image "].iter().any(|shape| svg.contains(shape))
        }));
        if let Ok(svg) = first {
            check(&svg);
        }
    });
    reach.check();
}
