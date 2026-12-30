//! Text boxes (DA.4): goldens for wrapping, max lines with an ellipsis,
//! alignment, right to left, Tamil and fallback inside one box; a text box
//! drawn as the same scene built by hand from one `layout_spans` call;
//! `measure_text`; the source text a vector writer gets; and invalid boxes
//! as build errors, never panics (TF.1, Doc 05 §7).

use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderError, RenderParams};
use otf_2d_engine_draw::{
    Affine, Align, BuildError, Collection, Color, Direction, Drawing, DropShadow, FaceId, Family,
    Fill, FontSpec, FontStyle, Generic, Limits, OverflowWrap, Point, Problem, Radius, Resources,
    Shadow, Step, Stop, Stroke, Style, Tag, TextBox, TextRenderMode, TextSpan, VAlign, WhiteSpace,
    WordBreak, build, check, measure_text,
};
use otf_2d_engine_scene::{
    DrawItem, EncodeError, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, ResolveParams,
    Resolver, Scene, SceneBuilder, SourceText,
};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::reach::Reach;
use otf_fonts_layout::{LayoutOptions, Span, layout_spans};
use otf_fonts_shape::Shaper;
use proptest::prelude::*;

/// Latin words the test subset of Noto Sans covers.
const LATIN: &str =
    "Hamburg is a fine stone fountain to rest at in summer as rivers run over a green forest";
/// Hebrew: "Hello world, peace upon you".
const HEBREW: &str = "שלום עולם שלום עליכם";
/// Tamil: "Tamil letters are beautiful; Tamil is an ancient language".
const TAMIL: &str = "தமிழ் எழுத்துகள் அழகானவை தமிழ் ஒரு தொன்மையான மொழி";

fn collection() -> &'static Collection {
    static FONTS: std::sync::OnceLock<Collection> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let mut collection = Collection::new();
        for name in [fonts::TRUETYPE_VARIABLE, fonts::HEBREW, fonts::TAMIL] {
            collection.add(Font::from_bytes(fonts::bytes(name), 0).expect("font"));
        }
        collection.set_generic(Generic::SansSerif, &["Noto Sans"]);
        collection
    })
}

/// Which face `font` is, as a scene records it (D-97).
fn identity(font: &Font) -> FontIdentity {
    FontIdentity::new(font.fingerprint(), font.index())
}

fn resources() -> Resources<'static> {
    Resources::fonts(collection())
}

fn ink() -> Color {
    Color::from_srgb8(15, 23, 42, 255)
}

fn accent() -> Color {
    Color::from_srgb8(43, 127, 255, 255)
}

fn paper() -> Color {
    Color::from_srgb8(241, 245, 249, 255)
}

fn sans(size: f32) -> FontSpec {
    FontSpec::new("Noto Sans", size)
}

fn boxed(text: &str, x: f32, y: f32, width: f32, size: f32) -> TextBox {
    TextBox {
        width: Some(width),
        ..TextBox::new(text, x, y, sans(size), ink())
    }
}

fn built(drawing: &Drawing) -> Result<Scene, BuildError> {
    let mut scene = Scene::new();
    build(drawing, &mut scene, &resources(), &Limits::default())?;
    Ok(scene)
}

/// Resolves everything, for reading the scene back.
fn everything() -> ResolveParams {
    ResolveParams::new(otf_2d_engine_geom::Rect::new(0.0, 0.0, 1e4, 1e4)).without_culling()
}

#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;

fn render(scene: &Scene, width: u32, height: u32) -> Vec<u8> {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    // The collection the drawing was built with, itself.
    params.fonts = Some(collection());
    let stats = CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    assert_eq!(stats.glyphs_skipped, 0, "a glyph was skipped");
    pixmap.into_data()
}

fn golden(width: u32, height: u32, steps: Vec<Step>) -> Result<Image, String> {
    let mut drawing = Drawing::new(width as f32, height as f32);
    drawing.background = Some(Color::WHITE.into());
    drawing.steps = steps;
    let scene = built(&drawing).map_err(|e| e.to_string())?;
    let mut params = RenderParams::new(width, height);
    params.fonts = Some(collection());
    tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul)?;
    Image::from_rgba8(width, height, render(&scene, width, height)).map_err(|e| e.to_string())
}

// ------------------------------------------------------------ goldens

fn text_wrapping(_: bool) -> Result<Image, String> {
    // The same paragraph at two widths, with its box shown.
    golden(
        360,
        150,
        vec![
            Step::Text(TextBox {
                background: Some(paper().into()),
                padding: 6.0,
                ..boxed(LATIN, 8.0, 8.0, 150.0, 14.0)
            }),
            Step::Text(TextBox {
                background: Some(paper().into()),
                padding: 6.0,
                line_height: Some(1.6),
                ..boxed(LATIN, 168.0, 8.0, 184.0, 14.0)
            }),
        ],
    )
}

fn text_max_lines_ellipsis(_: bool) -> Result<Image, String> {
    // Two lines with an ellipsis, two without, and a one-line label.
    golden(
        360,
        120,
        vec![
            Step::Text(TextBox {
                max_lines: Some(2),
                ellipsis: true,
                ..boxed(LATIN, 8.0, 8.0, 160.0, 14.0)
            }),
            Step::Text(TextBox {
                max_lines: Some(2),
                ..boxed(LATIN, 184.0, 8.0, 160.0, 14.0)
            }),
            Step::Text(TextBox {
                max_lines: Some(1),
                ellipsis: true,
                background: Some(paper().into()),
                padding: 4.0,
                ..boxed(LATIN, 8.0, 80.0, 220.0, 16.0)
            }),
        ],
    )
}

fn text_alignment(_: bool) -> Result<Image, String> {
    // Start, centre, end and justified across; then top, middle and bottom
    // down boxes of a fixed height.
    let text = "Hamburg is a fine stone fountain to rest at";
    let mut steps = Vec::new();
    for (index, align) in [Align::Start, Align::Center, Align::End, Align::Justify]
        .into_iter()
        .enumerate()
    {
        steps.push(Step::Text(TextBox {
            align,
            background: Some(paper().into()),
            padding: 4.0,
            ..boxed(text, 8.0 + index as f32 * 98.0, 8.0, 92.0, 12.0)
        }));
    }
    for (index, valign) in [VAlign::Top, VAlign::Middle, VAlign::Bottom]
        .into_iter()
        .enumerate()
    {
        steps.push(Step::Text(TextBox {
            height: Some(56.0),
            valign,
            align: Align::Center,
            background: Some(paper().into()),
            padding: 4.0,
            ..boxed("Hamburg", 8.0 + index as f32 * 130.0, 96.0, 120.0, 14.0)
        }));
    }
    golden(400, 160, steps)
}

