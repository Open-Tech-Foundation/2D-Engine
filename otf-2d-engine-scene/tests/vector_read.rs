//! The vector read interface (TV.2, D-61): a resolved scene read as items,
//! curves and stroke styles intact, and rebuilt from them.

#[path = "support/round_trip.rs"]
mod round_trip;

use otf_2d_engine_color::{BlendMode, Cmyk, Color, ProcessColor};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, PathEl, PathShape, Point, Rect, Size, Vec2};
use otf_2d_engine_scene::{
    Cap, ClipElement, ColorStop, ContentTag, Dash, DrawItem, DrawOptions, DropShadow, EncodeError,
    Extend, FillRule, FontRef, Glyph, GlyphOptions, ImageRef, Join, LayerOptions, MaskKind,
    OverprintMode, Paint, PaintColor, ResolveParams, ResolvedScene, Resolver, Sampling, Scene,
    SceneBuilder, SceneUnit, SourceText, StrokeStyle, TextRenderMode, TextRun, Tiling,
    UnitRequired, VectorBackend, VectorParams,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use proptest::prelude::*;
use round_trip::{assert_round_trip, keep_everything};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

fn with_resolved<R>(scene: &Scene, f: impl FnOnce(&ResolvedScene<'_>) -> R) -> R {
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(scene, &keep_everything());
    f(&resolved)
}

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

fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    PathBuilder::new().rect(Rect::new(x0, y0, x1, y1)).build()
}

#[test]
fn a_logical_scene_has_no_physical_unit() {
    for (unit, physical) in [
        (SceneUnit::Logical, Err(UnitRequired)),
        (SceneUnit::Pixel, Ok(SceneUnit::Pixel)),
        (SceneUnit::Point, Ok(SceneUnit::Point)),
        (SceneUnit::Millimeter, Ok(SceneUnit::Millimeter)),
    ] {
        let scene = Scene::with_unit(unit);
        with_resolved(&scene, |resolved| {
            assert_eq!(resolved.unit(), unit);
            assert_eq!(resolved.physical_unit(), physical);
        });
    }
    assert!(UnitRequired.to_string().contains("unit"));
}

/// The writer an outside project would implement, reduced to counting.
struct Counter;

#[derive(Debug, PartialEq)]
enum CountError {
    Unit(UnitRequired),
}

impl From<UnitRequired> for CountError {
    fn from(error: UnitRequired) -> Self {
        CountError::Unit(error)
    }
}

impl VectorBackend for Counter {
    type Sink = usize;
    type Error = CountError;

    fn emit(
        &mut self,
        resolved: &ResolvedScene<'_>,
        sink: &mut usize,
        params: &VectorParams,
    ) -> Result<(), CountError> {
        resolved.physical_unit()?;
        assert!(params.extent.width > 0.0);
        *sink += resolved.items().count();
        Ok(())
    }
}

#[test]
fn a_vector_backend_refuses_a_logical_scene_through_the_trait() {
    let params = VectorParams::new(Size::new(595.0, 842.0));
    let mut logical = Scene::new();
    SceneBuilder::new(&mut logical)
        .fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &wave(),
        )
        .unwrap();
    let mut points = Scene::with_unit(SceneUnit::Point);
    SceneBuilder::new(&mut points)
        .fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &wave(),
        )
        .unwrap();
    let mut count = 0;
    with_resolved(&logical, |r| {
        assert_eq!(
            Counter.emit(r, &mut count, &params),
            Err(CountError::Unit(UnitRequired))
        )
    });
    with_resolved(&points, |r| Counter.emit(r, &mut count, &params)).unwrap();
    assert_eq!(count, 1);
}

