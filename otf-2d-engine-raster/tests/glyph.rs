//! T4.1: glyph outlines through `otf-fonts-core` (D-91).

use otf_2d_engine_geom::{Affine, PathBuilder, PathEl, Point};
use otf_2d_engine_raster::otf_fonts_core::{Font, PathCommand, Tag, Variations};
use otf_2d_engine_raster::{FontRegistry, GlyphError, GlyphOutlines};
use otf_2d_engine_scene::FontRef;
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::reach::Reach;
use proptest::prelude::*;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

fn font(name: &str) -> Font {
    Font::from_bytes(fonts::bytes(name), 0).expect("test font loads")
}

/// `otf-fonts`' own commands for `glyph`, at the font's units per em.
fn reference(font: &Font, variations: &Variations, glyph: u32) -> Option<Vec<PathCommand>> {
    let upem = f32::from(font.info().units_per_em);
    let instance = font.instance(upem, variations).expect("instance");
    instance.path(glyph.into()).ok().map(|path| path.commands)
}

/// Our outline as the same commands, read back from the built path.
fn ours(outlines: &GlyphOutlines, glyph: u32) -> Option<Vec<PathCommand>> {
    let mut builder = PathBuilder::new();
    if !outlines
        .outline(glyph, Affine::IDENTITY, &mut builder)
        .expect("outline")
    {
        return None;
    }
    let path = builder.build();
    let f = |p: Point| (p.x as f32, p.y as f32);
    Some(
        path.elements()
            .map(|el| match el {
                PathEl::MoveTo(p) => {
                    let (x, y) = f(p);
                    PathCommand::MoveTo(x, y)
                }
                PathEl::LineTo(p) => {
                    let (x, y) = f(p);
                    PathCommand::LineTo(x, y)
                }
                PathEl::QuadTo(c, p) => {
                    let ((cx, cy), (x, y)) = (f(c), f(p));
                    PathCommand::QuadTo(cx, cy, x, y)
                }
                PathEl::CurveTo(c0, c1, p) => {
                    let ((ax, ay), (bx, by), (x, y)) = (f(c0), f(c1), f(p));
                    PathCommand::CurveTo(ax, ay, bx, by, x, y)
                }
                PathEl::ClosePath => PathCommand::Close,
            })
            .collect(),
    )
}

/// Every glyph of `font` at `coords` matches `otf-fonts` command for command.
fn assert_every_glyph_matches(name: &str, coords: &[f32]) -> usize {
    let font = font(name);
    let outlines = GlyphOutlines::new(&font, coords).expect("resolve");
    let variations = Variations::from_coordinates(&font, coords).expect("coords");
    let count = font.info().glyph_count;
    let mut drawn = 0;
    for glyph in 0..count {
        let expected = reference(&font, &variations, glyph);
        let got = ours(&outlines, glyph);
        assert_eq!(got, expected, "{name} glyph {glyph} at {coords:?}");
        drawn += usize::from(got.is_some_and(|c| !c.is_empty()));
    }
    assert!(drawn > 10, "{name}: only {drawn} glyphs had outlines");
    drawn
}

#[test]
fn truetype_outlines_match_otf_fonts_exactly() {
    assert_every_glyph_matches(fonts::TRUETYPE_VARIABLE, &[]);
}

#[test]
fn cff_outlines_match_otf_fonts_exactly() {
    assert_every_glyph_matches(fonts::CFF, &[]);
}

#[test]
fn cff2_outlines_match_otf_fonts_exactly() {
    assert_every_glyph_matches(fonts::CFF2_VARIABLE, &[]);
}