fn text_rtl(_: bool) -> Result<Image, String> {
    // Hebrew wraps right to left and starts at the right edge; forced left
    // to right, the same text starts at the left; mixed with Latin, each
    // run keeps its own direction.
    let hebrew = || FontSpec {
        families: vec![Family::Named("Noto Sans Hebrew".into())],
        ..sans(18.0)
    };
    golden(
        360,
        160,
        vec![
            Step::Text(TextBox {
                background: Some(paper().into()),
                padding: 4.0,
                width: Some(160.0),
                ..TextBox::new(HEBREW, 8.0, 8.0, hebrew(), ink())
            }),
            Step::Text(TextBox {
                direction: Direction::Ltr,
                background: Some(paper().into()),
                padding: 4.0,
                width: Some(160.0),
                ..TextBox::new(HEBREW, 184.0, 8.0, hebrew(), ink())
            }),
            Step::Text(TextBox {
                direction: Direction::Rtl,
                background: Some(paper().into()),
                padding: 4.0,
                width: Some(344.0),
                ..TextBox::new(
                    "שלום Hamburg עולם",
                    8.0,
                    100.0,
                    FontSpec {
                        families: vec![
                            Family::Named("Noto Sans Hebrew".into()),
                            Family::Named("Noto Sans".into()),
                        ],
                        ..sans(18.0)
                    },
                    accent(),
                )
            }),
        ],
    )
}

fn text_tamil(_: bool) -> Result<Image, String> {
    // Tamil: vowel signs before and after their consonant, and stacked
    // marks, wrapped across lines and centred.
    golden(
        320,
        150,
        vec![Step::Text(TextBox {
            align: Align::Center,
            background: Some(paper().into()),
            padding: 6.0,
            width: Some(304.0),
            ..TextBox::new(
                TAMIL,
                8.0,
                8.0,
                FontSpec {
                    families: vec![Family::Named("Noto Sans Tamil".into())],
                    ..sans(20.0)
                },
                ink(),
            )
        })],
    )
}

fn text_fallback(_: bool) -> Result<Image, String> {
    // One box naming only Noto Sans (through `sans-serif`): the Tamil and
    // Hebrew come from the faces of the collection that cover them, and the
    // ellipsis from the one face that has it.
    golden(
        360,
        110,
        vec![
            Step::Text(TextBox {
                background: Some(paper().into()),
                padding: 6.0,
                width: Some(344.0),
                ..TextBox::new(
                    "Hamburg தமிழ் is fine שלום at summer",
                    8.0,
                    8.0,
                    FontSpec::generic(Generic::SansSerif, 18.0),
                    ink(),
                )
            }),
            Step::Text(TextBox {
                max_lines: Some(1),
                ellipsis: true,
                width: Some(200.0),
                ..TextBox::new(LATIN, 8.0, 70.0, sans(16.0), accent())
            }),
        ],
    )
}

fn text_style(_: bool) -> Result<Image, String> {
    // Bold from the variable font's `wght` axis; italic synthesised on an
    // upright face; outlined text; a gradient fill; a faded, rotated box.
    let stops = vec![
        Stop::new(0.0, accent()),
        Stop::new(1.0, Color::from_srgb8(220, 38, 38, 255)),
    ];
    golden(
        360,
        170,
        vec![
            // Bold from the variable font's `wght` axis, beside the same
            // word at its default weight.
            Step::Text(TextBox::new("Hamburg", 8.0, 8.0, sans(20.0), ink())),
            Step::Text(TextBox::new(
                "Hamburg",
                108.0,
                8.0,
                FontSpec {
                    weight: 700.0,
                    ..sans(20.0)
                },
                ink(),
            )),
            // A static face asked for bold is emboldened, and an upright one
            // asked for italic is slanted.
            Step::Text(TextBox::new(
                "שלום",
                216.0,
                8.0,
                FontSpec {
                    weight: 700.0,
                    families: vec![Family::Named("Noto Sans Hebrew".into())],
                    ..sans(20.0)
                },
                ink(),
            )),
            Step::Text(TextBox::new(
                "Hamburg",
                268.0,
                8.0,
                FontSpec {
                    style: FontStyle::Italic,
                    ..sans(20.0)
                },
                ink(),
            )),
            Step::Text(TextBox {
                style: Style::stroke(Stroke::new(ink(), 1.0)),
                ..TextBox::new("Outlined", 8.0, 50.0, sans(34.0), ink())
            }),
            Step::Text(TextBox {
                style: Style::fill(Fill::Linear {
                    from: Point::new(184.0, 0.0),
                    to: Point::new(344.0, 0.0),
                    stops,
                    extend: otf_2d_engine_draw::Extend::Pad,
                }),
                ..TextBox::new("Gradient", 184.0, 50.0, sans(34.0), ink())
            }),
            Step::Text(TextBox {
                background: Some(accent().into()),
                padding: 6.0,
                style: Style {
                    opacity: 0.6,
                    transform: Affine::rotate_about(-0.15, Point::new(180.0, 130.0)),
                    ..Style::fill(Color::WHITE)
                },
                ..TextBox::new("Faded and turned", 100.0, 112.0, sans(20.0), ink())
            }),
        ],
    )
}

/// Three rows of text: stroked, filled and stroked, and clipping the steps
/// after it to a group's end; and stripes the clip does not reach.
fn text_modes(_: bool) -> Result<Image, String> {
    let in_mode = |y: f32, mode: TextRenderMode| TextBox {
        mode: Some(mode),
        style: Style {
            stroke: Some(Stroke::new(accent(), 1.0)),
            ..Style::fill(ink())
        },
        ..TextBox::new("Hamburg", 6.0, y, sans(36.0), ink())
    };
    let stripes = |x: f32, y: f32| {
        (0..12).map(move |i| Step::Rect {
            x,
            y: y + 4.0 * i as f32,
            width: 100.0,
            height: 2.0,
            radius: Radius::None,
            style: Style::fill(accent()),
        })
    };
    let mut clipped = in_mode(90.0, TextRenderMode::FillClip);
    clipped.style.opacity = 0.3;
    let mut inside = vec![Step::Text(clipped)];
    inside.extend(stripes(0.0, 90.0));
    let mut steps = vec![
        Step::Text(in_mode(2.0, TextRenderMode::Stroke)),
        Step::Text(in_mode(46.0, TextRenderMode::FillStroke)),
        Step::Group {
            isolated: false,
            knockout: false,
            shadows: Vec::new(),
            steps: inside,
            transform: Affine::IDENTITY,
            opacity: 1.0,
            blend: Default::default(),
            clip: None,
            tag: None,
        },
    ];
    steps.extend(stripes(170.0, 90.0));
    golden(180, 140, steps)
}

