//! Text boxes of several styles and languages, and text shadows (D-112):
//! goldens, Chrome setting the same paragraphs, the scene and measures they
//! give, and invalid spans as build errors.

use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    BuildError, Collection, Color, Drawing, DropShadow, FontSpec, Limits, Problem, Resources, Step,
    Stroke, Style, TextBox, TextRenderMode, TextSpan, build, measure_text,
};
use otf_2d_engine_scene::{DrawItem, Paint, PaintColor, ResolveParams, Resolver, Scene};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;

#[path = "../../otf-2d-engine-cpu/tests/support/tiles.rs"]
mod tiles;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 160;

fn collection() -> &'static Collection {
    static FONTS: std::sync::OnceLock<Collection> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let mut collection = Collection::new();
        for name in [fonts::TRUETYPE_VARIABLE, fonts::HEBREW, fonts::TAMIL] {
            collection.add(Font::from_bytes(fonts::bytes(name), 0).expect("font"));
        }
        collection
    })
}

fn hex(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::from_srgb8(r, g, b, 255)
}

const INK: u32 = 0x0f172a;
const BLUE: u32 = 0x2b7fff;
const RED: u32 = 0xfb2c36;

fn sans(size: f32) -> FontSpec {
    FontSpec::new("Noto Sans", size)
}

fn bold(size: f32) -> FontSpec {
    FontSpec {
        weight: 700.0,
        ..sans(size)
    }
}

fn span(text: &str, font: Option<FontSpec>, color: Option<u32>) -> TextSpan {
    TextSpan {
        font,
        fill: color.map(|color| hex(color).into()),
        ..TextSpan::new(text)
    }
}

fn paragraph(text: &str, spans: Vec<TextSpan>) -> TextBox {
    TextBox {
        width: Some(300.0),
        line_height: Some(1.4),
        spans,
        ..TextBox::new(text, 10.0, 10.0, sans(20.0), hex(INK))
    }
}

/// The cases of `tests/chrome/spans.py`.
fn styles() -> TextBox {
    paragraph(
        "Hamburg is ",
        vec![
            span("a fine", Some(sans(32.0)), Some(BLUE)),
            span(" stone fountain", Some(bold(20.0)), None),
            span(" to rest at ", None, None),
            span("in summer", Some(sans(14.0)), Some(RED)),
            span(" as rivers run", None, None),
        ],
    )
}

fn shadowed() -> TextBox {
    TextBox {
        text_shadows: vec![
            DropShadow::new(3.0, 3.0, 0.0, hex(0xffb900)),
            DropShadow::new(0.0, 0.0, 12.0, hex(BLUE)),
        ],
        ..paragraph(
            "Hamburg ",
            vec![
                span("rests", Some(sans(36.0)), Some(RED)),
                span(" in green", None, None),
            ],
        )
    }
}

fn built_with(text: TextBox, limits: &Limits) -> Result<Scene, BuildError> {
    let mut drawing = Drawing::new(WIDTH as f32, HEIGHT as f32);
    drawing.background = Some(Color::WHITE.into());
    drawing.steps.push(Step::Text(text));
    let mut scene = Scene::new();
    let result = build(
        &drawing,
        &mut scene,
        &Resources::fonts(collection()),
        limits,
    );
    assert!(result.is_ok() || scene.is_empty());
    result.map(|()| scene)
}

fn built(text: TextBox) -> Scene {
    built_with(text, &Limits::default()).expect("builds")
}

fn render(text: TextBox) -> Image {
    let scene = built(text);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.fonts = Some(collection());
    tiles::tiles_match(&scene, &params, PixelFormat::Rgba8Premul).expect("tiles");
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    Image::from_rgba8(WIDTH, HEIGHT, pixmap.into_data()).expect("image")
}