#[test]
fn curves_and_strokes_come_out_as_given() {
    let dashed = StrokeStyle {
        width: 2.5,
        join: Join::Miter { limit: 7.0 },
        start_cap: Cap::Round,
        end_cap: Cap::Square,
        dash: Some(Dash::new(&[4.0, 1.5, 0.5, 1.5, 2.0], 0.75)),
    };
    let mut scene = Scene::with_unit(SceneUnit::Point);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.fill(
            FillRule::EvenOdd,
            Affine::scale(2.0),
            &Paint::hex(0x336699ff),
            &wave(),
        )
        .unwrap();
        sb.stroke(&dashed, Affine::IDENTITY, &Paint::hex(0x000000ff), &wave())
            .unwrap();
        sb.stroke(
            &StrokeStyle::new(1.0),
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &wave(),
        )
        .unwrap();
    }
    let expected = [
        PathEl::MoveTo(Point::new(0.0, 10.0)),
        PathEl::QuadTo(Point::new(10.0, 0.0), Point::new(20.0, 10.0)),
        PathEl::CurveTo(
            Point::new(25.0, 20.0),
            Point::new(35.0, 0.0),
            Point::new(40.0, 10.0),
        ),
        PathEl::LineTo(Point::new(40.0, 30.0)),
        PathEl::ClosePath,
    ];
    with_resolved(&scene, |resolved| {
        let items: Vec<_> = resolved.items().collect();
        assert_eq!(items.len(), 3);
        let DrawItem::Fill {
            rule,
            path,
            transform,
            ..
        } = items[0]
        else {
            panic!("{:?}", items[0])
        };
        assert_eq!(rule, FillRule::EvenOdd);
        assert_eq!(transform, Affine::scale(2.0));
        // Not flattened: the same five elements, curves included, in
        // scene space — the transform is separate.
        assert_eq!(path.elements().collect::<Vec<_>>(), expected);
        assert_eq!(path.to_path().elements().collect::<Vec<_>>(), expected);
        assert_eq!(path.shape(), PathShape::General);

        let DrawItem::Stroke { style, path, .. } = items[1] else {
            panic!("{:?}", items[1])
        };
        // Not expanded: the centre line, and the style as given.
        assert_eq!(path.elements().collect::<Vec<_>>(), expected);
        assert_eq!(style.width(), 2.5);
        assert_eq!(style.join(), Join::Miter { limit: 7.0 });
        assert_eq!(
            (style.start_cap(), style.end_cap()),
            (Cap::Round, Cap::Square)
        );
        assert_eq!(style.dash(), Some((&[4.0, 1.5, 0.5, 1.5, 2.0][..], 0.75)));
        assert_eq!(style.to_style(), dashed);

        let DrawItem::Stroke { style, .. } = items[2] else {
            panic!("{:?}", items[2])
        };
        assert_eq!(style.dash(), None);
        assert_eq!(style.to_style(), StrokeStyle::new(1.0));
    });
}

#[test]
fn a_rect_is_reported_as_one() {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    SceneBuilder::new(&mut scene)
        .fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &square(1.0, 2.0, 3.0, 4.0),
        )
        .unwrap();
    with_resolved(&scene, |resolved| {
        let Some(DrawItem::Fill { path, .. }) = resolved.items().next() else {
            panic!()
        };
        assert_eq!(path.shape(), PathShape::Rect(Rect::new(1.0, 2.0, 3.0, 4.0)));
        assert_eq!(path.bounds(), Rect::new(1.0, 2.0, 3.0, 4.0));
        assert!(!path.is_empty());
    });
}