#[test]
fn text_golden_corpus() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("text_wrapping", text_wrapping));
    suite.register(GoldenCase::new(
        "text_max_lines_ellipsis",
        text_max_lines_ellipsis,
    ));
    suite.register(GoldenCase::new("text_alignment", text_alignment));
    suite.register(GoldenCase::new("text_rtl", text_rtl));
    suite.register(GoldenCase::new("text_tamil", text_tamil));
    suite.register(GoldenCase::new("text_fallback", text_fallback));
    suite.register(GoldenCase::new("text_style", text_style));
    suite.register(GoldenCase::new("text_modes", text_modes));
    suite.run_or_panic();
}

// ------------------------------------------------------------ one layout path

/// A text box is one `layout_spans` call with one span: built by hand from
/// that call, the scene renders byte-identical.
#[test]
fn a_text_box_is_the_scene_one_layout_spans_call_makes() {
    let (x, y, width, size) = (10.0f32, 12.0f32, 150.0f32, 14.0f32);
    let mut drawing = Drawing::new(180.0, 90.0);
    drawing
        .steps
        .push(Step::Text(boxed(LATIN, x, y, width, size)));
    let ours = built(&drawing).expect("builds");

    let font = collection().font(FaceId(0)).expect("loaded");
    let stack = [Shaper::new(&font, &Default::default()).expect("shaper")];
    let style = otf_fonts_layout::Style::new(&stack, size);
    let layout = layout_spans(
        LATIN,
        &style,
        &[Span::text(0..LATIN.len(), style)],
        &[],
        &LayoutOptions::new(size).width(width),
    )
    .expect("layout");
    let mut hand = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut hand);
        // As `build` declares it (D-100).
        sb.set_blend_space(otf_2d_engine_scene::BlendSpace::Srgb)
            .unwrap();
        sb.add_font(FontRef::new(0), identity(&font)).expect("font");
        let variations = sb.intern_variations(&[400.0, 100.0]).expect("intern");
        for run in layout.lines.iter().flat_map(|line| &line.runs) {
            let glyphs: Vec<Glyph> = run
                .glyphs
                .iter()
                .map(|g| Glyph::new(g.id.0, x + g.x, y + g.y))
                .collect();
            let clusters: Vec<u32> = run.glyphs.iter().map(|g| g.cluster).collect();
            sb.draw_glyphs(
                FontRef::new(0),
                size,
                Affine::IDENTITY,
                &Paint::Solid(ink().into()),
                &glyphs,
                GlyphOptions {
                    variations,
                    ..GlyphOptions::default()
                },
                Some(SourceText::with_clusters(LATIN, &clusters)),
            )
            .expect("draw");
        }
        sb.finish().expect("finish");
    }
    assert_eq!(render(&ours, 180, 90), render(&hand, 180, 90));
    assert!(layout.lines.len() > 1, "the paragraph wraps");
}

/// Every glyph run carries its text and one cluster per glyph, inside the
/// text, so a PDF or SVG writer can make it searchable; right-to-left runs
/// list their clusters backwards, as the shaper emits them.
#[test]
fn glyph_runs_carry_their_source_text() {
    let mut drawing = Drawing::new(400.0, 100.0);
    let text = "Hamburg שלום עולם";
    drawing.steps.push(Step::Text(TextBox::new(
        text,
        0.0,
        0.0,
        FontSpec {
            families: vec![
                Family::Named("Noto Sans".into()),
                Family::Named("Noto Sans Hebrew".into()),
            ],
            ..sans(16.0)
        },
        ink(),
    )));
    let scene = built(&drawing).expect("builds");
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(&scene, &everything());
    let mut runs = 0;
    let mut backwards = false;
    for item in resolved.items() {
        let DrawItem::Glyphs { run, .. } = item else {
            continue;
        };
        runs += 1;
        let source = run.text().expect("source text");
        assert_eq!(source.text, text);
        assert_eq!(source.clusters.len(), run.len());
        // Kerned, perhaps, but never letter-spaced (D-121).
        assert_eq!(run.letter_spacing(), Some(0.0));
        assert!(source.clusters.iter().all(|&c| (c as usize) < text.len()));
        backwards |= source.clusters.windows(2).any(|w| w[0] > w[1]);
    }
    assert!(runs >= 2, "a Latin run and a Hebrew run");
    assert!(backwards, "the Hebrew run lists its clusters right to left");
}

