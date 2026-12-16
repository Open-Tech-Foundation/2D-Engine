//! Print colours and overprint carried by the scene (TV.7, D-64, D-76).
//!
//! The scene stores CMYK, spots and overprint exactly as given and hands them
//! back; converting is the raster path's business, at render time.

use otf_2d_engine_color::{Cmyk, Color, ColorSpace, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Rect};
use otf_2d_engine_scene::{
    ColorStop, DrawOptions, EncodeError, Extend, FillRule, FontRef, Glyph, GlyphOptions,
    OverprintMode, Paint, PaintColor, PaintKind, ResolveParams, ResolvedKind, Resolver, Scene,
    SceneBuilder, SceneDecodeError, SpotRef, StrokeStyle,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

fn square() -> Path {
    PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, 10.0, 10.0))
        .build()
}

fn build(f: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(otf_2d_engine_scene::SceneUnit::Point);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        f(&mut sb);
        sb.finish().unwrap();
    }
    // Every check below also holds after a trip through the byte format.
    let decoded = Scene::from_bytes(&scene.to_bytes()).expect("decodes");
    assert_eq!(decoded, scene);
    decoded
}

/// The colours of the solid paints, in draw order.
fn solids(scene: &Scene) -> Vec<PaintColor> {
    scene
        .tags()
        .iter()
        .filter_map(|tag| scene.paints().get(tag.paint as usize))
        .filter_map(|desc| scene.paint_color(desc))
        .collect()
}

#[test]
fn cmyk_spots_tints_and_alternates_read_back_bit_exact() {
    // Values chosen to have no short binary form, so a lossy path shows.
    let cmyk = Cmyk::new(0.1, 0.73, 0.333_333_34, 0.05).with_alpha(0.9);
    let rgb_alt = Color::from_rgba_f32_in(0.7, 0.123_456_79, 0.01, 0.8, ColorSpace::DisplayP3);
    let cmyk_alt = Cmyk::new(0.0, 0.91, 0.85, 0.12);
    let mut spots = [SpotRef::NONE; 2];
    let scene = build(|sb| {
        spots[0] = sb.spot("PANTONE 185 C").unwrap();
        spots[1] = sb.spot("Gold").unwrap();
        let colors: [PaintColor; 4] = [
            cmyk.into(),
            PaintColor::Spot {
                spot: spots[0],
                tint: 0.6,
                alternate: ProcessColor::Rgb(rgb_alt),
            },
            PaintColor::Spot {
                spot: spots[1],
                tint: 0.25,
                alternate: ProcessColor::Cmyk(cmyk_alt),
            },
            Color::from_srgb8(1, 2, 3, 255).into(),
        ];
        for color in colors {
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(color),
                &square(),
            )
            .unwrap();
        }
    });
    let read = solids(&scene);
    assert_eq!(read[0], PaintColor::Process(ProcessColor::Cmyk(cmyk)));
    assert_eq!(
        read[1],
        PaintColor::Spot {
            spot: spots[0],
            tint: 0.6,
            alternate: ProcessColor::Rgb(rgb_alt)
        }
    );
    assert_eq!(
        read[2],
        PaintColor::Spot {
            spot: spots[1],
            tint: 0.25,
            alternate: ProcessColor::Cmyk(cmyk_alt)
        }
    );
    assert_eq!(read[3], PaintColor::from(Color::from_srgb8(1, 2, 3, 255)));
    assert_eq!(scene.spot_name(spots[0]), Some("PANTONE 185 C"));
    assert_eq!(scene.spot_name(spots[1]), Some("Gold"));
    assert_eq!(scene.spot_name(SpotRef::new(7)), None);
}

#[test]
fn gradient_stops_carry_print_colours_too() {
    let a = Cmyk::new(1.0, 0.0, 0.0, 0.0);
    let b = Cmyk::new(0.0, 0.0, 1.0, 0.2).with_alpha(0.5);
    let scene = build(|sb| {
        let gold = sb.spot("Gold").unwrap();
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, a),
                ColorStop::new(
                    0.5,
                    PaintColor::Spot {
                        spot: gold,
                        tint: 1.0,
                        alternate: ProcessColor::Cmyk(b),
                    },
                ),
                ColorStop::new(1.0, Color::WHITE),
            ])
            .unwrap();
        let paint = Paint::LinearGradient {
            start: (0.0, 0.0).into(),
            end: (10.0, 0.0).into(),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &square())
            .unwrap();
    });
    let desc = scene.paints()[0];
    assert_eq!(
        PaintKind::from_u32(desc.kind),
        Some(PaintKind::LinearGradient)
    );
    let colors: Vec<PaintColor> = scene
        .paint_stops(&desc)
        .iter()
        .map(|stop| scene.stop_color(stop))
        .collect();
    assert_eq!(colors[0], PaintColor::from(a));
    assert_eq!(
        colors[1],
        PaintColor::Spot {
            spot: SpotRef::new(0),
            tint: 1.0,
            alternate: ProcessColor::Cmyk(b)
        }
    );
    assert_eq!(colors[2], PaintColor::from(Color::WHITE));
}