#[test]
fn clips_are_listed_outermost_first_rects_as_rects() {
    let disc = PathBuilder::new()
        .circle(Point::new(50.0, 50.0), 40.0)
        .build();
    let rotate = Affine::rotate(0.3);
    let mut scene = Scene::with_unit(SceneUnit::Point);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        let layer = |sb: &mut SceneBuilder<'_>, transform, clip: Option<&Path>| {
            sb.push_layer(BlendMode::SrcOver, 1.0, transform, clip)
                .unwrap()
        };
        // A rect under scale and translation stays a rect, in device space.
        let place = Affine::scale(2.0).then(Affine::translate(Vec2::new(5.0, 0.0)));
        layer(&mut sb, place, Some(&square(0.0, 0.0, 40.0, 30.0)));
        layer(&mut sb, Affine::IDENTITY, None);
        layer(&mut sb, Affine::IDENTITY, Some(&disc));
        // Under a rotation a rect is a path.
        layer(&mut sb, rotate, Some(&square(0.0, 0.0, 10.0, 10.0)));
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &wave(),
        )
        .unwrap();
        for _ in 0..4 {
            sb.pop_layer().unwrap();
        }
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &wave(),
        )
        .unwrap();
    }
    with_resolved(&scene, |resolved| {
        let items: Vec<_> = resolved.items().collect();
        fn clip_of<'a>(item: &DrawItem<'a>) -> otf_2d_engine_scene::ClipView<'a> {
            match *item {
                DrawItem::Fill { clip, .. } | DrawItem::BeginLayer { clip, .. } => clip,
                ref other => panic!("{other:?}"),
            }
        }
        let inner = clip_of(&items[4]);
        let elements: Vec<_> = inner.iter().collect();
        assert_eq!(elements.len(), 3, "the unclipped layer adds nothing");
        assert_eq!(
            elements[0],
            ClipElement::Rect(Rect::new(5.0, 0.0, 85.0, 60.0))
        );
        let ClipElement::Path { path, transform } = elements[1] else {
            panic!()
        };
        assert_eq!(path.bounds(), disc.control_bounds());
        assert_eq!(transform, Affine::IDENTITY);
        let ClipElement::Path { path, transform } = elements[2] else {
            panic!()
        };
        assert_eq!(
            path.shape(),
            PathShape::Rect(Rect::new(0.0, 0.0, 10.0, 10.0))
        );
        assert_eq!(transform, rotate);
        assert_eq!(inner.own(), Some(elements[2]));
        assert!(!inner.is_empty());

        // Each BeginLayer sees its own clip last; the unclipped one has none.
        assert_eq!(clip_of(&items[0]).iter().count(), 1);
        assert_eq!(clip_of(&items[1]).own(), None);
        assert_eq!(clip_of(&items[1]).iter().count(), 1);
        assert_eq!(clip_of(&items[2]).own(), Some(elements[1]));

        // After the layers close, nothing is in effect.
        let outside = clip_of(&items[9]);
        assert!(outside.is_empty());
        assert_eq!(outside.own(), None);
    });
}

/// A scene that reaches every `DrawItem` variant, and every paint and
/// colour kind the builder can make.
fn everything(sb: &mut SceneBuilder<'_>) {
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
    let linear = Paint::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(40.0, 5.0),
        stops,
        extend: Extend::Reflect,
    };
    let radial = Paint::RadialGradient {
        center: Point::new(20.0, 20.0),
        radius: 15.0,
        focal: Some(Point::new(18.0, 17.0)),
        stops,
        extend: Extend::Repeat,
    };
    sb.push_tag(&ContentTag::role("Document").with_lang("ta-IN"))
        .unwrap();
    sb.push_layer(
        BlendMode::SrcOver,
        0.75,
        Affine::IDENTITY,
        Some(&square(0.0, 0.0, 90.0, 90.0)),
    )
    .unwrap();
    sb.push_tag(&ContentTag::role("Figure").with_alt("A wave").with_id("w1"))
        .unwrap();
    sb.fill_with(
        FillRule::NonZero,
        Affine::translate(Vec2::new(3.0, 4.0)),
        &Paint::solid(Cmyk::new(0.0, 0.5, 1.0, 0.0)),
        &wave(),
        &DrawOptions::overprint(OverprintMode::Nonzero),
    )
    .unwrap();
    sb.fill(FillRule::EvenOdd, Affine::IDENTITY, &linear, &wave())
        .unwrap();
    sb.stroke_with(
        &StrokeStyle {
            width: 3.0,
            join: Join::Bevel,
            start_cap: Cap::Square,
            end_cap: Cap::Round,
            dash: Some(Dash::new(&[3.0, 2.0], 1.0)),
        },
        Affine::rotate(0.2),
        &radial,
        &wave(),
        &DrawOptions::overprint(OverprintMode::Standard),
    )
    .unwrap();
    sb.pop_tag().unwrap();
    let variations = sb.intern_variations(&[400.0, 87.5]).unwrap();
    sb.add_font(
        FontRef::new(3),
        otf_2d_engine_scene::FontIdentity::new(3, 0),
    )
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
    sb.push_layer(
        BlendMode::SrcOver,
        0.5,
        Affine::rotate(0.4).then(Affine::translate(Vec2::new(30.0, 30.0))),
        Some(
            &PathBuilder::new()
                .circle(Point::new(0.0, 0.0), 20.0)
                .build(),
        ),
    )
    .unwrap();
    sb.draw_image(
        ImageRef::new(5),
        Affine::scale(32.0),
        Sampling::Nearest,
        0.9,
    )
    .unwrap();
    sb.pop_layer().unwrap();
    sb.pop_layer().unwrap();
    sb.pop_tag().unwrap();
}