/// The collection a drawing was built with is what renders and writes it:
/// the CPU renderer (every golden above) and the SVG writer take it as it
/// is, so no list of fonts is built in between.
/// A drawing records the face behind each font handle its text uses
/// (D-97), and only those: rendered or written with another collection, or
/// the right fonts in another order, it fails instead of drawing the wrong
/// glyphs.
#[test]
fn a_drawing_records_its_faces_and_refuses_other_fonts() {
    let mut drawing = Drawing::new(360.0, 40.0);
    drawing.steps.push(Step::Text(TextBox::new(
        "Hamburg שלום",
        4.0,
        4.0,
        FontSpec::generic(Generic::SansSerif, 18.0),
        ink(),
    )));
    let mut scene = Scene::with_unit(otf_2d_engine_scene::SceneUnit::Pixel);
    build(&drawing, &mut scene, &resources(), &Limits::default()).expect("builds");
    let face = |i: usize| collection().font(FaceId(i)).expect("face");
    assert_eq!(
        scene.font_identity(FontRef::new(0)),
        Some(identity(&face(0)))
    );
    assert_eq!(
        scene.font_identity(FontRef::new(1)),
        Some(identity(&face(1)))
    );
    assert_eq!(
        scene.font_identity(FontRef::new(2)),
        None,
        "Tamil is unused"
    );

    let mut swapped = Collection::new();
    for i in [1, 0, 2] {
        swapped.add(face(i));
    }
    let mut pixmap = Pixmap::new(360, 40, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(360, 40);
    params.fonts = Some(&swapped);
    assert_eq!(
        CpuRenderer::new().render(&scene, &mut pixmap.as_target(), &params),
        Err(otf_2d_engine_cpu::RenderError::FontMismatch {
            font: FontRef::new(0),
            expected: Some(identity(&face(0))),
            found: identity(&face(1)),
        })
    );
    let list = vec![face(1), face(0)];
    let svg = otf_2d_engine_svg::render_svg(
        &scene,
        otf_2d_engine_geom::Size::new(360.0, 40.0),
        &otf_2d_engine_svg::SvgOptions::new().with_fonts(&list),
    );
    assert!(
        matches!(svg, Err(otf_2d_engine_svg::SvgError::FontMismatch { .. })),
        "{svg:?}"
    );
}

/// Built into a scene that already records another face under one of its
/// handles, a drawing is refused whole: the scene is left as it was.
#[test]
fn a_drawing_is_refused_by_a_scene_with_another_face_under_its_handle() {
    let mut drawing = Drawing::new(200.0, 40.0);
    drawing.steps.push(Step::Text(TextBox::new(
        "Hamburg",
        4.0,
        4.0,
        FontSpec::generic(Generic::SansSerif, 18.0),
        ink(),
    )));
    let other = FontIdentity::new(0xdead_beef, 0);
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.add_font(FontRef::new(0), other).unwrap();
        sb.finish().unwrap();
    }
    let before = scene.to_bytes();
    let error =
        build(&drawing, &mut scene, &resources(), &Limits::default()).expect_err("another face");
    assert_eq!(
        error.problem,
        Problem::Encode(EncodeError::FontConflict {
            font: FontRef::new(0),
            recorded: other,
        })
    );
    assert_eq!(scene.to_bytes(), before, "nothing was encoded");

    // The same face already recorded is no conflict.
    let mut scene = built(&drawing).expect("builds");
    build(&drawing, &mut scene, &resources(), &Limits::default()).expect("the same face");
}

#[test]
fn the_collection_draw_built_with_writes_the_svg() {
    let mut drawing = Drawing::new(360.0, 40.0);
    drawing.steps.push(Step::Text(TextBox::new(
        "Hamburg தமிழ் שלום",
        4.0,
        4.0,
        FontSpec::generic(Generic::SansSerif, 18.0),
        ink(),
    )));
    let mut scene = Scene::with_unit(otf_2d_engine_scene::SceneUnit::Pixel);
    build(&drawing, &mut scene, &resources(), &Limits::default()).expect("builds");
    let svg = otf_2d_engine_svg::render_svg(
        &scene,
        otf_2d_engine_geom::Size::new(360.0, 40.0),
        &otf_2d_engine_svg::SvgOptions::new().with_fonts(collection()),
    )
    .expect("writes");
    // One outline path per run: Latin, Tamil and Hebrew from three faces.
    assert_eq!(svg.matches("<path d=\"M ").count(), 3, "{svg}");
}

// ------------------------------------------------------------ measuring

#[test]
fn measure_text_gives_the_box_and_its_lines() {
    let limits = Limits::default();
    let one = measure_text(
        &TextBox::new("Hamburg", 5.0, 7.0, sans(20.0), ink()),
        &resources(),
        &limits,
    )
    .expect("measures");
    assert_eq!(one.lines.len(), 1);
    assert!(!one.truncated);
    assert!(one.missing.is_empty());
    assert_eq!((one.width, one.height), (one.text_width, one.text_height));
    assert!(one.width > 50.0 && one.width < 110.0, "{}", one.width);
    let line = &one.lines[0];
    assert_eq!(line.range, 0..7);
    assert_eq!(line.x, 5.0);
    assert!(line.top >= 7.0 && line.baseline > line.top && line.baseline < 7.0 + one.height);

    // Padding grows the box; a width wraps it; max lines cut it.
    let padded = TextBox {
        padding: 10.0,
        ..TextBox::new("Hamburg", 5.0, 7.0, sans(20.0), ink())
    };
    let padded = measure_text(&padded, &resources(), &limits).expect("measures");
    assert_eq!(padded.width, one.width + 20.0);
    assert_eq!(padded.lines[0].x, 15.0);

    let wrapped = measure_text(&boxed(LATIN, 0.0, 0.0, 150.0, 14.0), &resources(), &limits)
        .expect("measures");
    assert_eq!(wrapped.width, 150.0);
    assert!(wrapped.lines.len() >= 4, "{} lines", wrapped.lines.len());
    assert!(wrapped.lines.iter().all(|l| l.width <= 150.0));
    assert!(wrapped.lines.windows(2).all(|w| w[1].top > w[0].top));

    let cut = TextBox {
        max_lines: Some(2),
        ellipsis: true,
        ..boxed(LATIN, 0.0, 0.0, 150.0, 14.0)
    };
    let cut = measure_text(&cut, &resources(), &limits).expect("measures");
    assert!(cut.truncated);
    assert_eq!(cut.lines.len(), 2);
    assert!(cut.lines[1].ellipsis && !cut.lines[0].ellipsis);
    assert!(cut.text_height < wrapped.text_height);

    // A fixed height places the text in it.
    let low = TextBox {
        height: Some(100.0),
        valign: VAlign::Bottom,
        ..TextBox::new("Hamburg", 0.0, 0.0, sans(20.0), ink())
    };
    let low = measure_text(&low, &resources(), &limits).expect("measures");
    assert_eq!(low.height, 100.0);
    assert!((low.lines[0].top + one.lines[0].height - 100.0).abs() < 0.01);
}

#[test]
fn text_no_font_covers_is_reported_as_missing() {
    let text = "Hamburg 日本"; // no face in the collection has kanji
    let metrics = measure_text(
        &TextBox::new(text, 0.0, 0.0, sans(16.0), ink()),
        &resources(),
        &Limits::default(),
    )
    .expect("measures");
    assert_eq!(metrics.missing, vec![8..text.len()]);
}

#[test]
fn an_empty_text_box_draws_only_its_background() {
    let empty = TextBox {
        background: Some(paper().into()),
        width: Some(40.0),
        height: Some(20.0),
        ..TextBox::new("", 4.0, 4.0, sans(16.0), ink())
    };
    let metrics = measure_text(&empty, &resources(), &Limits::default()).expect("measures");
    assert!(metrics.lines.is_empty() || metrics.lines.iter().all(|l| l.range.is_empty()));
    let mut drawing = Drawing::new(48.0, 28.0);
    drawing.steps.push(Step::Text(empty));
    let scene = built(&drawing).expect("builds");
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(&scene, &everything());
    let kinds: Vec<bool> = resolved
        .items()
        .map(|item| matches!(item, DrawItem::Fill { .. }))
        .collect();
    assert_eq!(kinds, vec![true]);
}

