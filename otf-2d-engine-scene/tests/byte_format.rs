//! The scene byte format, pinned byte for byte.
//!
//! The round-trip tests prove that `from_bytes` reads what `to_bytes` writes;
//! they would still pass if both changed together. This compares the bytes
//! of a scene that fills all 24 buffers against a recorded fixture, so a
//! change to how records are encoded cannot pass unnoticed: it has to bump
//! `VERSION` and re-record on purpose (`OTF_BLESS_FORMAT=1`).
//!
//! The format is host byte order, so the fixture is the little-endian one and
//! the test runs on little-endian hosts.

#![cfg(target_endian = "little")]

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, CornerRadii, Path, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    BoxShadow, Cap, ColorStop, ContentTag, Dash, DrawOptions, DropShadow, Extend, FillRule,
    FontIdentity, FontRef, Glyph, GlyphOptions, ImageRef, Join, LayerOptions, MaskKind, NO_REF,
    NodeHash, NodeId, OverprintMode, Paint, PaintColor, Sampling, Scene, SceneBuilder,
    SceneDecodeError, SceneUnit, SourceText, StrokeStyle, TextRenderMode, TextRun, Tiling,
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/scene-le.bin");
const HEADER_COUNTS_AT: usize = 24;
const BUFFER_COUNT: usize = 27;

fn wave() -> Path {
    let mut b = PathBuilder::new();
    b.move_to(Point::new(0.0, 10.0));
    b.quad_to(Point::new(10.0, 0.0), Point::new(20.0, 10.0));
    b.curve_to(
        Point::new(25.0, 20.0),
        Point::new(35.0, 0.0),
        Point::new(40.0, 10.0),
    );
    b.line_to(Point::new(40.0, 30.0));
    b.close();
    b.finish()
}

/// Every buffer gets at least one element: paths, verbs, transforms, solid
/// and gradient paints, stops and their runs, a dashed stroke, a glyph run
/// with variations, source text and clusters, layers, a node, CMYK and spot
/// print colours, and content tags.
fn every_buffer() -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let node = scene.encode_push_node(NodeId(42), NO_REF);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        let gold = sb.spot("Gold").unwrap();
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(200, 30, 40, 128)),
                ColorStop::new(0.4, Cmyk::new(0.1, 0.2, 0.3, 0.4).with_alpha(0.5)),
                ColorStop::new(
                    1.0,
                    PaintColor::Spot {
                        spot: gold,
                        tint: 0.7,
                        alternate: ProcessColor::Rgb(Color::BLACK),
                    },
                ),
            ])
            .unwrap();
        let radial = Paint::RadialGradient {
            center: Point::new(20.0, 20.0),
            radius: 15.0,
            focal: Some(Point::new(18.0, 17.0)),
            stops,
            extend: Extend::Repeat,
        };
        sb.push_tag(
            &ContentTag::role("Figure")
                .with_alt("A wave")
                .with_id("w1")
                .with_lang("ta-IN"),
        )
        .unwrap();
        sb.push_layer(
            BlendMode::SrcOver,
            0.75,
            Affine::IDENTITY,
            Some(
                &PathBuilder::new()
                    .rect(Rect::new(0.0, 0.0, 90.0, 90.0))
                    .build(),
            ),
        )
        .unwrap();
        sb.fill_with(
            FillRule::NonZero,
            Affine::translate(Vec2::new(3.0, 4.0)),
            &Paint::solid(Cmyk::new(0.0, 0.5, 1.0, 0.0)),
            &wave(),
            &DrawOptions::overprint(OverprintMode::Nonzero),
        )
        .unwrap();
        sb.stroke_with(
            &StrokeStyle {
                width: 3.0,
                join: Join::Bevel,
                start_cap: Cap::Square,
                end_cap: Cap::Round,
                dash: Some(Dash::new(&[3.0, 2.0, 1.0, 2.0, 0.5], 1.0)),
            },
            Affine::rotate(0.2),
            &radial,
            &wave(),
            &DrawOptions::default(),
        )
        .unwrap();
        let variations = sb.intern_variations(&[400.0, 87.5]).unwrap();
        sb.add_font(FontRef::new(3), FontIdentity::new(0x0123_4567_89ab_cdef, 2))
            .unwrap();
        sb.draw_glyphs_with(
            FontRef::new(3),
            11.5,
            Affine::translate(Vec2::new(10.0, 60.0)),
            &Paint::Solid(PaintColor::Spot {
                spot: gold,
                tint: 1.0,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.2, 0.9, 0.1)),
            }),
            &[
                Glyph::new(10, 0.0, 0.0),
                Glyph::new(11, 6.5, 0.0),
                Glyph::new(12, 12.0, 0.25),
            ],
            GlyphOptions {
                synthetic_bold: 0.02,
                synthetic_skew: 0.2,
                variations,
                ..GlyphOptions::default()
            },
            Some(SourceText::with_clusters("தமிழ்", &[0, 3, 9])),
            &DrawOptions::default(),
        )
        .unwrap();
        // Text that strokes and clips, and what it clips (D-106).
        sb.draw_text_run(&TextRun {
            transform: Affine::scale(1.5),
            letter_spacing: Some(0.9),
            mode: TextRenderMode::StrokeClip,
            stroke: Some((&StrokeStyle::new(0.75), &Paint::hex(0x10203040))),
            ..TextRun::new(
                FontRef::new(3),
                9.0,
                &Paint::hex(0x000000ff),
                &[Glyph::new(13, 1.0, 2.0)],
            )
        })
        .unwrap();
        sb.push_text_clip().unwrap();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &radial, &wave())
            .unwrap();
        sb.pop_layer().unwrap();
        sb.draw_image(
            ImageRef::new(5),
            Affine::scale(32.0),
            Sampling::Nearest,
            0.9,
        )
        .unwrap();
        sb.box_shadow(
            &BoxShadow {
                offset: Vec2::new(1.5, 4.0),
                blur: 6.0,
                spread: -1.25,
                inset: true,
                ..BoxShadow::new(
                    Rect::new(2.0, 3.0, 50.0, 40.0),
                    CornerRadii::from_array([4.0, 6.5, 3.0, 0.25, 0.0, 0.0, 12.0, 7.75]),
                )
            },
            Affine::translate(Vec2::new(5.0, 7.0)),
            Color::from_srgb8(0, 0, 0, 26).into(),
        )
        .unwrap();
        sb.push_pattern(&Tiling {
            rect: Rect::new(-1.0, 0.5, 7.0, 6.5),
            x_step: 8.0,
            y_step: 9.25,
            uncolored: true,
        })
        .unwrap();
        let blot = PathBuilder::new()
            .rect(Rect::new(1.0, 1.0, 3.0, 4.0))
            .build();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &blot,
        )
        .unwrap();
        let hatch = Paint::Pattern {
            pattern: sb.pop_pattern().unwrap(),
            transform: sb.intern_transform(Affine::rotate(0.5)).unwrap(),
            color: Some(PaintColor::Spot {
                spot: gold,
                tint: 0.5,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.2, 0.6, 0.0)),
            }),
        };
        sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &hatch, &blot)
            .unwrap();
        sb.push_mask(MaskKind::Luminosity).unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0xffffff80),
            &blot,
        )
        .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
        let shadow = DropShadow {
            offset: Vec2::new(3.0, -4.5),
            sigma: 2.5,
            color: PaintColor::Spot {
                spot: gold,
                tint: 0.75,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.2, 0.6, 0.0)),
            },
        };
        sb.push_layer_with_shadows(
            &LayerOptions::default(),
            &[shadow, DropShadow::new(Color::BLACK)],
            Affine::rotate(0.25),
            None,
        )
        .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x204060ff),
            &blot,
        )
        .unwrap();
        sb.pop_layer().unwrap();
        sb.pop_tag().unwrap();
        sb.finish().unwrap();
    }
    scene.encode_pop_node(node, NodeHash(0x0123_4567_89ab_cdef));
    scene
}