#[test]
fn spot_names_intern() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let a = sb.spot("Varnish").unwrap();
    let b = sb.spot("PANTONE 185 C").unwrap();
    assert_eq!(sb.spot("Varnish").unwrap(), a);
    assert_eq!(sb.spot("PANTONE 185 C").unwrap(), b);
    assert_ne!(a, b);
    // Names are compared exactly: case and spacing are part of a separation.
    assert_ne!(sb.spot("varnish").unwrap(), a);
    assert_ne!(sb.spot("Varnish ").unwrap(), a);
}

#[test]
fn out_of_range_print_colours_are_invalid() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let spot = sb.spot("Gold").unwrap();
    let alt = ProcessColor::Rgb(Color::BLACK);
    let invalid: [PaintColor; 9] = [
        Cmyk::new(1.5, 0.0, 0.0, 0.0).into(),
        Cmyk::new(0.0, -0.01, 0.0, 0.0).into(),
        Cmyk::new(0.0, 0.0, f32::NAN, 0.0).into(),
        Cmyk::new(0.0, 0.0, 0.0, 0.0).with_alpha(2.0).into(),
        PaintColor::Spot {
            spot,
            tint: 1.01,
            alternate: alt,
        },
        PaintColor::Spot {
            spot,
            tint: -0.5,
            alternate: alt,
        },
        PaintColor::Spot {
            spot,
            tint: f32::NAN,
            alternate: alt,
        },
        PaintColor::Spot {
            spot: SpotRef::new(9),
            tint: 0.5,
            alternate: alt,
        },
        PaintColor::Spot {
            spot,
            tint: 0.5,
            alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.0, 0.0, 3.0)),
        },
    ];
    for color in invalid {
        assert_eq!(
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(color),
                &square()
            ),
            Err(EncodeError::InvalidColor),
            "{color:?}"
        );
        assert_eq!(
            sb.intern_stops(&[ColorStop::new(0.0, color)]),
            Err(EncodeError::InvalidColor),
            "{color:?} as a stop"
        );
    }
    assert_eq!(sb.spot(""), Err(EncodeError::InvalidColor));
    // A non-finite RGB alternate is the same error RGB always gives.
    let nan_rgb = PaintColor::Spot {
        spot,
        tint: 0.5,
        alternate: ProcessColor::Rgb(Color::from_rgba_f32(f32::NAN, 0.0, 0.0, 1.0)),
    };
    assert_eq!(
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(nan_rgb),
            &square()
        ),
        Err(EncodeError::NonFiniteCoordinate)
    );
    // The edges of the range are fine.
    let edges: [PaintColor; 2] = [
        Cmyk::new(0.0, 1.0, 0.0, 1.0).with_alpha(0.0).into(),
        PaintColor::Spot {
            spot,
            tint: 0.0,
            alternate: alt,
        },
    ];
    for color in edges {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(color),
            &square(),
        )
        .unwrap();
    }
    drop(sb);
    assert_eq!(scene.tags().len(), 2, "rejected draws left nothing behind");
}