#[test]
fn a_tagged_text_box_is_one_structure_element() {
    let mut drawing = Drawing::new(200.0, 40.0);
    drawing.steps.push(Step::Text(TextBox {
        tag: Some(Tag::role("P")),
        ..TextBox::new("Hamburg", 0.0, 0.0, sans(16.0), ink())
    }));
    let scene = built(&drawing).expect("builds");
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(&scene, &everything());
    let items: Vec<_> = resolved.items().collect();
    assert!(matches!(items.first(), Some(DrawItem::BeginTag { .. })));
    assert!(matches!(items.last(), Some(DrawItem::EndTag)));
}

// ------------------------------------------------------------ refusals

fn refused(text: TextBox) -> BuildError {
    let mut drawing = Drawing::new(100.0, 100.0);
    drawing.steps.push(Step::Text(text));
    let mut scene = Scene::new();
    let error =
        build(&drawing, &mut scene, &resources(), &Limits::default()).expect_err("must not build");
    assert!(scene.is_empty(), "a refused drawing added to the scene");
    assert_eq!(
        check(&drawing, &resources(), &Limits::default()),
        Err(error.clone())
    );
    let measured = measure_text(
        match &drawing.steps[0] {
            Step::Text(text) => text,
            _ => unreachable!(),
        },
        &resources(),
        &Limits::default(),
    );
    if let Err(measured) = measured {
        assert_eq!(format!("steps[0].{}", measured.field), error.field);
    }
    error
}

fn plain() -> TextBox {
    TextBox::new("Hamburg", 0.0, 0.0, sans(16.0), ink())
}

#[test]
fn an_invalid_text_box_is_a_build_error_naming_its_field() {
    let cases: Vec<(TextBox, &str, Problem)> = vec![
        (
            TextBox {
                width: Some(0.0),
                ..plain()
            },
            "steps[0].width",
            Problem::NotPositive,
        ),
        (
            TextBox {
                width: Some(-5.0),
                ..plain()
            },
            "steps[0].width",
            Problem::NotPositive,
        ),
        (
            TextBox {
                width: Some(f32::NAN),
                ..plain()
            },
            "steps[0].width",
            Problem::NotFinite,
        ),
        (
            TextBox {
                width: Some(10.0),
                padding: 5.0,
                ..plain()
            },
            "steps[0].width",
            Problem::NoRoom,
        ),
        (
            TextBox {
                height: Some(9.0),
                padding: 5.0,
                ..plain()
            },
            "steps[0].height",
            Problem::NoRoom,
        ),
        (
            TextBox {
                x: f32::NAN,
                ..plain()
            },
            "steps[0].x",
            Problem::NotFinite,
        ),
        (
            TextBox {
                y: f32::INFINITY,
                ..plain()
            },
            "steps[0].y",
            Problem::NotFinite,
        ),
        (
            TextBox {
                padding: -1.0,
                ..plain()
            },
            "steps[0].padding",
            Problem::Negative,
        ),
        (
            TextBox {
                line_height: Some(f32::NAN),
                ..plain()
            },
            "steps[0].line_height",
            Problem::NotFinite,
        ),
        (
            TextBox {
                line_height: Some(0.0),
                ..plain()
            },
            "steps[0].line_height",
            Problem::NotPositive,
        ),
        (
            TextBox {
                max_lines: Some(0),
                ..plain()
            },
            "steps[0].max_lines",
            Problem::NotPositive,
        ),
        (
            TextBox {
                font: sans(f32::NAN),
                ..plain()
            },
            "steps[0].font.size",
            Problem::NotFinite,
        ),
        (
            TextBox {
                font: sans(0.0),
                ..plain()
            },
            "steps[0].font.size",
            Problem::NotPositive,
        ),
        (
            TextBox {
                font: FontSpec {
                    weight: 1200.0,
                    ..sans(16.0)
                },
                ..plain()
            },
            "steps[0].font.weight",
            Problem::OutOfRange {
                min: 1.0,
                max: 1000.0,
            },
        ),
        (
            TextBox {
                font: FontSpec {
                    stretch: 10.0,
                    ..sans(16.0)
                },
                ..plain()
            },
            "steps[0].font.stretch",
            Problem::OutOfRange {
                min: 50.0,
                max: 200.0,
            },
        ),
        (
            TextBox {
                font: FontSpec {
                    families: vec![],
                    ..sans(16.0)
                },
                ..plain()
            },
            "steps[0].font.families",
            Problem::Empty,
        ),
        (
            TextBox {
                font: FontSpec::new(" ", 16.0),
                ..plain()
            },
            "steps[0].font.families[0]",
            Problem::Empty,
        ),
        (
            TextBox {
                font: FontSpec::new("Comic Sans", 16.0),
                ..plain()
            },
            "steps[0].font.families",
            Problem::NoFont,
        ),
        (
            TextBox {
                font: FontSpec::generic(Generic::Monospace, 16.0),
                ..plain()
            },
            "steps[0].font.families",
            Problem::NoFont,
        ),
        (
            TextBox {
                style: Style {
                    opacity: 2.0,
                    ..Style::fill(ink())
                },
                ..plain()
            },
            "steps[0].style.opacity",
            Problem::NotAFraction,
        ),
        (
            TextBox {
                background: Some(Fill::Linear {
                    from: Point::new(0.0, 0.0),
                    to: Point::new(1.0, 0.0),
                    stops: vec![],
                    extend: Default::default(),
                }),
                ..plain()
            },
            "steps[0].background.stops",
            Problem::NoStops,
        ),
        (
            TextBox {
                tag: Some(Tag::default()),
                ..plain()
            },
            "steps[0].tag",
            Problem::EmptyTag,
        ),
    ];
    for (text, field, problem) in cases {
        let error = refused(text);
        assert_eq!(
            (error.field.as_str(), &error.problem),
            (field, &problem),
            "{error}"
        );
    }
}