#[test]
fn every_draw_item_variant_is_read() {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        everything(&mut sb);
        sb.finish().unwrap();
    }
    with_resolved(&scene, |resolved| {
        let kinds: Vec<&str> = resolved
            .items()
            .map(|item| match item {
                DrawItem::Fill { .. } => "fill",
                DrawItem::Stroke { .. } => "stroke",
                DrawItem::Glyphs { .. } => "glyphs",
                DrawItem::Image { .. } => "image",
                DrawItem::BeginLayer { .. } => "[",
                DrawItem::EndLayer { .. } => "]",
                DrawItem::BeginTag { .. } => "+",
                DrawItem::EndTag => "-",
                _ => "?",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "+", "[", "+", "fill", "fill", "stroke", "-", "glyphs", "[", "image", "]", "]", "-"
            ]
        );

        let items: Vec<_> = resolved.items().collect();
        let DrawItem::BeginTag {
            role,
            id,
            alt,
            lang,
        } = items[2]
        else {
            panic!()
        };
        assert_eq!(
            (role, id, alt, lang),
            (Some("Figure"), Some("w1"), Some("A wave"), None)
        );
        let DrawItem::Fill {
            paint, overprint, ..
        } = items[3]
        else {
            panic!()
        };
        assert_eq!(paint, Paint::solid(Cmyk::new(0.0, 0.5, 1.0, 0.0)));
        assert_eq!(overprint, Some(OverprintMode::Nonzero));
        let DrawItem::Fill {
            paint: Paint::LinearGradient { stops, extend, .. },
            overprint,
            ..
        } = items[4]
        else {
            panic!()
        };
        assert_eq!((extend, overprint), (Extend::Reflect, None));
        let read: Vec<ColorStop> = resolved.stops(stops).collect();
        assert_eq!(read.len(), 3);
        assert_eq!(
            read[1],
            ColorStop::new(0.4, Cmyk::new(0.1, 0.2, 0.3, 0.4).with_alpha(0.5))
        );
        let PaintColor::Spot { spot, tint, .. } = read[2].color else {
            panic!()
        };
        assert_eq!((resolved.spot_name(spot), tint), (Some("Gold"), 0.7));
        let DrawItem::Stroke {
            paint: Paint::RadialGradient { focal, .. },
            overprint,
            ..
        } = items[5]
        else {
            panic!()
        };
        assert_eq!(
            (focal, overprint),
            (Some(Point::new(18.0, 17.0)), Some(OverprintMode::Standard))
        );

        let DrawItem::Glyphs { run, transform, .. } = items[7] else {
            panic!()
        };
        assert_eq!(
            (run.font(), run.size(), run.len()),
            (FontRef::new(3), 11.5, 3)
        );
        assert_eq!(run.glyphs().nth(2), Some(Glyph::new(12, 12.0, 0.25)));
        assert_eq!(run.variations(), &[400.0, 87.5]);
        assert_eq!(
            resolved.variations(run.options().variations),
            &[400.0, 87.5]
        );
        assert_eq!(run.options().synthetic_skew, 0.2);
        assert_eq!(
            run.text(),
            Some(SourceText::with_clusters("தமிழ்", &[0, 3, 9]))
        );
        assert_eq!(transform, Affine::translate(Vec2::new(10.0, 60.0)));

        let DrawItem::BeginLayer {
            layer,
            blend,
            alpha,
            clip,
            ..
        } = items[8]
        else {
            panic!()
        };
        assert_eq!((layer, blend, alpha), (1, BlendMode::SrcOver, 0.5));
        assert_eq!(clip.iter().count(), 2);
        let DrawItem::Image {
            image,
            transform,
            sampling,
            alpha,
            clip,
        } = items[9]
        else {
            panic!()
        };
        assert_eq!(
            (image, sampling, alpha),
            (ImageRef::new(5), Sampling::Nearest, 0.9)
        );
        assert_eq!(transform, Affine::scale(32.0));
        assert_eq!(clip.iter().count(), 2);
        assert_eq!(items[10], DrawItem::EndLayer { layer: 1 });
    });
}

