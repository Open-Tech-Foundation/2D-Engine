//! Data the scene carries for vector writers and the raster path must ignore:
//! source text (TV.6), print colours and overprint (TV.7), content tags
//! (TV.8). Each pair of scenes here differs only in that data, and must
//! render to the same bytes with the same statistics.
//!
//! Glyph runs are drawn (T4.2) in a real test font, so source text is
//! checked against glyphs that actually reach the pixels.

use otf_2d_engine_color::{Cmyk, CmykConversion, CmykTableError, Color, ColorSpace, ProcessColor};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderError, RenderParams, RenderStats};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    ColorStop, ContentTag, DrawOptions, Extend, FillRule, FontRef, Glyph, GlyphOptions,
    OverprintMode, Paint, PaintColor, Scene, SceneBuilder, SourceText, StrokeStyle,
};

const SIZE: u32 = 64;

fn render(build: impl FnOnce(&mut SceneBuilder<'_>)) -> (Vec<u8>, RenderStats) {
    render_with(None, build).expect("render")
}

fn render_with(
    cmyk: Option<&CmykConversion<'_>>,
    build: impl FnOnce(&mut SceneBuilder<'_>),
) -> Result<(Vec<u8>, RenderStats), RenderError> {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    params.cmyk = cmyk;
    let fonts = [otf_2d_engine_cpu::otf_fonts_core::Font::from_bytes(
        otf_2d_engine_testing::fonts::bytes(otf_2d_engine_testing::fonts::TRUETYPE_VARIABLE),
        0,
    )
    .expect("test font")];
    params.fonts = Some(&fonts);
    let mut stats = CpuRenderer::new().render(&scene, &mut pixmap.as_target(), &params)?;
    // Memory differs by the size of the carried data; that is not output.
    stats.peak_memory = 0;
    Ok((pixmap.into_data(), stats))
}

fn at(data: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// Shapes around the carried data, so a difference would have something to
/// disturb.
fn surroundings(sb: &mut SceneBuilder<'_>) {
    let disc = PathBuilder::new()
        .circle(Point::new(32.0, 32.0), 20.0)
        .build();
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x204080ff),
        &disc,
    )
    .unwrap();
    let bar = PathBuilder::new()
        .rect(Rect::new(4.0, 40.0, 60.0, 48.0))
        .build();
    sb.stroke(
        &StrokeStyle::new(3.0),
        Affine::IDENTITY,
        &Paint::hex(0xc04020ff),
        &bar,
    )
    .unwrap();
}

fn run(sb: &mut SceneBuilder<'_>, text: Option<SourceText<'_>>) {
    let font = otf_2d_engine_cpu::otf_fonts_core::Font::from_bytes(
        otf_2d_engine_testing::fonts::bytes(otf_2d_engine_testing::fonts::TRUETYPE_VARIABLE),
        0,
    )
    .expect("test font");
    sb.add_font(
        FontRef::new(0),
        otf_2d_engine_scene::FontIdentity::new(font.fingerprint(), font.index()),
    )
    .unwrap();
    let glyphs = [
        Glyph::new(3, 0.0, 0.0),
        Glyph::new(7, 9.0, 0.0),
        Glyph::new(4, 17.0, 0.0),
    ];
    sb.draw_glyphs(
        FontRef::new(0),
        14.0,
        Affine::translate(Vec2::new(8.0, 20.0)),
        &Paint::Solid(Color::BLACK.into()),
        &glyphs,
        GlyphOptions::default(),
        text,
    )
    .unwrap();
}

#[test]
fn source_text_does_not_change_a_byte() {
    let plain = render(|sb| {
        surroundings(sb);
        run(sb, None);
    });
    let carried = render(|sb| {
        surroundings(sb);
        run(sb, Some(SourceText::with_clusters("நன்றி", &[0, 3, 12])));
    });
    assert!(plain.0 == carried.0, "source text changed the pixels");
    assert_eq!(plain.1, carried.1);
    // The run really drew: the comparison is not between two skipped runs.
    assert_eq!(plain.1.glyphs_rasterized, 3);
    assert_eq!(plain.1.glyphs_skipped, 0);
}

// ------------------------------------------------------------ TV.7

/// A solid square and a gradient bar in `a` and `b`, the colours under test.
fn swatches(sb: &mut SceneBuilder<'_>, a: PaintColor, b: PaintColor, options: &DrawOptions) {
    let square = PathBuilder::new()
        .rect(Rect::new(4.0, 4.0, 28.0, 28.0))
        .build();
    sb.fill_with(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(a),
        &square,
        options,
    )
    .unwrap();
    let ring = PathBuilder::new()
        .circle(Point::new(46.0, 16.0), 10.0)
        .build();
    sb.stroke_with(
        &StrokeStyle::new(4.0),
        Affine::IDENTITY,
        &Paint::Solid(b),
        &ring,
        options,
    )
    .unwrap();
    let stops = sb
        .intern_stops(&[ColorStop::new(0.0, a), ColorStop::new(1.0, b)])
        .unwrap();
    let bar = PathBuilder::new()
        .rect(Rect::new(4.0, 36.0, 60.0, 60.0))
        .build();
    let gradient = Paint::LinearGradient {
        start: Point::new(4.0, 0.0),
        end: Point::new(60.0, 0.0),
        stops,
        extend: Extend::Pad,
    };
    sb.fill_with(
        FillRule::NonZero,
        Affine::IDENTITY,
        &gradient,
        &bar,
        options,
    )
    .unwrap();
}

#[test]
fn overprint_does_not_change_a_byte() {
    let a = PaintColor::from(Cmyk::new(0.0, 0.0, 1.0, 0.0));
    let b = PaintColor::from(Cmyk::new(1.0, 0.2, 0.0, 0.1).with_alpha(0.7));
    let plain = render(|sb| swatches(sb, a, b, &DrawOptions::default()));
    for mode in [OverprintMode::Standard, OverprintMode::Nonzero] {
        let overprinted = render(|sb| swatches(sb, a, b, &DrawOptions::overprint(mode)));
        assert!(plain.0 == overprinted.0, "{mode:?} changed the pixels");
        assert_eq!(plain.1, overprinted.1);
    }
}

#[test]
fn a_spot_renders_as_its_alternate() {
    for alternate in [
        ProcessColor::Rgb(Color::from_srgb8(206, 68, 44, 255)),
        ProcessColor::Rgb(Color::from_rgba_f32_in(
            0.2,
            0.6,
            0.1,
            0.6,
            ColorSpace::DisplayP3,
        )),
        ProcessColor::Cmyk(Cmyk::new(0.0, 0.85, 0.9, 0.05)),
        ProcessColor::Cmyk(Cmyk::new(0.6, 0.0, 0.3, 0.0).with_alpha(0.5)),
    ] {
        let plain = PaintColor::Process(alternate);
        let other = PaintColor::from(Cmyk::new(0.2, 0.2, 0.0, 0.0));
        let direct = render(|sb| swatches(sb, plain, other, &DrawOptions::default()));
        let spotted = render(|sb| {
            let spot = sb.spot("PANTONE 185 C").unwrap();
            let color = PaintColor::Spot {
                spot,
                tint: 0.4,
                alternate,
            };
            swatches(sb, color, other, &DrawOptions::default());
        });
        assert!(
            direct.0 == spotted.0,
            "spot with {alternate:?} differs from its alternate"
        );
    }
}

#[test]
fn cmyk_renders_through_the_naive_formula() {
    // Anchors: process red, and 50% black, which the formula makes the
    // encoded grey 0.5 — byte 128.
    let image = render(|sb| {
        let red = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 32.0, 32.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::solid(Cmyk::new(0.0, 1.0, 1.0, 0.0)),
            &red,
        )
        .unwrap();
        let grey = PathBuilder::new()
            .rect(Rect::new(32.0, 0.0, 64.0, 32.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::solid(Cmyk::new(0.0, 0.0, 0.0, 0.5)),
            &grey,
        )
        .unwrap();
    });
    assert_eq!(at(&image.0, 10, 10), [255, 0, 0, 255]);
    assert_eq!(at(&image.0, 40, 10), [128, 128, 128, 255]);

    // And everywhere: a CMYK scene draws exactly what its naive RGB does.
    let a = Cmyk::new(0.1, 0.7, 0.33, 0.05).with_alpha(0.9);
    let b = Cmyk::new(0.9, 0.0, 0.6, 0.4);
    let cmyk = render(|sb| swatches(sb, a.into(), b.into(), &DrawOptions::default()));
    let rgb = render(|sb| {
        swatches(
            sb,
            a.to_srgb_naive().into(),
            b.to_srgb_naive().into(),
            &DrawOptions::default(),
        )
    });
    assert!(cmyk.0 == rgb.0, "CMYK and its naive RGB differ");
}

/// A grid-5 table sampling `f` at every node.
fn table(f: impl Fn([f32; 4]) -> [f32; 3]) -> Vec<[f32; 3]> {
    let at = |i: usize| i as f32 / 4.0;
    let mut out = Vec::new();
    for c in 0..5 {
        for m in 0..5 {
            for y in 0..5 {
                for k in 0..5 {
                    out.push(f([at(c), at(m), at(y), at(k)]));
                }
            }
        }
    }
    out
}

#[test]
fn a_table_of_the_naive_formula_renders_like_no_table() {
    let naive = table(|[c, m, y, k]| {
        let ink = |v: f32| otf_2d_engine_color::srgb_to_linear((1.0 - v) * (1.0 - k));
        [ink(c), ink(m), ink(y)]
    });
    let conversion = CmykConversion {
        grid: 5,
        space: ColorSpace::Srgb,
        table: &naive,
    };
    // On grid nodes interpolation returns the node itself.
    let a = Cmyk::new(0.25, 0.75, 0.0, 0.5);
    let b = Cmyk::new(1.0, 0.5, 0.25, 0.0).with_alpha(0.6);
    let without = render(|sb| swatches(sb, a.into(), b.into(), &DrawOptions::default()));
    let with = render_with(Some(&conversion), |sb| {
        swatches(sb, a.into(), b.into(), &DrawOptions::default())
    })
    .unwrap();
    assert!(
        without.0 == with.0,
        "the naive table renders differently from no table"
    );
}

#[test]
fn a_caller_table_is_honoured_over_the_default() {
    // Everything converts to pure green, whatever the ink.
    let green = table(|_| [0.0, 1.0, 0.0]);
    let conversion = CmykConversion {
        grid: 5,
        space: ColorSpace::Srgb,
        table: &green,
    };
    let image = render_with(Some(&conversion), |sb| {
        let square = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 64.0, 64.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::solid(Cmyk::new(0.0, 1.0, 1.0, 0.0)),
            &square,
        )
        .unwrap();
    })
    .unwrap();
    assert_eq!(at(&image.0, 30, 30), [0, 255, 0, 255]);
    // RGB never goes through the table.
    let rgb = render_with(Some(&conversion), |sb| {
        let square = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 64.0, 64.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0xff0000ff),
            &square,
        )
        .unwrap();
    })
    .unwrap();
    assert_eq!(at(&rgb.0, 30, 30), [255, 0, 0, 255]);
}

