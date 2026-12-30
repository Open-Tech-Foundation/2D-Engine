//! The letter spacing a glyph run records (D-121): kept, stored and read back
//! apart from the positions that already hold it.

use otf_2d_engine_geom::{Affine, Rect};
use otf_2d_engine_scene::{
    DrawItem, EncodeError, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, ResolveParams,
    Resolver, Scene, SceneBuilder, SceneDecodeError, TextRun,
};

const FONT: FontRef = FontRef::new(0);
const GLYPHS: [Glyph; 2] = [Glyph::new(1, 0.0, 0.0), Glyph::new(2, 7.5, 0.0)];

/// One run for each of `spacings`.
fn runs(spacings: &[Option<f32>]) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.add_font(FONT, FontIdentity::new(1, 0)).unwrap();
    for &letter_spacing in spacings {
        sb.draw_text_run(&TextRun {
            letter_spacing,
            ..TextRun::new(FONT, 10.0, &Paint::hex(0x000000ff), &GLYPHS)
        })
        .unwrap();
    }
    sb.finish().unwrap();
    scene
}

/// What the vector interface gives for each run, with its positions as drawn.
fn read(scene: &Scene) -> Vec<Option<f32>> {
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0));
    resolver
        .resolve(scene, &params)
        .items()
        .map(|item| {
            let DrawItem::Glyphs { run, .. } = item else {
                panic!("{item:?}")
            };
            assert!(run.glyphs().eq(GLYPHS), "the spacing moved a glyph");
            run.letter_spacing()
        })
        .collect()
}

#[test]
fn a_run_keeps_its_letter_spacing_apart_from_its_positions() {
    // Loosened, tightened, none, and not said, which is not none.
    let spacings = [Some(1.25), Some(-0.5), Some(0.0), None];
    let scene = runs(&spacings);
    assert_eq!(read(&scene), spacings);
    let stored = Scene::from_bytes(&scene.to_bytes()).unwrap();
    assert_eq!(read(&stored), spacings);
}

#[test]
fn a_run_that_says_nothing_of_letter_spacing_has_it_unknown() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.add_font(FONT, FontIdentity::new(1, 0)).unwrap();
    let paint = Paint::hex(0x000000ff);
    sb.draw_text_run(&TextRun::new(FONT, 10.0, &paint, &GLYPHS))
        .unwrap();
    sb.draw_glyphs(
        FONT,
        10.0,
        Affine::IDENTITY,
        &paint,
        &GLYPHS,
        GlyphOptions::default(),
        None,
    )
    .unwrap();
    sb.finish().unwrap();
    assert_eq!(read(&scene), [None, None]);
}

#[test]
fn runs_that_differ_in_letter_spacing_are_not_equal() {
    let scene = runs(&[Some(1.0), Some(1.0), Some(0.0), None]);
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0));
    let resolved = resolver.resolve(&scene, &params);
    let views: Vec<_> = resolved
        .items()
        .filter_map(|item| match item {
            DrawItem::Glyphs { run, .. } => Some(run),
            _ => None,
        })
        .collect();
    assert_eq!(views[0], views[1]);
    assert_ne!(views[1], views[2]);
    assert_ne!(views[2], views[3]);
}

#[test]
fn a_letter_spacing_that_is_not_finite_is_refused() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.add_font(FONT, FontIdentity::new(1, 0)).unwrap();
    let paint = Paint::hex(0x000000ff);
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let run = TextRun {
            letter_spacing: Some(bad),
            ..TextRun::new(FONT, 10.0, &paint, &GLYPHS)
        };
        assert_eq!(sb.draw_text_run(&run), Err(EncodeError::InvalidGlyphRun));
    }
    sb.finish().unwrap();
    assert!(scene.glyph_runs().is_empty() && scene.tags().is_empty());
}

/// Stored bytes that say something no builder writes.
#[test]
fn a_stored_letter_spacing_is_checked() {
    let bytes = runs(&[Some(1.234_567)]).to_bytes();
    let spacing = 1.234_567f32.to_ne_bytes();
    let at = bytes.windows(4).position(|w| w == spacing).unwrap();
    let with = |spacing: f32, known: u32| {
        let mut bytes = bytes.clone();
        bytes[at..at + 4].copy_from_slice(&spacing.to_ne_bytes());
        bytes[at + 4..at + 8].copy_from_slice(&known.to_ne_bytes());
        Scene::from_bytes(&bytes)
    };
    assert_eq!(read(&with(2.0, 1).unwrap()), [Some(2.0)]);
    assert_eq!(read(&with(0.0, 0).unwrap()), [None]);
    for (spacing, known) in [(f32::NAN, 1), (f32::INFINITY, 1), (2.0, 0), (f32::NAN, 0)] {
        assert!(
            matches!(
                with(spacing, known),
                Err(SceneDecodeError::InvalidValue { .. })
            ),
            "{spacing}, {known}"
        );
    }
    assert!(with(2.0, 2).is_err());
}