#[test]
fn text_needs_fonts_in_the_resources_and_respects_the_text_limit() {
    let mut drawing = Drawing::new(100.0, 100.0);
    drawing.steps.push(Step::Text(plain()));
    let mut scene = Scene::new();
    let error =
        build(&drawing, &mut scene, &Resources::NONE, &Limits::default()).expect_err("no fonts");
    assert_eq!(
        (error.field.as_str(), error.problem),
        ("steps[0].font.families", Problem::NoFont)
    );
    assert!(scene.is_empty());

    let limits = Limits {
        text: 7,
        ..Limits::default()
    };
    // Characters, not bytes: seven Tamil characters are 21 bytes.
    for (text, fits) in [
        ("Hamburg", true),
        ("Hamburgs", false),
        ("தமிழ்தமி", false),
        ("தமிழ்தம", true),
    ] {
        let mut drawing = Drawing::new(100.0, 100.0);
        drawing
            .steps
            .push(Step::Text(TextBox::new(text, 0.0, 0.0, sans(16.0), ink())));
        let result = check(&drawing, &resources(), &limits);
        if fits {
            assert_eq!(result, Ok(()), "{text}");
        } else {
            let error = result.expect_err(text);
            assert_eq!(error.field, "steps[0].text");
            assert_eq!(error.problem, Problem::TooMany { limit: 7 });
        }
    }
}

/// A refused text box after good steps leaves the scene as it was.
#[test]
fn a_bad_text_box_after_good_steps_changes_nothing() {
    let mut drawing = Drawing::new(100.0, 100.0);
    drawing.steps.push(Step::Rect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        radius: Radius::None,
        style: Style::fill(ink()),
    });
    drawing.steps.push(Step::Text(plain()));
    drawing.steps.push(Step::Text(TextBox {
        font: FontSpec::new("Nope", 12.0),
        ..plain()
    }));
    let mut scene = Scene::new();
    let error = build(&drawing, &mut scene, &resources(), &Limits::default()).expect_err("refused");
    assert_eq!(error.field, "steps[2].font.families");
    assert!(scene.is_empty());
}

/// Mostly in `range`; now and then hostile.
fn mostly(range: core::ops::Range<f32>) -> impl Strategy<Value = f32> {
    prop_oneof![
        12 => range,
        1 => prop::sample::select(vec![0.0, -1.0, f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30, -1e30, 1e-30]),
    ]
}

/// Mostly a language, or none; now and then not one.
fn language() -> impl Strategy<Value = Option<String>> {
    let tags = ["ja", "tr", "sr-Latn", "zz-unknown", "", "not a tag"];
    prop_oneof![
        6 => Just(None),
        6 => prop::sample::select(tags[..4].to_vec()).prop_map(|tag| Some(tag.to_owned())),
        1 => prop::sample::select(tags[4..].to_vec()).prop_map(|tag| Some(tag.to_owned())),
    ]
}

fn white_space() -> impl Strategy<Value = WhiteSpace> {
    prop::sample::select(vec![
        WhiteSpace::Normal,
        WhiteSpace::NoWrap,
        WhiteSpace::Pre,
        WhiteSpace::PreWrap,
        WhiteSpace::BreakSpaces,
        WhiteSpace::PreLine,
    ])
}

fn word_break() -> impl Strategy<Value = WordBreak> {
    prop::sample::select(vec![
        WordBreak::Normal,
        WordBreak::BreakAll,
        WordBreak::KeepAll,
    ])
}

fn overflow_wrap() -> impl Strategy<Value = OverflowWrap> {
    prop::sample::select(vec![
        OverflowWrap::Normal,
        OverflowWrap::Anywhere,
        OverflowWrap::BreakWord,
    ])
}

fn any_span() -> impl Strategy<Value = TextSpan> {
    let text = prop::sample::select(vec![" fire", "", "שלום ", "தமிழ்", "\u{0301}", "\n", "fi"]);
    let family = prop::sample::select(vec![
        "Noto Sans",
        "Noto Sans",
        "Noto Sans Hebrew",
        "Missing",
    ]);
    let font = (family, mostly(4.0..40.0), 100.0f32..900.0);
    (
        text,
        prop::option::of(font),
        prop::bool::ANY,
        prop::bool::ANY,
        language(),
        (
            prop::option::of(white_space()),
            prop::option::of(word_break()),
            prop::option::of(overflow_wrap()),
            prop::option::of(mostly(-4.0..12.0)),
        ),
    )
        .prop_map(|(text, font, fill, stroke, language, wrapping)| TextSpan {
            text: text.to_owned(),
            font: font.map(|(family, size, weight)| FontSpec {
                weight,
                ..FontSpec::new(family, size)
            }),
            fill: fill.then(|| accent().into()),
            stroke: stroke.then(|| Stroke::new(ink(), 1.0)),
            language,
            white_space: wrapping.0,
            word_break: wrapping.1,
            overflow_wrap: wrapping.2,
            word_spacing: wrapping.3,
        })
}