#[test]
fn the_everything_scene_round_trips() {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        // Images round-trip as draws; only image *paints* wait for M4.
        everything(&mut sb);
    }
    assert_eq!(assert_round_trip(&scene), 13);
}

#[test]
fn reading_items_allocates_nothing() {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    everything(&mut SceneBuilder::new(&mut scene));
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(&scene, &keep_everything());
    let (count, counters) = measure(|| {
        let mut count = 0usize;
        for item in resolved.items() {
            count += 1;
            match item {
                DrawItem::Fill { path, clip, .. } | DrawItem::Stroke { path, clip, .. } => {
                    count += path.elements().count() + clip.iter().count();
                }
                DrawItem::Glyphs { run, paint, .. } => {
                    count += run.glyphs().count() + run.variations().len();
                    if let Paint::Solid(PaintColor::Spot { spot, .. }) = paint {
                        count += resolved.spot_name(spot).map_or(0, str::len);
                    }
                }
                _ => {}
            }
        }
        count
    });
    assert!(count > 13);
    assert_eq!(counters.acquisitions(), 0, "{counters:?}");
}

#[test]
fn culled_draws_are_not_items() {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    SceneBuilder::new(&mut scene)
        .fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &square(500.0, 500.0, 510.0, 510.0),
        )
        .unwrap();
    let mut resolver = Resolver::new();
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(
        resolver
            .resolve(&scene, &ResolveParams::new(page))
            .items()
            .count(),
        0
    );
    assert_eq!(
        resolver
            .resolve(&scene, &ResolveParams::new(page).without_culling())
            .items()
            .count(),
        1
    );
}

// ------------------------------------------------------------ random scenes

#[derive(Debug, Clone)]
enum Op {
    Fill {
        curve: bool,
        paint: u8,
        x: f64,
        even_odd: bool,
        overprint: u8,
    },
    Stroke {
        width: f32,
        dash: bool,
        paint: u8,
    },
    Glyphs {
        count: u8,
        text: bool,
        /// A text render mode (D-106), stroked with a random paint.
        mode: u32,
    },
    TextClip,
    Mask,
    Image {
        alpha: f32,
    },
    PushLayer {
        blend: BlendMode,
        /// Isolated, knockout (D-104).
        group: (bool, bool),
        /// How many drop shadows (D-110).
        shadows: u8,
        clip: u8,
        alpha: f32,
    },
    PopLayer,
    PushTag {
        role: bool,
        alt: bool,
    },
    PopTag,
}

/// Any blend mode, source-over half the time (D-103).
fn blend() -> impl Strategy<Value = BlendMode> {
    prop_oneof![
        Just(BlendMode::SrcOver),
        (0..BlendMode::ALL.len()).prop_map(|i| BlendMode::ALL[i]),
    ]
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (any::<bool>(), 0u8..8, -50.0f64..50.0, any::<bool>(), 0u8..3).prop_map(
            |(curve, paint, x, even_odd, overprint)| Op::Fill {
                curve,
                paint,
                x,
                even_odd,
                overprint
            }
        ),
        (0.0f32..8.0, any::<bool>(), 0u8..8).prop_map(|(width, dash, paint)| Op::Stroke {
            width,
            dash,
            paint
        }),
        (1u8..5, any::<bool>(), 0u32..8).prop_map(|(count, text, mode)| Op::Glyphs {
            count,
            text,
            mode
        }),
        Just(Op::TextClip),
        Just(Op::Mask),
        (0.0f32..=1.0).prop_map(|alpha| Op::Image { alpha }),
        (blend(), any::<(bool, bool)>(), 0u8..3, 0u8..4, 0.0f32..=1.0).prop_map(
            |(blend, group, shadows, clip, alpha)| Op::PushLayer {
                shadows,
                blend,
                group,
                clip,
                alpha
            }
        ),
        Just(Op::PopLayer),
        (any::<bool>(), any::<bool>()).prop_map(|(role, alt)| Op::PushTag { role, alt }),
        Just(Op::PopTag),
    ]
}