#[test]
fn variations_move_outlines_and_match_otf_fonts() {
    // NotoSansVF: wght then wdth, in fvar order (D-90).
    assert_every_glyph_matches(fonts::TRUETYPE_VARIABLE, &[900.0, 75.0]);
    assert_every_glyph_matches(fonts::TRUETYPE_VARIABLE, &[100.0]);
    assert_every_glyph_matches(fonts::CFF2_VARIABLE, &[800.0]);

    // And they do move: a bold glyph differs from the default instance.
    let font = font(fonts::TRUETYPE_VARIABLE);
    let glyph = font.glyph_id('a').expect("has a").0;
    let regular = ours(&GlyphOutlines::new(&font, &[]).unwrap(), glyph);
    let bold = ours(&GlyphOutlines::new(&font, &[900.0]).unwrap(), glyph);
    assert_ne!(regular, bold);
    // Values are by position, not by tag: wght is the first axis.
    let by_tag = Variations::new().set(Tag::new(b"wght"), 900.0);
    assert_eq!(bold, reference(&font, &by_tag, glyph));
}

#[test]
fn missing_axes_take_their_defaults() {
    let font = font(fonts::TRUETYPE_VARIABLE);
    let glyph = font.glyph_id('a').unwrap().0;
    let none = ours(&GlyphOutlines::new(&font, &[]).unwrap(), glyph);
    let defaults = ours(&GlyphOutlines::new(&font, &[400.0, 100.0]).unwrap(), glyph);
    assert_eq!(none, defaults);
    let thin = ours(&GlyphOutlines::new(&font, &[100.0]).unwrap(), glyph);
    assert_ne!(none, thin);
}

#[test]
fn bad_variation_values_are_errors() {
    let font = font(fonts::TRUETYPE_VARIABLE);
    assert_eq!(
        GlyphOutlines::new(&font, &[400.0, 100.0, 1.0]).unwrap_err(),
        GlyphError::TooManyCoordinates { given: 3, axes: 2 }
    );
    assert_eq!(
        GlyphOutlines::new(&font, &[400.0, f32::NAN]).unwrap_err(),
        GlyphError::InvalidCoordinate { index: 1 }
    );
    let static_font = self::font(fonts::CFF);
    assert_eq!(
        GlyphOutlines::new(&static_font, &[400.0]).unwrap_err(),
        GlyphError::TooManyCoordinates { given: 1, axes: 0 }
    );
    assert_eq!(
        GlyphOutlines::new(&static_font, &[f32::INFINITY]).unwrap_err(),
        GlyphError::InvalidCoordinate { index: 0 }
    );
}

#[test]
fn a_glyph_without_an_outline_draws_nothing() {
    let font = font(fonts::CFF);
    let outlines = GlyphOutlines::new(&font, &[]).unwrap();
    let mut builder = PathBuilder::new();
    for glyph in [font.info().glyph_count, u32::MAX] {
        assert_eq!(
            outlines.outline(glyph, Affine::IDENTITY, &mut builder),
            Ok(false),
            "glyph {glyph}"
        );
    }
    assert!(builder.is_empty());
}

#[test]
fn a_space_is_drawn_and_empty() {
    let font = font(fonts::TRUETYPE_VARIABLE);
    let space = font.glyph_id(' ').expect("has a space").0;
    let outlines = GlyphOutlines::new(&font, &[]).unwrap();
    let mut builder = PathBuilder::new();
    assert_eq!(
        outlines.outline(space, Affine::IDENTITY, &mut builder),
        Ok(true)
    );
    assert!(builder.is_empty());
}

#[test]
fn glyph_transform_scales_to_size_and_flips_y() {
    let font = font(fonts::TRUETYPE_VARIABLE);
    let outlines = GlyphOutlines::new(&font, &[]).unwrap();
    let upem = f64::from(outlines.units_per_em());
    assert_eq!(upem, f64::from(font.info().units_per_em));
    let t = outlines.glyph_transform(32.0, Point::new(10.0, 50.0));
    assert_eq!(t * Point::new(0.0, 0.0), Point::new(10.0, 50.0));
    assert_eq!(t * Point::new(upem, upem), Point::new(42.0, 18.0));

    // An outline drawn through it sits above the baseline, inside one em.
    let glyph = font.glyph_id('H').unwrap().0;
    let mut builder = PathBuilder::new();
    assert!(outlines.outline(glyph, t, &mut builder).unwrap());
    let bounds = builder.build().control_bounds();
    assert!(
        bounds.y1 <= 50.0 + 1e-9 && bounds.y0 >= 50.0 - 32.0,
        "{bounds:?}"
    );
    assert!(bounds.x0 >= 10.0 && bounds.x1 <= 42.0, "{bounds:?}");
}