fn any_text_box() -> impl Strategy<Value = TextBox> {
    let text = prop_oneof![
        3 => Just(LATIN.to_owned()),
        2 => Just(TAMIL.to_owned()),
        2 => Just(HEBREW.to_owned()),
        1 => Just(String::new()),
        1 => Just("\n\n\t \u{200F}\u{FFFC}\u{0301}".to_owned()),
        2 => any::<String>(),
    ];
    let family = prop_oneof![
        6 => Just(Family::Named("Noto Sans".into())),
        2 => Just(Family::Named("Noto Sans Tamil".into())),
        2 => Just(Family::Generic(Generic::SansSerif)),
        1 => Just(Family::Named("Missing".into())),
        1 => Just(Family::Generic(Generic::Serif)),
    ];
    (
        (
            text,
            mostly(-20.0..80.0),
            mostly(-20.0..80.0),
            prop_oneof![3 => mostly(10.0..200.0).prop_map(Some), 1 => Just(None)],
            prop_oneof![3 => Just(None), 1 => mostly(0.0..120.0).prop_map(Some)],
        ),
        (
            prop::collection::vec(family, 1..3),
            mostly(4.0..40.0),
            prop_oneof![8 => 100.0f32..900.0, 1 => -10.0f32..1100.0],
            prop::bool::ANY,
        ),
        (
            prop::option::of(mostly(0.8..2.5)),
            prop_oneof![3 => Just(None), 3 => (1u32..4).prop_map(Some), 1 => Just(Some(0))],
            prop::bool::ANY,
            0u8..3,
            0u8..6,
        ),
        (
            prop_oneof![3 => Just(0.0f32), 2 => mostly(0.0..6.0)],
            prop_oneof![4 => Just(1.0f32), 2 => 0.0f32..1.0, 1 => 1.0f32..1.5],
            (prop::bool::ANY, prop::option::of(0u32..8)),
            prop_oneof![2 => Just(None), 1 => (mostly(0.0..30.0), mostly(-10.0..10.0), prop::bool::ANY).prop_map(Some)],
            prop_oneof![4 => Just(Affine::IDENTITY), 1 => (-3.0f64..3.0).prop_map(|t| Affine::rotate_about(t, Point::new(32.0, 32.0)))],
        ),
        (
            prop_oneof![1 => Just(Vec::new()), 1 => prop::collection::vec(any_span(), 1..4)],
            prop_oneof![2 => Just(Vec::new()), 1 => prop::collection::vec((mostly(-9.0..9.0), mostly(0.0..12.0)), 1..3)],
            language(),
            (
                white_space(),
                word_break(),
                overflow_wrap(),
                prop_oneof![2 => Just(0.0f32), 1 => mostly(-4.0..12.0)],
            ),
        ),
    )
        .prop_map(
            |(
                (text, x, y, width, height),
                (families, size, weight, italic),
                (line_height, max_lines, ellipsis, direction, align),
                (padding, opacity, (stroke, mode), shadow, transform),
                (spans, text_shadows, language, wrapping),
            )| {
                let mut style = Style::fill(ink());
                style.opacity = opacity;
                style.transform = transform;
                if let Some((blur, spread, inset)) = shadow {
                    style.shadows.push(Shadow { spread, inset, ..Shadow::new(2.0, 3.0, blur, ink()) });
                }
                if stroke {
                    style.stroke = Some(Stroke::new(accent(), 1.0));
                }
                TextBox {
                    width,
                    height,
                    font: FontSpec {
                        families,
                        size,
                        weight,
                        style: if italic { FontStyle::Italic } else { FontStyle::Normal },
                        stretch: 100.0,
                    },
                    line_height,
                    max_lines,
                    ellipsis,
                    direction: [Direction::Auto, Direction::Ltr, Direction::Rtl][direction as usize],
                    align: [Align::Start, Align::End, Align::Left, Align::Right, Align::Center, Align::Justify]
                        [align as usize],
                    padding,
                    style,
                    mode: mode.and_then(TextRenderMode::from_u32),
                    spans,
                    language,
                    white_space: wrapping.0,
                    word_break: wrapping.1,
                    overflow_wrap: wrapping.2,
                    word_spacing: wrapping.3,
                    text_shadows: text_shadows
                        .into_iter()
                        .map(|(offset, blur)| DropShadow::new(offset, 2.0, blur, accent()))
                        .collect(),
                    ..TextBox::new(text, x, y, sans(16.0), ink())
                }
            },
        )
}

/// Any text box builds, and then renders, or is refused with the scene
/// untouched and a field named; never a panic (I-8).
#[test]
fn any_text_box_builds_or_is_refused() {
    let reach = Reach::new("any_text_box_builds_or_is_refused");
    proptest!(ProptestConfig::with_cases(256), |(text in any_text_box())| {
        let mut drawing = Drawing::new(64.0, 64.0);
        drawing.steps.push(Step::Text(text));
        // Something for a clipping mode to clip.
        drawing.steps.push(dot());
        let mut scene = Scene::new();
        let result = build(&drawing, &mut scene, &resources(), &Limits::default());
        // Reached: it was built, with glyphs to draw.
        reach.input(result.is_ok() && !scene.glyph_runs().is_empty());
        match result {
            Ok(()) => {
                let mut params = RenderParams::new(64, 64);
                params.fonts = Some(collection());
                let mut pixmap = Pixmap::new(64, 64, PixelFormat::Rgba8Premul);
                // A shadow may be cast from too far away to draw (D-110).
                match CpuRenderer::new().render(&scene, &mut pixmap.as_target(), &params) {
                    Err(RenderError::LayerTooLarge { .. }) => {}
                    Ok(_) => {}
                    Err(error) => panic!("{error}"),
                }
            }
            Err(error) => {
                prop_assert!(scene.is_empty());
                prop_assert!(error.field.starts_with("steps[0]"));
            }
        }
    });
    reach.check();
}

#[test]
fn a_variable_face_takes_its_weight_from_its_axis_and_a_static_one_is_emboldened() {
    let bold = |family: &str, text: &str| styled(family, text, 700.0, FontStyle::Normal);
    let (options, variations) = bold("Noto Sans", "Hamburg");
    assert_eq!(options.synthetic_bold, 0.0);
    assert_eq!(variations, vec![700.0, 100.0]);
    let (options, variations) = bold("Noto Sans Hebrew", "שלום");
    assert_eq!(options.synthetic_bold, GlyphOptions::SYNTHETIC_BOLD);
    assert!(variations.is_empty());
}

/// Synthesis asks for D-94's amounts, from the scene's constants: an
/// upright face asked for italic is slanted by `SYNTHETIC_SKEW`, a bold
/// asked of a regular face is widened by `SYNTHETIC_BOLD`, and a face that
/// has the style asked for gets neither.
#[test]
fn synthesis_uses_the_amounts_d94_fixes() {
    let (options, _) = styled("Noto Sans Hebrew", "שלום", 700.0, FontStyle::Italic);
    assert_eq!(options.synthetic_bold, GlyphOptions::SYNTHETIC_BOLD);
    assert_eq!(options.synthetic_skew, GlyphOptions::SYNTHETIC_SKEW);
    let (options, _) = styled("Noto Sans Hebrew", "שלום", 400.0, FontStyle::Normal);
    assert_eq!((options.synthetic_bold, options.synthetic_skew), (0.0, 0.0));
}

/// The options and variation values of the first glyph run of one box.
fn styled(family: &str, text: &str, weight: f32, style: FontStyle) -> (GlyphOptions, Vec<f32>) {
    {
        let mut drawing = Drawing::new(200.0, 40.0);
        drawing.steps.push(Step::Text(TextBox::new(
            text,
            0.0,
            0.0,
            FontSpec {
                weight,
                style,
                ..FontSpec::new(family, 16.0)
            },
            ink(),
        )));
        let scene = built(&drawing).expect("builds");
        let mut resolver = Resolver::new();
        let resolved = resolver.resolve(&scene, &everything());
        resolved
            .items()
            .find_map(|item| match item {
                DrawItem::Glyphs { run, .. } => Some((run.options(), run.variations().to_vec())),
                _ => None,
            })
            .expect("a run")
    }
}

// ---------------------------------------------------------- render modes

fn in_mode(mode: Option<TextRenderMode>, style: Style) -> TextBox {
    TextBox {
        mode,
        style,
        ..TextBox::new("Hamburg", 4.0, 4.0, sans(20.0), ink())
    }
}