#[test]
fn a_malformed_table_is_an_error_before_anything_is_drawn() {
    let short = table(|_| [0.0; 3]);
    let mut non_finite = short.clone();
    non_finite[17][2] = f32::NAN;
    let cases = [
        (
            CmykConversion {
                grid: 4,
                space: ColorSpace::Srgb,
                table: &short,
            },
            CmykTableError::WrongLength {
                expected: 256,
                found: 625,
            },
        ),
        (
            CmykConversion {
                grid: 1,
                space: ColorSpace::Srgb,
                table: &short[..1],
            },
            CmykTableError::GridTooSmall { grid: 1 },
        ),
        (
            CmykConversion {
                grid: 5,
                space: ColorSpace::Srgb,
                table: &non_finite,
            },
            CmykTableError::NonFinite { index: 17 },
        ),
    ];
    for (conversion, error) in cases {
        let mut scene = Scene::new();
        {
            let mut sb = SceneBuilder::new(&mut scene);
            swatches(
                &mut sb,
                Cmyk::new(0.0, 1.0, 0.0, 0.0).into(),
                Color::BLACK.into(),
                &DrawOptions::default(),
            );
        }
        let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(SIZE, SIZE);
        params.base_color = Color::WHITE;
        params.cmyk = Some(&conversion);
        let result = CpuRenderer::new().render(&scene, &mut pixmap.as_target(), &params);
        assert_eq!(result, Err(RenderError::InvalidCmykTable(error)));
        assert!(
            pixmap.data().iter().all(|&b| b == 0),
            "{error:?}: the target was touched before the table was checked"
        );
    }
}

// ------------------------------------------------------------ TV.8

#[test]
fn content_tags_do_not_change_a_byte_or_a_statistic() {
    let draw = |sb: &mut SceneBuilder<'_>, tagged: bool| {
        let a = PaintColor::from(Color::from_srgb8(206, 68, 44, 255));
        let b = PaintColor::from(Cmyk::new(0.9, 0.0, 0.6, 0.4));
        if tagged {
            sb.push_tag(&ContentTag::role("Document").with_lang("ta-IN"))
                .unwrap();
            sb.push_tag(&ContentTag::role("Figure").with_alt(""))
                .unwrap();
        }
        swatches(sb, a, b, &DrawOptions::default());
        if tagged {
            sb.pop_tag().unwrap();
            // A tag around nothing.
            sb.push_tag(&ContentTag::id("empty")).unwrap();
            sb.pop_tag().unwrap();
            sb.pop_tag().unwrap();
        }
    };
    let plain = render(|sb| draw(sb, false));
    let tagged = render(|sb| draw(sb, true));
    assert!(plain.0 == tagged.0, "tags changed the pixels");
    assert_eq!(plain.1, tagged.1, "tags changed the render statistics");
}
