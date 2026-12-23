//! Layers that cast drop shadows (D-110): what the builder takes, where the
//! resolver finds them, and what the decoder refuses.

use otf_2d_engine_color::Color;
use otf_2d_engine_geom::{Affine, PathBuilder, Rect, Vec2};
use otf_2d_engine_scene::{
    DrawItem, DropShadow, FillRule, LayerOptions, Paint, ResolveParams, Resolver, Scene,
    SceneBuilder, SceneDecodeError,
};

fn shadow(x: f64, y: f64, sigma: f64) -> DropShadow {
    DropShadow {
        offset: Vec2::new(x, y),
        sigma,
        ..DropShadow::new(Color::BLACK)
    }
}

/// A square of 10 at `(at, 20)` in a layer with `shadows`.
fn cast(at: f64, shadows: &[DropShadow], transform: Affine, clip: Option<Rect>) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let clip = clip.map(|rect| PathBuilder::new().rect(rect).build());
    sb.push_layer_with_shadows(&LayerOptions::default(), shadows, transform, clip.as_ref())
        .unwrap();
    let square = PathBuilder::new()
        .rect(Rect::new(at, 20.0, at + 10.0, 30.0))
        .build();
    sb.fill(
        FillRule::NonZero,
        transform,
        &Paint::hex(0x336699ff),
        &square,
    )
    .unwrap();
    sb.pop_layer().unwrap();
    sb.finish().unwrap();
    scene
}

#[test]
fn a_layer_reaches_as_far_as_its_shadows() {
    let scene = cast(20.0, &[shadow(30.0, 5.0, 2.0)], Affine::IDENTITY, None);
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        &scene,
        &ResolveParams::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
    );
    let layer = &resolved.layers()[0];
    assert!(layer.isolated);
    assert_eq!((layer.drop_shadows, layer.drop_shadows_len), (0, 1));
    // The square, and it moved, with three deviations and two pixels.
    assert!(layer.bounds.x0 <= 20.0 && layer.bounds.x1 >= 60.0 + 8.0);
    assert!(layer.bounds.y0 <= 17.0 && layer.bounds.y1 >= 35.0 + 8.0);
    assert!(layer.bounds.x1 <= 70.0 && layer.bounds.y1 <= 45.0);
}

/// What is off the surface is kept when its shadow is on it, and only then.
/// The layer itself is a draw at each end.
#[test]
fn a_caster_off_the_surface_is_drawn_for_its_shadow() {
    let mut resolver = Resolver::new();
    for (offset, draws) in [(60.0, 3), (-60.0, 2)] {
        let scene = cast(-50.0, &[shadow(offset, 0.0, 1.0)], Affine::IDENTITY, None);
        let resolved = resolver.resolve(
            &scene,
            &ResolveParams::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
        );
        assert_eq!(resolved.draws().len(), draws, "offset {offset}");
    }
}

#[test]
fn a_shadow_follows_its_layers_transform() {
    let transform = Affine::rotate(core::f64::consts::FRAC_PI_2).then(Affine::scale(2.0));
    let on = shadow(10.0, 0.0, 3.0).on_device(transform);
    assert!((on.offset.x).abs() < 1e-9 && (on.offset.y - 20.0).abs() < 1e-9);
    assert!((on.sigma.x - 6.0).abs() < 1e-9 && (on.sigma.y - 6.0).abs() < 1e-9);
    // However far it is stretched, a blur stays one that can be drawn.
    let huge = shadow(0.0, 0.0, 1e200).on_device(transform);
    assert!(huge.sigma.x.is_finite() && huge.sigma.x < 1000.0);
}

#[test]
fn read_back_gives_the_shadows_as_given() {
    let list = [shadow(3.0, -4.0, 0.0), shadow(0.0, 9.5, 2.25)];
    let clip = Rect::new(0.0, 0.0, 25.0, 25.0);
    let scene = cast(20.0, &list, Affine::scale(2.0), Some(clip));
    let scene = Scene::from_bytes(&scene.to_bytes()).unwrap();
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        &scene,
        &ResolveParams::new(Rect::new(0.0, 0.0, 200.0, 200.0)),
    );
    let read = resolved
        .items()
        .find_map(|item| match item {
            DrawItem::BeginLayer { shadows, .. } => Some(shadows),
            _ => None,
        })
        .expect("the layer");
    assert_eq!(read.iter().collect::<Vec<_>>(), list);
    assert_eq!(read.transform(), Affine::scale(2.0));
}

#[test]
fn the_decoder_refuses_shadows_no_builder_makes() {
    let scene = cast(20.0, &[shadow(3.0, 4.0, 1.5)], Affine::IDENTITY, None);
    let bytes = scene.to_bytes();
    // The last record of the last buffer: two offsets, the deviation, the
    // paint and four reserved bytes.
    let at = bytes.len() - 32;
    assert_eq!(bytes[at..at + 8], 3.0f64.to_ne_bytes());
    let refused = |at: usize, value: &[u8]| {
        let mut bytes = bytes.clone();
        bytes[at..at + value.len()].copy_from_slice(value);
        assert_eq!(
            Scene::from_bytes(&bytes),
            Err(SceneDecodeError::InvalidValue {
                buffer: "drop_shadows",
                index: 0
            })
        );
    };
    refused(at, &f64::NAN.to_ne_bytes());
    refused(at + 8, &f64::INFINITY.to_ne_bytes());
    refused(at + 16, &(-1.0f64).to_ne_bytes());
    refused(at + 24, &u32::MAX.to_ne_bytes());
}
