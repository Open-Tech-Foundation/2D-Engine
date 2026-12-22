//! Tiling patterns in the scene (D-105): what the builder accepts, what the
//! decoder refuses, and that a pattern's content is read only where asked.

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Rect, Vec2};
use otf_2d_engine_scene::{
    ColorStop, ContentTag, DrawItem, EncodeError, Extend, FillRule, ImageRef, MAX_PATTERN_DEPTH,
    MAX_PATTERN_OVERLAP, Paint, PatternRef, ResolveParams, Resolver, Sampling, Scene, SceneBuilder,
    Tiling, TransformRef,
};

fn square() -> Path {
    PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, 4.0, 4.0))
        .build()
}

fn ink() -> Paint {
    Paint::hex(0x336699ff)
}

fn tiling() -> Tiling {
    Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0))
}

fn stencil() -> Tiling {
    Tiling {
        uncolored: true,
        ..tiling()
    }
}

fn painted(pattern: PatternRef) -> Paint {
    Paint::Pattern {
        pattern,
        transform: TransformRef::NONE,
        color: None,
    }
}

fn fill(sb: &mut SceneBuilder<'_>, paint: &Paint) -> Result<(), EncodeError> {
    sb.fill(FillRule::NonZero, Affine::IDENTITY, paint, &square())
}

fn define(sb: &mut SceneBuilder<'_>, tiling: &Tiling) -> PatternRef {
    sb.push_pattern(tiling).unwrap();
    fill(sb, &ink()).unwrap();
    sb.pop_pattern().unwrap()
}

fn page() -> ResolveParams {
    ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0))
}

#[test]
fn an_invalid_tiling_is_refused_and_leaves_nothing() {
    let with = |change: &dyn Fn(&mut Tiling)| {
        let mut tiling = tiling();
        change(&mut tiling);
        tiling
    };
    let bad = [
        with(&|t| t.x_step = 0.0),
        with(&|t| t.y_step = -1.0),
        with(&|t| t.x_step = f64::NAN),
        with(&|t| t.y_step = f64::INFINITY),
        with(&|t| t.rect.x1 = t.rect.x0),
        with(&|t| t.rect.y1 = -9.0),
        with(&|t| t.rect.x0 = f64::NAN),
        with(&|t| t.x_step = 8.0 / MAX_PATTERN_OVERLAP * 0.99),
    ];
    for tiling in bad {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        assert_eq!(sb.push_pattern(&tiling), Err(EncodeError::InvalidPattern));
        assert_eq!(sb.finish(), Ok(()));
        assert!(
            scene.patterns().is_empty() && scene.is_empty(),
            "{tiling:?}"
        );
    }
    let most = with(&|t| t.x_step = 8.0 / MAX_PATTERN_OVERLAP);
    assert!(most.is_valid());
    assert_eq!(most.overlap(), (MAX_PATTERN_OVERLAP as u32, 1));
    assert_eq!(with(&|t| t.x_step = 7.9).overlap(), (2, 1));
    assert_eq!(with(&|t| t.y_step = 30.0).overlap(), (1, 1));
}

#[test]
fn a_pattern_paint_must_name_a_finished_pattern_of_its_kind() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let colored = define(&mut sb, &tiling());
    let uncolored = define(&mut sb, &stencil());
    let color = Some(Color::from_srgb8(1, 2, 3, 255).into());
    let with = |pattern, color| Paint::Pattern {
        pattern,
        transform: TransformRef::NONE,
        color,
    };
    assert_eq!(fill(&mut sb, &with(colored, None)), Ok(()));
    assert_eq!(fill(&mut sb, &with(uncolored, color)), Ok(()));
    let invalid = Err(EncodeError::InvalidPattern);
    assert_eq!(fill(&mut sb, &with(colored, color)), invalid);
    assert_eq!(fill(&mut sb, &with(uncolored, None)), invalid);
    assert_eq!(fill(&mut sb, &painted(PatternRef::new(7))), invalid);
    assert_eq!(fill(&mut sb, &painted(PatternRef::NONE)), invalid);
    let nan = Color {
        r: f32::NAN,
        ..Color::BLACK
    };
    assert_eq!(
        fill(&mut sb, &with(uncolored, Some(nan.into()))),
        Err(EncodeError::NonFiniteCoordinate)
    );
    // Not while it is being defined: a pattern cannot hold itself.
    sb.push_pattern(&tiling()).unwrap();
    assert_eq!(fill(&mut sb, &painted(PatternRef::new(2))), invalid);
    sb.pop_pattern().unwrap();
    assert_eq!(sb.finish(), Ok(()));
}

#[test]
fn patterns_nest_so_deep() {
    let too_deep = Err(EncodeError::PatternDepthExceeded {
        max: MAX_PATTERN_DEPTH,
    });
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let one = define(&mut sb, &tiling());
    sb.push_pattern(&tiling()).unwrap();
    fill(&mut sb, &painted(one)).unwrap();
    // Defined inside, and used outside later.
    let inside = define(&mut sb, &tiling());
    let two = sb.pop_pattern().unwrap();
    fill(&mut sb, &painted(two)).unwrap();
    fill(&mut sb, &painted(inside)).unwrap();

    sb.push_pattern(&tiling()).unwrap();
    assert_eq!(fill(&mut sb, &painted(two)), too_deep);
    sb.push_pattern(&tiling()).unwrap();
    assert_eq!(sb.push_pattern(&tiling()), too_deep);
    sb.pop_pattern().unwrap();
    sb.pop_pattern().unwrap();
    assert_eq!(sb.finish(), Ok(()));
    Scene::from_bytes(&scene.to_bytes()).expect("valid");
}

