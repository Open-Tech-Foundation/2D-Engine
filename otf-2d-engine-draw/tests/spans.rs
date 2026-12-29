//! Text boxes of several styles and languages, and text shadows (D-112):
//! goldens, Chrome setting the same paragraphs, the scene and measures they
//! give, and invalid spans as build errors. And where lines wrap, for a box
//! and for each span, and the limit on the work of laying one out (D-113).

use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_draw::{
    BuildError, Collection, Color, Drawing, DropShadow, FontSpec, Limits, OverflowWrap, Problem,
    Resources, Step, Stroke, Style, TextBox, TextLine, TextRenderMode, TextSpan, WhiteSpace,
    WordBreak, build, measure_text,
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

fn wrap_spans() -> TextBox {
    paragraph(
        "Hamburg is ",
        vec![
            TextSpan {
                white_space: Some(WhiteSpace::NoWrap),
                ..span("a fine stone fountain", None, Some(BLUE))
            },
            span(" to rest at in ", None, None),
            TextSpan {
                word_break: Some(WordBreak::BreakAll),
                ..span("summer as rivers run over stones", None, Some(RED))
            },
            TextSpan {
                word_spacing: Some(12.0),
                ..span(" a green forest", None, None)
            },
        ],
    )
}

fn wrap_spaces() -> TextBox {
    TextBox {
        white_space: WhiteSpace::PreWrap,
        ..paragraph(
            "Hamburg   a   fine\n    stone fountain to rest       ",
            vec![
                span("in summer", None, Some(RED)),
                span("\n\nas rivers", None, None),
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
    suite.register(GoldenCase::new("wrap_spans", |_| Ok(render(wrap_spans()))));
    suite.register(GoldenCase::new("wrap_spaces", |_| {
        Ok(render(wrap_spaces()))
    }));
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
        ("wrap_spans", wrap_spans(), 31.0, 12.0),
        ("wrap_spaces", wrap_spaces(), 31.0, 12.0),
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

// ------------------------------------------------- wrapping and its limit

/// The lines of a box over the test fonts, and the text on each.
fn lines(text: &TextBox) -> Vec<(TextLine, String)> {
    let whole: String = core::iter::once(&text.text)
        .chain(text.spans.iter().map(|span| &span.text))
        .map(String::as_str)
        .collect();
    let metrics = measure_text(text, &Resources::fonts(collection()), &Limits::default());
    let lines = metrics.expect("a valid box").lines;
    lines
        .into_iter()
        .map(|line| (line.clone(), whole[line.range].to_owned()))
        .collect()
}

fn shown(text: &TextBox) -> Vec<String> {
    lines(text).into_iter().map(|(_, text)| text).collect()
}

fn narrow(text: &str, width: f32) -> TextBox {
    TextBox {
        width: Some(width),
        ..TextBox::new(text, 0.0, 0.0, sans(20.0), hex(INK))
    }
}

#[test]
fn white_space_says_whether_lines_wrap_and_keeps_or_drops_spaces() {
    let set = |white_space| TextBox {
        white_space,
        ..narrow(
            "stone   
fire is      a green",
            90.0,
        )
    };
    let wrapped = ["stone", "fire is", "a green"];
    assert_eq!(shown(&set(WhiteSpace::Normal)), wrapped);
    assert_eq!(shown(&set(WhiteSpace::PreLine)), wrapped);
    assert_eq!(
        shown(&set(WhiteSpace::NoWrap)),
        ["stone", "fire is      a green"]
    );
    assert_eq!(
        shown(&set(WhiteSpace::Pre)),
        ["stone   ", "fire is      a green"]
    );

    // Kept spaces count in the width; hanging ones do not take it past the box.
    let width = |white_space| lines(&set(white_space))[0].0.width;
    assert!(width(WhiteSpace::Pre) > width(WhiteSpace::NoWrap) + 10.0);
    assert!(
        lines(&set(WhiteSpace::PreWrap))
            .iter()
            .all(|(line, _)| line.width <= 90.0)
    );
    // Break-spaces wraps after any space, so none sticks out of the box.
    let kept = lines(&set(WhiteSpace::BreakSpaces));
    assert!(kept.iter().all(|(line, _)| line.width <= 90.0));
    let all: String = kept.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(all, "stone   fire is      a green");
}

#[test]
fn a_long_word_breaks_as_overflow_wrap_and_word_break_say() {
    let word = "fountainfountain";
    let mut text = narrow(word, 60.0);
    // The default: anywhere, where the word is too wide.
    assert!(shown(&text).len() > 1);
    text.overflow_wrap = OverflowWrap::BreakWord;
    assert!(shown(&text).len() > 1);
    text.overflow_wrap = OverflowWrap::Normal;
    assert_eq!(shown(&text), [word]);
    assert!(lines(&text)[0].0.width > 60.0, "it overflows");

    // A span's own overrides the box's.
    text.text = "is ".into();
    text.spans = vec![TextSpan::new(word)];
    assert_eq!(shown(&text), ["is", word]);
    text.spans[0].overflow_wrap = Some(OverflowWrap::Anywhere);
    assert!(shown(&text).len() > 2);

    // Break-all does not wait for a word that is too wide.
    let mut text = narrow("is stone", 60.0);
    assert_eq!(shown(&text), ["is", "stone"]);
    text.word_break = WordBreak::BreakAll;
    assert!(shown(&text)[0].starts_with("is s"), "{:?}", shown(&text));
}

/// A span's `white_space` is its own, as CSS on an element: between two that
/// may not wrap, the box around them still says that a line may.
#[test]
fn a_line_wraps_between_two_spans_that_do_not_wrap() {
    let kana = |n| "あ".repeat(n);
    let one = measure_text(
        &TextBox::new(kana(10), 0.0, 0.0, sans(20.0), hex(INK)),
        &Resources::fonts(collection()),
        &Limits::default(),
    )
    .unwrap()
    .text_width
        / 10.0;
    let mut text = narrow("", one * 4.5);
    text.spans = [3, 3]
        .map(|n| TextSpan {
            white_space: Some(WhiteSpace::NoWrap),
            ..TextSpan::new(kana(n))
        })
        .to_vec();
    assert_eq!(shown(&text), [kana(3), kana(3)]);
    // One span of all of it has no such place, and a box that does not wrap
    // has none either.
    text.white_space = WhiteSpace::NoWrap;
    assert_eq!(shown(&text), [kana(6)]);
    text.spans[1].white_space = Some(WhiteSpace::Normal);
    assert_eq!(shown(&text).concat(), kana(6));
    assert!(
        shown(&text).len() > 1,
        "a span may wrap in a box that does not"
    );
}

/// A line that may not wrap and is too wide ends in `…` if asked, without a
/// line limit; one that fits, or that has no width to fit, does not.
#[test]
fn a_line_that_may_not_wrap_is_cut_with_an_ellipsis() {
    let mut text = narrow("Hamburg is a fine stone fountain", 120.0);
    text.white_space = WhiteSpace::NoWrap;
    assert!(!lines(&text)[0].0.ellipsis);
    text.ellipsis = true;
    let cut = lines(&text);
    assert_eq!(cut.len(), 1);
    assert!(cut[0].0.ellipsis && cut[0].0.width <= 120.0, "{cut:?}");
    text.width = Some(1000.0);
    assert!(!lines(&text)[0].0.ellipsis);
    text.width = None;
    assert!(!lines(&text)[0].0.ellipsis);
    // Wrapping text is cut by a line limit alone, as before.
    text.width = Some(120.0);
    text.white_space = WhiteSpace::Normal;
    assert!(lines(&text).iter().all(|(line, _)| !line.ellipsis));
}

#[test]
fn word_spacing_widens_each_space_of_its_text() {
    let width = |of_box: f32, of_span: Option<f32>| {
        let mut text = TextBox::new("a fine ", 0.0, 0.0, sans(20.0), hex(INK));
        text.word_spacing = of_box;
        text.spans = vec![TextSpan {
            word_spacing: of_span,
            ..TextSpan::new("stone is a")
        }];
        lines(&text)[0].0.width
    };
    let plain = width(0.0, None);
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} and {b}");
    near(width(5.0, None), plain + 20.0);
    near(width(5.0, Some(0.0)), plain + 10.0);
    near(width(0.0, Some(-1.0)), plain - 2.0);
}

#[test]
fn a_word_spacing_that_is_no_number_names_its_field() {
    for bad in [f32::NAN, f32::INFINITY] {
        let mut text = narrow("fire", 100.0);
        text.word_spacing = bad;
        let error = built_with(text, &Limits::default()).unwrap_err();
        let found = (error.field.as_str(), &error.problem);
        assert_eq!(found, ("steps[0].word_spacing", &Problem::NotFinite));

        let mut text = narrow("fire", 100.0);
        text.spans = vec![TextSpan::new(" a"), TextSpan::new(" b")];
        text.spans[1].word_spacing = Some(bad);
        let error = built_with(text, &Limits::default()).unwrap_err();
        let found = (error.field.as_str(), &error.problem);
        assert_eq!(
            found,
            ("steps[0].spans[1].word_spacing", &Problem::NotFinite)
        );
    }
}

/// A box that takes more work than allowed is an error of its own, with the
/// limit, from `build` and `measure_text` alike; and the same box takes the
/// same work every time.
#[test]
fn too_much_layout_work_is_a_typed_error() {
    let with = |text_work| Limits {
        text_work,
        ..Limits::default()
    };
    let error = built_with(styles(), &with(10)).unwrap_err();
    assert_eq!(error.field, "steps[0].text");
    assert_eq!(error.problem, Problem::TooMuchWork { limit: 10 });
    assert_eq!(
        error.to_string(),
        "steps[0].text: takes more than the limit of 10 steps to lay out"
    );
    let resources = Resources::fonts(collection());
    let error = measure_text(&styles(), &resources, &with(10)).unwrap_err();
    assert_eq!(error.problem, Problem::TooMuchWork { limit: 10 });

    // The least that is enough is so again, and one less never is.
    let fits = |work| measure_text(&styles(), &resources, &with(work)).is_ok();
    let (mut low, mut high) = (10, 1 << 20);
    assert!(fits(high));
    while high - low > 1 {
        let middle = (low + high) / 2;
        if fits(middle) {
            high = middle
        } else {
            low = middle
        }
    }
    assert!(fits(high) && !fits(high - 1), "{high}");
}

/// The default work is enough for the longest text the default limits allow,
/// in as many spans as they allow, one word to a line.
#[test]
fn the_default_work_is_enough_for_the_default_text() {
    let limits = Limits::default();
    let mut text = narrow("", 30.0);
    text.spans = (0..limits.spans)
        .map(|i| TextSpan {
            white_space: Some([WhiteSpace::NoWrap, WhiteSpace::PreWrap][i % 2]),
            ..TextSpan::new(
                "ab ab ab a"
                    .chars()
                    .take(limits.text / limits.spans)
                    .collect::<String>(),
            )
        })
        .collect();
    let metrics = measure_text(&text, &Resources::fonts(collection()), &limits).expect("fits");
    assert!(metrics.lines.len() > 1000);
}