fn random_paint(sb: &mut SceneBuilder<'_>, which: u8, t: f32) -> Paint {
    match which {
        0 => Paint::solid(Color::from_rgba_f32(t, 1.0 - t, 0.3, 0.2 + 0.8 * t)),
        1 => Paint::solid(Cmyk::new(t, 0.5, 1.0 - t, 0.1).with_alpha(0.6)),
        2 => {
            let spot = sb.spot(if t > 0.5 { "Gold" } else { "Silver" }).unwrap();
            Paint::Solid(PaintColor::Spot {
                spot,
                tint: t,
                alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.1, 0.8, t)),
            })
        }
        3 | 4 | 7 => {
            let stops = sb
                .intern_stops(&[
                    ColorStop::new(0.0, Color::from_rgba_f32(0.9, 0.1, t, 0.7)),
                    ColorStop::new(1.0, Cmyk::new(0.0, t, 0.0, 0.0)),
                ])
                .unwrap();
            if which == 3 {
                Paint::LinearGradient {
                    start: Point::new(0.0, 0.0),
                    end: Point::new(10.0, 10.0 * t as f64),
                    stops,
                    extend: Extend::Repeat,
                }
            } else if which == 7 {
                Paint::ConicGradient {
                    center: Point::new(5.0, 5.0),
                    start_angle: t as f64,
                    turns: (0.1, 0.9),
                    stops,
                    extend: Extend::Reflect,
                }
            } else {
                Paint::RadialGradient {
                    center: Point::new(5.0, 5.0),
                    radius: 1.0 + t as f64,
                    focal: (t > 0.5).then_some(Point::new(4.0, 4.0)),
                    stops,
                    extend: Extend::Pad,
                }
            }
        }
        // A pattern (D-105): coloured with a gradient, or a stencil. Inside
        // another there may be no room for it.
        5 | 6 => {
            let uncolored = which == 6;
            let tiling = Tiling {
                x_step: 6.0 + t as f64,
                uncolored,
                ..Tiling::new(Rect::new(0.0, 0.0, 9.0, 7.0))
            };
            let content = random_paint(sb, if uncolored { 0 } else { 3 }, t);
            if sb.push_pattern(&tiling) == Err(EncodeError::AfterMask) {
                // Whatever it would paint is refused too.
                return Paint::hex(0x204080ff);
            }
            sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, Some(&wave()))
                .unwrap();
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &content, &wave())
                .unwrap();
            sb.pop_layer().unwrap();
            Paint::Pattern {
                pattern: sb.pop_pattern().unwrap(),
                transform: sb.intern_transform(Affine::rotate(t as f64)).unwrap(),
                color: uncolored.then(|| Cmyk::new(t, 0.0, 0.0, 0.0).into()),
            }
        }
        _ => Paint::hex(0x204080ff),
    }
}