#[test]
fn the_fixture_scene_fills_every_buffer() {
    let bytes = every_buffer().to_bytes();
    for index in 0..BUFFER_COUNT {
        let at = HEADER_COUNTS_AT + index * 8;
        let count = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        assert!(
            count > 0,
            "buffer {index} is empty, so its encoding is untested"
        );
    }
}

#[test]
fn bytes_match_the_recorded_fixture() {
    let bytes = every_buffer().to_bytes();
    if std::env::var_os("OTF_BLESS_FORMAT").is_some() {
        std::fs::write(FIXTURE, &bytes).expect("write fixture");
        return;
    }
    let recorded = std::fs::read(FIXTURE).expect("fixture missing: run with OTF_BLESS_FORMAT=1");
    assert_eq!(bytes.len(), recorded.len(), "serialised length changed");
    if let Some(at) = bytes.iter().zip(&recorded).position(|(a, b)| a != b) {
        panic!(
            "byte {at} differs: {:#04x}, recorded {:#04x}",
            bytes[at], recorded[at]
        );
    }
}

/// Stored bytes are a cache, never migrated: a scene kept by 0.7.0, whose
/// box shadows had one radius a corner and whose text had no letter spacing,
/// is refused by its version, before
/// any record is read, and its producer encodes it again.
#[test]
fn a_scene_stored_by_an_older_release_is_refused() {
    let stored = include_bytes!("fixtures/scene-0.7.0-le.bin");
    let current = every_buffer().to_bytes();
    let version = |bytes: &[u8]| u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    assert_eq!(version(stored), 8);
    assert!(version(&current) > 8);
    assert_eq!(
        Scene::from_bytes(stored).err(),
        Some(SceneDecodeError::UnsupportedVersion {
            found: 8,
            expected: version(&current),
        })
    );
    // Nor does claiming the new version make the old records readable.
    let mut relabelled = stored.to_vec();
    relabelled[8..12].copy_from_slice(&current[8..12]);
    assert!(matches!(
        Scene::from_bytes(&relabelled),
        Err(SceneDecodeError::LayoutMismatch { .. })
    ));
}

#[test]
fn the_fixture_decodes_to_the_same_scene() {
    let recorded = std::fs::read(FIXTURE).expect("fixture");
    let decoded = Scene::from_bytes(&recorded).expect("decode");
    assert_eq!(decoded.content_hash(), every_buffer().content_hash());
    assert_eq!(decoded.to_bytes(), recorded);
}