/// Every run: its source, size, colour and whether it is stroked.
fn runs(scene: &Scene) -> Vec<(f32, Option<Color>, bool)> {
    let mut resolver = Resolver::new();
    let all = otf_2d_engine_geom::Rect::new(0.0, 0.0, 1e4, 1e4);
    let resolved = resolver.resolve(scene, &ResolveParams::new(all).without_culling());
    resolved
        .items()
        .filter_map(|item| match item {
            DrawItem::Glyphs { run, paint, .. } => Some((
                run.size(),
                match paint {
                    Paint::Solid(PaintColor::Process(color)) => Some(color.to_rgb(None)),
                    _ => None,
                },
                run.mode().strokes(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn span_goldens() {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    suite.register(GoldenCase::new("spans_styles", |_| Ok(render(styles()))));
    suite.register(GoldenCase::new("spans_shadow", |_| Ok(render(shadowed()))));
    suite.register(GoldenCase::new("spans_everything", |_| {
        let mut outlined = span("fire", Some(bold(44.0)), Some(0xffffff));
        outlined.stroke = Some(Stroke::new(hex(RED), 2.0));
        let mut text = paragraph(
            "Run ",
            vec![
                outlined,
                span(" שלום עולם ", Some(sans(26.0)), Some(BLUE)),
                span("தமிழ்", None, None),
                span(" as rivers run over a green forest", Some(bold(16.0)), None),
            ],
        );
        text.background = Some(hex(0xf1f5f9).into());
        text.padding = 8.0;
        text.max_lines = Some(3);
        text.ellipsis = true;
        text.style.opacity = 0.8;
        text.text_shadows = vec![DropShadow::new(2.0, 4.0, 4.0, hex(INK))];
        Ok(render(text))
    }));
    suite.run_or_panic();
}

/// The glyphs land where Chrome puts them and the shadows are as dense.
/// Chrome's own glyph rasterizer draws edges its own way, so means over
/// blocks are compared, not pixels. It also rounds the ascent and descent a baseline
/// is placed by, so the box is moved up to the pixel its first is on.
#[test]
fn spans_match_chrome() {
    // Both snap glyphs to quarters of a pixel across, not always to the same
    // one: over the two edges of a stem, 16 levels of a block's mean where a
    // hard yellow shadow lies on white.
    const BLOCK: u32 = 8;
    for (name, text, on, bound) in [
        ("spans_styles", styles(), 44.0, 12.0),
        ("spans_shadow", shadowed(), 48.0, 18.0),
    ] {
        let resources = Resources::fonts(collection());
        let metrics = measure_text(&text, &resources, &Limits::default()).unwrap();
        let baseline = metrics.lines[0].baseline;
        let ours = render(TextBox {
            y: text.y - (baseline - on),
            ..text
        });
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chrome");
        let chrome = Image::read_png(format!("{path}/{name}.png")).expect("the reference");
        assert_eq!((chrome.width(), chrome.height()), (WIDTH, HEIGHT));
        let mean = |image: &Image, bx: u32, by: u32, c: usize| {
            let sum: u32 = (0..BLOCK * BLOCK)
                .map(|i| image.pixel(bx + i % BLOCK, by + i / BLOCK)[c] as u32)
                .sum();
            sum as f32 / (BLOCK * BLOCK) as f32
        };
        let mut worst = (0.0f32, 0, 0);
        for by in (0..HEIGHT).step_by(BLOCK as usize) {
            for bx in (0..WIDTH).step_by(BLOCK as usize) {
                for c in 0..3 {
                    let off = (mean(&ours, bx, by, c) - mean(&chrome, bx, by, c)).abs();
                    if off > worst.0 {
                        worst = (off, bx, by);
                    }
                }
            }
        }
        assert!(worst.0 <= bound, "{name}: {worst:?}");
    }
}

/// Splitting text into spans of the box's own style changes nothing: words
/// kern and join across them.
#[test]
fn spans_of_one_style_set_as_one_text() {
    let limits = Limits::default();
    let resources = Resources::fonts(collection());
    let one = paragraph("Hamburg fires AVAVA fi", vec![]);
    let split = paragraph(
        "Hamburg fir",
        vec![
            span("es AV", None, None),
            TextSpan::new(""),
            span("AVA f", Some(sans(20.0)), None),
            span("i", None, Some(INK)),
        ],
    );
    assert_eq!(
        measure_text(&one, &resources, &limits),
        measure_text(&split, &resources, &limits)
    );
    assert!(render(one) == render(split));
}

#[test]
fn each_span_has_its_own_paint_and_what_it_lacks_is_the_boxs() {
    let mut text = paragraph(
        "Ham",
        vec![
            span("burg", Some(sans(30.0)), Some(RED)),
            span("is", None, None),
        ],
    );
    text.spans[1].stroke = Some(Stroke::new(hex(BLUE), 1.0));
    assert_eq!(
        runs(&built(text.clone())),
        [
            (20.0, Some(hex(INK)), false),
            (30.0, Some(hex(RED)), false),
            (20.0, Some(hex(INK)), true),
        ]
    );
    // With no paint of the box's, only what has its own is drawn.
    text.style = Style::default();
    text.spans[1].stroke = None;
    assert_eq!(runs(&built(text)), [(30.0, Some(hex(RED)), false)]);
}

/// The ellipsis is the box's, whatever the span it cuts.
#[test]
fn an_ellipsis_is_set_in_the_boxs_style() {
    let mut text = paragraph(
        "",
        vec![span(
            "Hamburg is a fine stone fountain to rest at",
            Some(sans(30.0)),
            Some(RED),
        )],
    );
    text.max_lines = Some(1);
    text.ellipsis = true;
    let runs = runs(&built(text));
    assert_eq!(runs.first(), Some(&(30.0, Some(hex(RED)), false)));
    assert_eq!(runs.last(), Some(&(20.0, Some(hex(INK)), false)));
}

/// Measured ranges count through the box's text and its spans'.
#[test]
fn ranges_count_through_the_spans() {
    let text = paragraph(
        "Ham\n",
        vec![span("burg\n", None, None), span("日", None, None)],
    );
    let metrics = measure_text(&text, &Resources::fonts(collection()), &Limits::default()).unwrap();
    let ranges: Vec<_> = metrics
        .lines
        .iter()
        .map(|line| line.range.clone())
        .collect();
    assert_eq!(ranges, [0..3, 4..8, 9..12]);
    assert_eq!(metrics.missing.len(), 1);
    assert_eq!(metrics.missing[0], 9..12);
}

/// Japanese may break before a small kana or `ー`, other text may not: the
/// box's language reaches its spans, and a span's own overrides it.
#[test]
fn each_span_has_its_own_language() {
    let kana = "ああああああああああああああー";
    let first = |of_box: Option<&str>, of_span: Option<&str>| {
        let mut text = paragraph("", vec![span(kana, None, None)]);
        text.language = of_box.map(str::to_owned);
        text.spans[0].language = of_span.map(str::to_owned);
        let resources = Resources::fonts(collection());
        // As wide as all but the last of the kana.
        text.width = None;
        let all = measure_text(&text, &resources, &Limits::default()).unwrap();
        text.width = Some(all.width * 14.5 / 15.0);
        let metrics = measure_text(&text, &resources, &Limits::default()).unwrap();
        metrics.lines[0].range.end
    };
    let whole = kana.len() - "ー".len();
    let kept = whole - "あ".len();
    assert_eq!(first(None, None), kept, "ー does not start a line");
    assert_eq!(first(None, Some("ja")), whole);
    assert_eq!(first(Some("ja"), None), whole);
    assert_eq!(first(Some("ja"), Some("en")), kept);
}

/// Text shadows are cast by the text alone: over the background, and not by
/// it; and a clipping mode still clips what follows.
#[test]
fn text_shadows_are_the_texts() {
    let mut text = shadowed();
    text.background = Some(hex(0xffffff).into());
    let image = render(text.clone());
    // The background's edge casts nothing.
    assert_eq!(image.pixel(5, 100), [255; 4]);
    text.text_shadows.clear();
    assert!(render(text.clone()) != image);

    text.text_shadows = shadowed().text_shadows;
    text.mode = Some(TextRenderMode::FillClip);
    let clipped = |with_step: bool| {
        let mut drawing = Drawing::new(WIDTH as f32, HEIGHT as f32);
        drawing.steps.push(Step::Text(text.clone()));
        if with_step {
            drawing.steps.push(Step::Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 160.0,
                radius: otf_2d_engine_draw::Radius::None,
                style: Style::fill(hex(0x00ff00)),
            });
        }
        let mut scene = Scene::new();
        build(
            &drawing,
            &mut scene,
            &Resources::fonts(collection()),
            &Limits::default(),
        )
        .unwrap();
        let mut params = RenderParams::new(WIDTH, HEIGHT);
        params.fonts = Some(collection());
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap();
        pixmap.into_data()
    };
    let (plain, filled) = (clipped(false), clipped(true));
    let green = filled.chunks(4).filter(|p| *p == [0, 255, 0, 255]).count();
    let same = plain.iter().zip(&filled).filter(|(a, b)| a == b).count();
    assert!(green > 500, "the rect shows in the glyphs: {green}");
    assert!(same > plain.len() / 2, "and only there: {same}");
}

/// A faded box with a shadowed text needs two layers. Where the scene has
/// room for one it is refused, before anything is encoded.
#[test]
fn a_shadowed_text_in_the_deepest_group_fits_or_is_refused_whole() {
    let nested = |opacity: f32, depth: usize| {
        let mut text = shadowed();
        text.background = Some(hex(BLUE).into());
        text.style.opacity = opacity;
        let mut step = Step::Text(text);
        for _ in 0..depth {
            step = Step::Group {
                steps: vec![step],
                transform: otf_2d_engine_draw::Affine::IDENTITY,
                opacity: 0.9,
                blend: otf_2d_engine_draw::BlendMode::SrcOver,
                isolated: false,
                knockout: false,
                shadows: Vec::new(),
                clip: None,
                tag: None,
            };
        }
        let mut drawing = Drawing::new(64.0, 64.0);
        drawing.steps.push(step);
        let limits = Limits {
            depth: usize::MAX,
            ..Limits::default()
        };
        let mut scene = Scene::new();
        let result = build(
            &drawing,
            &mut scene,
            &Resources::fonts(collection()),
            &limits,
        );
        assert!(result.is_ok() || scene.is_empty());
        result.map_err(|error| error.problem)
    };
    let limit = Limits::MAX_DEPTH;
    assert_eq!(nested(1.0, limit), Ok(()));
    assert_eq!(nested(0.5, limit - 1), Ok(()));
    assert_eq!(nested(0.5, limit), Err(Problem::TooDeep { limit }));
}

#[test]
fn an_invalid_span_is_an_error_that_names_the_field() {
    let refused = |change: &dyn Fn(&mut TextBox)| {
        let mut text = styles();
        change(&mut text);
        let limits = Limits {
            spans: 5,
            shadows: 2,
            text: 100,
            ..Limits::default()
        };
        let error = built_with(text, &limits).expect_err("invalid");
        (error.field, error.problem)
    };
    let at = |field: &str| format!("steps[0].{field}");
    let nan = || Color {
        r: f32::NAN,
        ..Color::BLACK
    };
    assert_eq!(
        refused(&|t| t.spans[1].font = Some(sans(0.0))),
        (at("spans[1].font.size"), Problem::NotPositive)
    );
    assert_eq!(
        refused(&|t| t.spans[2].font = Some(FontSpec::new("Nope", 9.0))),
        (at("spans[2].font.families"), Problem::NoFont)
    );
    // Checked even where there is no text to set.
    assert_eq!(
        refused(&|t| t.spans[2] = span("", Some(sans(f32::NAN)), None)),
        (at("spans[2].font.size"), Problem::NotFinite)
    );
    assert_eq!(
        refused(&|t| t.spans[0].fill = Some(nan().into())),
        (at("spans[0].fill"), Problem::NotFinite)
    );
    assert_eq!(
        refused(&|t| t.spans[0].stroke = Some(Stroke::new(Color::BLACK, -1.0))),
        (at("spans[0].stroke.width"), Problem::Negative)
    );
    for tag in ["en_GB", "not a tag", "9a", "en-", "toolonglanguage"] {
        assert_eq!(
            refused(&|t| t.spans[3].language = Some(tag.into())),
            (at("spans[3].language"), Problem::NotALanguage)
        );
    }
    assert_eq!(
        refused(&|t| t.language = Some(String::new())),
        (at("language"), Problem::Empty)
    );
    assert_eq!(
        refused(&|t| t.spans.push(TextSpan::new("x"))),
        (at("spans"), Problem::TooMany { limit: 5 })
    );
    assert_eq!(
        refused(&|t| t.spans[4].text = "x".repeat(90)),
        (at("text"), Problem::TooMany { limit: 100 })
    );
    let shadow = |blur| DropShadow::new(1.0, 1.0, blur, Color::BLACK);
    assert_eq!(
        refused(&|t| t.text_shadows = vec![shadow(1.0), shadow(-1.0)]),
        (at("text_shadows[1].blur"), Problem::Negative)
    );
    assert_eq!(
        refused(&|t| t.text_shadows = vec![shadow(1.0); 3]),
        (at("text_shadows"), Problem::TooMany { limit: 2 })
    );
    // A mode's paint may be the span's own; the box's text needs the box's.
    let stroked = |t: &mut TextBox| t.mode = Some(TextRenderMode::Stroke);
    assert_eq!(
        refused(&|t| stroked(t)),
        (at("style.stroke"), Problem::ModeNeeds { what: "stroke" })
    );
    assert_eq!(
        refused(&|t| {
            stroked(t);
            t.text.clear();
            t.spans[0].stroke = Some(Stroke::new(Color::BLACK, 1.0));
        }),
        (at("spans[1].stroke"), Problem::ModeNeeds { what: "stroke" })
    );
}