#[test]
fn what_a_pattern_cannot_hold_is_refused() {
    let refused = Err(EncodeError::InPattern);
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let stops = sb
        .intern_stops(&[ColorStop::new(0.0, Color::BLACK)])
        .unwrap();
    let ramp = Paint::LinearGradient {
        start: (0.0, 0.0).into(),
        end: (1.0, 0.0).into(),
        stops,
        extend: Extend::Pad,
    };
    let colored = define(&mut sb, &tiling());
    let image = |sb: &mut SceneBuilder<'_>| {
        sb.draw_image(ImageRef::new(0), Affine::IDENTITY, Sampling::Nearest, 1.0)
    };

    sb.push_pattern(&stencil()).unwrap();
    assert_eq!(fill(&mut sb, &ramp), refused);
    assert_eq!(fill(&mut sb, &painted(colored)), refused);
    assert_eq!(image(&mut sb), refused);
    // Nor in a pattern defined inside it, which it could not use anyway.
    sb.push_pattern(&tiling()).unwrap();
    assert_eq!(fill(&mut sb, &ramp), refused);
    sb.pop_pattern().unwrap();
    assert_eq!(sb.push_tag(&ContentTag::role("P")), refused);
    sb.pop_pattern().unwrap();

    // A coloured one holds everything but tags.
    sb.push_pattern(&tiling()).unwrap();
    assert_eq!(fill(&mut sb, &ramp), Ok(()));
    assert_eq!(image(&mut sb), Ok(()));
    assert_eq!(sb.push_tag(&ContentTag::role("P")), refused);
    sb.pop_pattern().unwrap();
    assert_eq!(sb.finish(), Ok(()));
}

#[test]
fn patterns_layers_and_tags_do_not_cross() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    assert_eq!(sb.pop_pattern(), Err(EncodeError::UnbalancedPattern));
    sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
        .unwrap();
    sb.push_tag(&ContentTag::role("P")).unwrap();
    sb.push_pattern(&tiling()).unwrap();
    // Neither was opened inside the pattern.
    assert_eq!(sb.pop_layer(), Err(EncodeError::UnbalancedLayer));
    assert_eq!(sb.pop_tag(), Err(EncodeError::UnbalancedTag));
    sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
        .unwrap();
    assert_eq!(sb.pop_pattern(), Err(EncodeError::UnbalancedPattern));
    assert_eq!(sb.finish(), Err(EncodeError::UnbalancedPattern));
    // Closed for the caller, innermost first.
    let decoded = Scene::from_bytes(&scene.to_bytes()).expect("still sound");
    assert_eq!(decoded.patterns().len(), 1);
}

/// The content is not drawn where it stands, and is all there when asked for.
#[test]
fn content_is_read_through_the_pattern_alone() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    fill(&mut sb, &ink()).unwrap();
    sb.push_pattern(&tiling()).unwrap();
    sb.push_layer(BlendMode::Multiply, 0.5, Affine::IDENTITY, None)
        .unwrap();
    fill(&mut sb, &ink()).unwrap();
    sb.pop_layer().unwrap();
    let inner = define(&mut sb, &tiling());
    fill(&mut sb, &painted(inner)).unwrap();
    let pattern = sb.pop_pattern().unwrap();
    fill(&mut sb, &painted(pattern)).unwrap();
    sb.finish().unwrap();

    let mut resolver = Resolver::new();
    let drawn = resolver.resolve(&scene, &page());
    assert_eq!(drawn.items().count(), 2);
    let moved = page().with_transform(Affine::translate(Vec2::new(3.0, 5.0)));
    let content = resolver.resolve_pattern(&scene, pattern, &moved);
    let kinds: Vec<_> = content
        .items()
        .map(|item| match item {
            DrawItem::BeginLayer { .. } => "[",
            DrawItem::EndLayer { .. } => "]",
            DrawItem::Fill { transform, .. } => {
                assert_eq!(transform.translation(), Vec2::new(3.0, 5.0));
                "fill"
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["[", "fill", "]", "fill"]);
    let missing = resolver.resolve_pattern(&scene, PatternRef::new(9), &page());
    assert_eq!(missing.items().count(), 0);
}

#[test]
fn reset_forgets_patterns() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    define(&mut sb, &tiling());
    sb.finish().unwrap();
    assert!(scene.memory_usage().patterns > 0);
    scene.reset();
    assert!(scene.patterns().is_empty());
}

/// Every byte of a scene with patterns, changed: refused or still sound,
/// and resolved without a panic or an endless walk.
#[test]
fn damaged_patterns_are_refused_or_harmless() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let one = define(&mut sb, &stencil());
    sb.push_pattern(&tiling()).unwrap();
    fill(
        &mut sb,
        &Paint::Pattern {
            pattern: one,
            transform: TransformRef::NONE,
            color: Some(Color::BLACK.into()),
        },
    )
    .unwrap();
    let two = sb.pop_pattern().unwrap();
    fill(&mut sb, &painted(two)).unwrap();
    sb.finish().unwrap();

    let bytes = scene.to_bytes();
    let mut refused = 0;
    for at in 0..bytes.len() {
        for change in [1, 2, 0x80, 0xff] {
            let mut damaged = bytes.clone();
            damaged[at] ^= change;
            let Ok(scene) = Scene::from_bytes(&damaged) else {
                refused += 1;
                continue;
            };
            let mut resolver = Resolver::new();
            for pattern in 0..scene.patterns().len() {
                let pattern = PatternRef::new(pattern as u32);
                assert!(scene.pattern(pattern).is_some_and(|t| t.is_valid()));
                resolver.resolve_pattern(&scene, pattern, &page());
            }
            resolver.resolve(&scene, &page());
        }
    }
    assert!(refused > bytes.len(), "{refused} of {}", bytes.len() * 4);
}