#[test]
fn registries_index_by_handle() {
    let fonts = vec![font(fonts::CFF), font(fonts::CFF2_VARIABLE)];
    let second = fonts.font(FontRef::new(1)).expect("second font");
    assert_eq!(second.data().len(), fonts[1].data().len());
    assert!(fonts.font(FontRef::new(2)).is_none());
    assert!(fonts.font(FontRef::NONE).is_none());
    let array = [font(fonts::CFF)];
    assert!(array.font(FontRef::new(0)).is_some());
    assert!(fonts.as_slice().font(FontRef::new(0)).is_some());
}

#[test]
fn extraction_into_a_reused_builder_allocates_nothing() {
    for name in [fonts::TRUETYPE_VARIABLE, fonts::CFF, fonts::CFF2_VARIABLE] {
        let font = font(name);
        let coords: &[f32] = if name == fonts::TRUETYPE_VARIABLE {
            &[700.0, 80.0]
        } else {
            &[]
        };
        let outlines = GlyphOutlines::new(&font, coords).unwrap();
        let glyphs: Vec<u32> = font.chars().map(|(_, g)| g.0).take(40).collect();
        let t = outlines.glyph_transform(24.0, Point::new(5.0, 30.0));
        let mut builder = PathBuilder::new();
        let run = |builder: &mut PathBuilder| {
            for &g in &glyphs {
                builder.reset();
                outlines.outline(g, t, builder).unwrap();
            }
        };
        let ((), first) = measure(|| run(&mut builder));
        assert!(
            first.acquisitions() > 0,
            "the counting allocator is not installed"
        );
        let ((), second) = measure(|| run(&mut builder));
        assert_eq!(
            second.acquisitions(),
            0,
            "I-9: {name}: steady-state outline extraction allocated ({second:?})"
        );
    }
}

/// I-8: damaged fonts are errors or empty outlines, never panics.
#[test]
fn damaged_fonts_never_panic() {
    let reach = Reach::new("damaged_fonts_never_panic");
    proptest!(ProptestConfig::with_cases(1024), |(
        which in 0usize..3,
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..24),
        cut in proptest::option::weighted(0.25, any::<prop::sample::Index>()),
        coords in proptest::collection::vec(prop_oneof![Just(f32::NAN), -1e6f32..1e6], 0..3),
    )| {
        let name = [fonts::TRUETYPE_VARIABLE, fonts::CFF, fonts::CFF2_VARIABLE][which];
        let mut bytes = fonts::bytes(name).to_vec();
        for (at, value) in edits {
            let i = at.index(bytes.len());
            bytes[i] = value;
        }
        if let Some(cut) = cut {
            bytes.truncate(cut.index(bytes.len()));
        }
        let Ok(font) = Font::from_bytes(bytes.into(), 0) else {
            reach.input(false);
            return Ok(());
        };
        let Ok(outlines) = GlyphOutlines::new(&font, &coords) else {
            reach.input(false);
            return Ok(());
        };
        let mut drew = false;
        let mut builder = PathBuilder::new();
        for glyph in (0..font.info().glyph_count.min(300)).chain([u32::MAX]) {
            builder.reset();
            let outlined = outlines.outline(glyph, Affine::scale(0.01), &mut builder);
            drew |= outlined.is_ok() && !builder.build().is_empty();
        }
        // Reached: it still had an outline to extract.
        reach.input(drew);
    });
    reach.check();
}