fn build_random(ops: &[Op]) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for (index, op) in ops.iter().enumerate() {
            let t = (index as f32 * 0.37).fract();
            // Refusals (an unbalanced pop, say) are fine: they leave nothing.
            let _ = match *op {
                Op::Fill {
                    curve,
                    paint,
                    x,
                    even_odd,
                    overprint,
                } => {
                    let paint = random_paint(&mut sb, paint, t);
                    let path = if curve {
                        wave()
                    } else {
                        square(x, 0.0, x + 7.5, 9.25)
                    };
                    let rule = if even_odd {
                        FillRule::EvenOdd
                    } else {
                        FillRule::NonZero
                    };
                    let options = match overprint {
                        0 => DrawOptions::default(),
                        1 => DrawOptions::overprint(OverprintMode::Standard),
                        _ => DrawOptions::overprint(OverprintMode::Nonzero),
                    };
                    sb.fill_with(rule, Affine::rotate(t as f64), &paint, &path, &options)
                }
                Op::Stroke { width, dash, paint } => {
                    let paint = random_paint(&mut sb, paint, t);
                    let mut style = StrokeStyle::new(width);
                    if dash {
                        style.dash = Some(Dash::new(&[2.0, 1.0, 0.5], t));
                    }
                    sb.stroke(&style, Affine::IDENTITY, &paint, &wave())
                }
                Op::TextClip => sb.push_text_clip(),
                Op::Mask => sb.push_mask(if index % 2 == 0 {
                    MaskKind::Alpha
                } else {
                    MaskKind::Luminosity
                }),
                Op::Glyphs { count, text, mode } => {
                    let glyphs: Vec<_> = (0..count)
                        .map(|i| Glyph::new(i as u32 + 1, i as f32 * 5.0, 0.0))
                        .collect();
                    let clusters: Vec<u32> = (0..count as u32).collect();
                    let source = text.then(|| SourceText::with_clusters("abcd", &clusters));
                    sb.add_font(
                        FontRef::new(1),
                        otf_2d_engine_scene::FontIdentity::new(1, 0),
                    )
                    .unwrap();
                    let mode = TextRenderMode::from_u32(mode).unwrap();
                    let style = StrokeStyle::new(t).with_dash(Dash::new(&[2.0, 1.0], t));
                    let ink = random_paint(&mut sb, mode as u8 % 8, t);
                    sb.draw_text_run(&TextRun {
                        transform: Affine::rotate(t as f64),
                        text: source,
                        mode,
                        stroke: mode.strokes().then_some((&style, &ink)),
                        ..TextRun::new(FontRef::new(1), 12.0, &Paint::hex(0x000000ff), &glyphs)
                    })
                }
                Op::Image { alpha } => sb.draw_image(
                    ImageRef::new(0),
                    Affine::scale(10.0),
                    Sampling::Bilinear,
                    alpha,
                ),
                Op::PushLayer {
                    blend,
                    group,
                    shadows,
                    clip,
                    alpha,
                } => {
                    let disc = PathBuilder::new().circle(Point::new(5.0, 5.0), 9.0).build();
                    let rect = square(-5.0, -5.0, 30.0, 25.0);
                    let (transform, path) = match clip {
                        0 => (Affine::IDENTITY, None),
                        1 => (Affine::translate(Vec2::new(1.5, 2.0)), Some(&rect)),
                        2 => (Affine::rotate(0.5), Some(&rect)),
                        _ => (Affine::IDENTITY, Some(&disc)),
                    };
                    let shadows: Vec<_> = (0..shadows)
                        .map(|i| DropShadow {
                            offset: Vec2::new(f64::from(i) * 7.0, 3.5),
                            sigma: f64::from(i) * 1.5,
                            ..DropShadow::new(Color::from_srgb8(200, 40, i, 180))
                        })
                        .collect();
                    sb.push_layer_with_shadows(
                        &LayerOptions {
                            blend,
                            alpha,
                            isolated: group.0,
                            knockout: group.1,
                        },
                        &shadows,
                        transform,
                        path,
                    )
                }
                Op::PopLayer => sb.pop_layer(),
                Op::PushTag { role, alt } => {
                    let mut tag = if role {
                        ContentTag::role("P")
                    } else {
                        ContentTag::id("x")
                    };
                    if alt {
                        tag = tag.with_alt("");
                    }
                    sb.push_tag(&tag)
                }
                Op::PopTag => sb.pop_tag(),
            };
        }
    }
    scene
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// TV.2: read every item, rebuild through `SceneBuilder`, and the rebuilt
    /// scene resolves to the same items.
    #[test]
    fn random_scenes_round_trip_through_their_items(ops in prop::collection::vec(arb_op(), 0..20)) {
        let scene = build_random(&ops);
        assert_round_trip(&scene);
    }
}