fn dot() -> Step {
    Step::Rect {
        x: 4.0,
        y: 4.0,
        width: 90.0,
        height: 30.0,
        radius: Radius::None,
        style: Style::fill(accent()),
    }
}

fn drawn(steps: Vec<Step>) -> Scene {
    let mut drawing = Drawing::new(100.0, 40.0);
    drawing.steps = steps;
    built(&drawing).expect("valid")
}

/// Each run's mode and whether it has its text, and `[`, `clip` and `]` for
/// layers and `rect` for fills.
fn outline_of(scene: &Scene) -> Vec<String> {
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(scene, &everything());
    let mut out = Vec::new();
    for item in resolved.items() {
        out.push(match item {
            DrawItem::Glyphs { run, .. } => {
                format!(
                    "{:?}{}",
                    run.mode(),
                    if run.text().is_some() { "+text" } else { "" }
                )
            }
            DrawItem::Fill { .. } => "rect".into(),
            DrawItem::BeginLayer { clip, .. } => {
                if clip.own().is_some() { "clip" } else { "[" }.into()
            }
            DrawItem::EndLayer { .. } => "]".into(),
            other => panic!("{other:?}"),
        });
    }
    out
}

#[test]
fn without_a_mode_a_box_paints_with_what_its_style_has() {
    let stroke = || Some(Stroke::new(accent(), 1.0));
    let both = Style {
        stroke: stroke(),
        ..Style::fill(ink())
    };
    let cases = [
        (Style::fill(ink()), "Fill+text"),
        (Style::stroke(Stroke::new(accent(), 1.0)), "Stroke+text"),
        (both, "FillStroke+text"),
    ];
    for (style, want) in cases {
        let scene = drawn(vec![Step::Text(in_mode(None, style))]);
        assert_eq!(outline_of(&scene), [want]);
    }
}

#[test]
fn a_mode_takes_the_paints_it_uses_and_clips_to_the_end_of_its_list() {
    let both = |opacity| Style {
        stroke: Some(Stroke::new(accent(), 1.0)),
        opacity,
        ..Style::fill(ink())
    };
    let outline = |mode, opacity| {
        outline_of(&drawn(vec![
            Step::Group {
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                steps: vec![Step::Text(in_mode(Some(mode), both(opacity))), dot(), dot()],
                transform: Affine::IDENTITY,
                opacity: 1.0,
                blend: Default::default(),
                clip: None,
                tag: None,
            },
            dot(),
        ]))
    };
    use TextRenderMode as Mode;
    assert_eq!(
        outline(Mode::Fill, 1.0),
        ["Fill+text", "rect", "rect", "rect"]
    );
    assert_eq!(
        outline(Mode::StrokeClip, 1.0),
        ["StrokeClip+text", "clip", "rect", "rect", "]", "rect"]
    );
    // Faded, the text draws in its own layer and clips outside it.
    assert_eq!(
        outline(Mode::FillClip, 0.5),
        [
            "[",
            "Fill+text",
            "]",
            "Clip",
            "clip",
            "rect",
            "rect",
            "]",
            "rect"
        ]
    );
    // Neither the clip nor unseen text fades away.
    for mode in [Mode::FillStrokeClip, Mode::Clip] {
        assert_eq!(
            outline(mode, 0.0),
            ["Clip+text", "clip", "rect", "rect", "]", "rect"]
        );
    }
    for opacity in [0.0, 0.5, 1.0] {
        assert_eq!(
            outline(Mode::Invisible, opacity),
            ["Invisible+text", "rect", "rect", "rect"]
        );
    }
}

#[test]
fn invisible_text_shows_only_its_box() {
    let text = |mode| TextBox {
        background: Some(paper().into()),
        ..in_mode(mode, Style::fill(ink()))
    };
    let hidden = drawn(vec![Step::Text(text(Some(TextRenderMode::Invisible)))]);
    let empty = TextBox {
        style: Style::default(),
        ..text(None)
    };
    let bare = drawn(vec![Step::Text(empty)]);
    assert!(render(&hidden, 100, 40) == render(&bare, 100, 40));
}

#[test]
fn an_empty_text_clips_nothing() {
    let mut text = in_mode(Some(TextRenderMode::Clip), Style::fill(ink()));
    text.text.clear();
    assert_eq!(outline_of(&drawn(vec![Step::Text(text), dot()])), ["rect"]);
}

#[test]
fn a_mode_without_its_paint_is_an_error_naming_it() {
    let line = Style::stroke(Stroke::new(accent(), 1.0));
    for (mode, style, field, what) in [
        (TextRenderMode::Fill, line.clone(), "fill", "fill"),
        (TextRenderMode::FillStroke, line, "fill", "fill"),
        (
            TextRenderMode::FillStroke,
            Style::fill(ink()),
            "stroke",
            "stroke",
        ),
        (
            TextRenderMode::StrokeClip,
            Style::fill(ink()),
            "stroke",
            "stroke",
        ),
    ] {
        let mut drawing = Drawing::new(100.0, 40.0);
        drawing.steps = vec![dot(), Step::Text(in_mode(Some(mode), style))];
        let error = built(&drawing).expect_err("refused");
        assert_eq!(error.field, format!("steps[1].style.{field}"));
        assert_eq!(error.problem, Problem::ModeNeeds { what });
    }
}

/// Each text clip is a layer around the rest of its list, so it counts as
/// nesting: as many as fit build, and one more is refused by `check`.
#[test]
fn text_clips_count_as_depth() {
    let clips = |count: usize| {
        let mut drawing = Drawing::new(100.0, 40.0);
        let text = in_mode(
            Some(TextRenderMode::FillClip),
            Style {
                opacity: 0.5,
                ..Style::fill(ink())
            },
        );
        drawing.steps = vec![Step::Text(text); count];
        drawing.steps.push(dot());
        drawing
    };
    let limits = Limits {
        depth: usize::MAX,
        ..Limits::default()
    };
    let mut scene = Scene::new();
    build(&clips(Limits::MAX_DEPTH), &mut scene, &resources(), &limits).expect("fits");
    let limit = Limits::MAX_DEPTH;
    let error = check(&clips(limit + 1), &resources(), &limits).expect_err("too deep");
    assert_eq!(error.problem, Problem::TooDeep { limit });
    let error = check(&clips(33), &resources(), &Limits::default()).expect_err("too deep");
    assert_eq!(error.field, "steps[32]");
}