#[test]
fn overprint_reads_back_per_draw() {
    let standard = DrawOptions::overprint(OverprintMode::Standard);
    let nonzero = DrawOptions::overprint(OverprintMode::Nonzero);
    let paint = Paint::solid(Cmyk::new(0.0, 0.0, 1.0, 0.0));
    let scene = build(|sb| {
        sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &paint, &square())
            .unwrap();
        sb.fill_with(
            FillRule::EvenOdd,
            Affine::IDENTITY,
            &paint,
            &square(),
            &standard,
        )
        .unwrap();
        sb.stroke_with(
            &StrokeStyle::new(2.0),
            Affine::IDENTITY,
            &paint,
            &square(),
            &nonzero,
        )
        .unwrap();
        sb.stroke(&StrokeStyle::new(2.0), Affine::IDENTITY, &paint, &square())
            .unwrap();
        sb.add_font(
            FontRef::new(0),
            otf_2d_engine_scene::FontIdentity::new(1, 0),
        )
        .unwrap();
        sb.draw_glyphs_with(
            FontRef::new(0),
            12.0,
            Affine::IDENTITY,
            &paint,
            &[Glyph::new(1, 0.0, 0.0)],
            GlyphOptions::default(),
            None,
            &nonzero,
        )
        .unwrap();
        sb.fill_with(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &square(),
            &DrawOptions::default(),
        )
        .unwrap();
    });
    let expected = [
        None,
        Some(OverprintMode::Standard),
        Some(OverprintMode::Nonzero),
        None,
        Some(OverprintMode::Nonzero),
        None,
    ];
    let read: Vec<_> = scene.tags().iter().map(Scene::draw_overprint).collect();
    assert_eq!(read, expected);
    // The fill rule shares the flag byte and is untouched by it.
    assert_eq!(
        scene.tags()[1].flags & otf_2d_engine_scene::FLAG_EVEN_ODD,
        1
    );

    // And stage 2 carries it to the resolved draws.
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        &scene,
        &ResolveParams::new(Rect::new(-100.0, -100.0, 100.0, 100.0)),
    );
    let resolved: Vec<_> = resolved
        .draws()
        .iter()
        .filter(|d| {
            !matches!(
                d.kind,
                ResolvedKind::BeginLayer { .. } | ResolvedKind::EndLayer { .. }
            )
        })
        .map(|d| d.overprint)
        .collect();
    assert_eq!(resolved, expected);
}

#[test]
fn decoding_rejects_print_colours_the_builder_would_not_write() {
    let scene = build(|sb| {
        let spot = sb.spot("Gold").unwrap();
        let color = PaintColor::Spot {
            spot,
            tint: 0.5,
            alternate: ProcessColor::Cmyk(Cmyk::new(0.25, 0.5, 0.75, 0.125)),
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::Solid(color),
            &square(),
        )
        .unwrap();
    });
    let bytes = scene.to_bytes();
    // The print record: kind 1, spot 0, tint 0.5, alternate 1, then CMYK.
    let mut record = Vec::new();
    for word in [1u32, 0, 0.5f32.to_bits(), 1, 0.25f32.to_bits()] {
        record.extend_from_slice(&word.to_ne_bytes());
    }
    let at = bytes
        .windows(record.len())
        .position(|w| w == record.as_slice())
        .expect("the print record is in the payload");

    let mut tint = bytes.clone();
    tint[at + 8..at + 12].copy_from_slice(&1.5f32.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&tint),
        Err(SceneDecodeError::InvalidValue {
            buffer: "print_colors",
            index: 0
        })
    );

    let mut component = bytes.clone();
    component[at + 16..at + 20].copy_from_slice(&(-1.0f32).to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&component),
        Err(SceneDecodeError::InvalidValue {
            buffer: "print_colors",
            index: 0
        })
    );

    let mut spot = bytes.clone();
    spot[at + 4..at + 8].copy_from_slice(&5u32.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&spot),
        Err(SceneDecodeError::DanglingReference {
            buffer: "print_colors",
            index: 0
        })
    );

    let mut kind = bytes.clone();
    kind[at..at + 4].copy_from_slice(&9u32.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&kind),
        Err(SceneDecodeError::UnknownDiscriminant {
            buffer: "print_colors",
            index: 0
        })
    );
}

#[test]
fn re_encoding_print_colours_allocates_nothing() {
    let path = square();
    let frame = |scene: &mut Scene| {
        let mut sb = SceneBuilder::new(scene);
        let gold = sb.spot("Gold").unwrap();
        let varnish = sb.spot("Varnish").unwrap();
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Cmyk::new(1.0, 0.0, 0.0, 0.0)),
                ColorStop::new(1.0, Cmyk::new(0.0, 1.0, 0.0, 0.0)),
            ])
            .unwrap();
        for i in 0..60 {
            let tint = i as f32 / 60.0;
            let color = PaintColor::Spot {
                spot: if i % 2 == 0 { gold } else { varnish },
                tint,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.2, 0.9, tint)),
            };
            let options = DrawOptions::overprint(OverprintMode::Nonzero);
            sb.fill_with(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(color),
                &path,
                &options,
            )
            .unwrap();
            let gradient = Paint::LinearGradient {
                start: (0.0, 0.0).into(),
                end: (10.0, 0.0).into(),
                stops,
                extend: Extend::Pad,
            };
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &gradient, &path)
                .unwrap();
        }
        sb.finish().unwrap();
    };
    let mut scene = Scene::new();
    let (_, first) = measure(|| frame(&mut scene));
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let hash = scene.content_hash();
    scene.reset();
    let (_, second) = measure(|| frame(&mut scene));
    assert_eq!(
        second.acquisitions(),
        0,
        "I-9: print colours allocated ({second:?})"
    );
    assert_eq!(scene.content_hash(), hash);
}
