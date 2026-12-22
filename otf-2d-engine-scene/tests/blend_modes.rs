//! Blend modes in the scene (D-103): stored, resolved, read back, and
//! refused when a byte names none.

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
use otf_2d_engine_scene::{
    DrawItem, FillRule, Paint, ResolveParams, Resolver, Scene, SceneBuilder,
};

/// Layers opened in order with `modes`, each inside the last, a fill in the
/// innermost.
fn nested(modes: &[BlendMode]) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    for &mode in modes {
        sb.push_layer(mode, 1.0, Affine::IDENTITY, None).unwrap();
    }
    let square = PathBuilder::new()
        .rect(Rect::new(1.0, 1.0, 9.0, 9.0))
        .build();
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::solid(Color::BLACK),
        &square,
    )
    .unwrap();
    for _ in modes {
        sb.pop_layer().unwrap();
    }
    sb.finish().unwrap();
    scene
}

fn read(scene: &Scene) -> Vec<(BlendMode, bool)> {
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(0.0, 0.0, 10.0, 10.0));
    resolver
        .resolve(scene, &params)
        .items()
        .filter_map(|item| match item {
            DrawItem::BeginLayer { blend, mixes, .. } => Some((blend, mixes)),
            _ => None,
        })
        .collect()
}

#[test]
fn every_mode_survives_resolve_and_bytes() {
    for mode in BlendMode::ALL {
        let scene = nested(&[mode]);
        assert_eq!(read(&scene), [(mode, false)]);
        let back = Scene::from_bytes(&scene.to_bytes()).expect("decode");
        assert_eq!(read(&back), [(mode, false)]);
    }
}

#[test]
fn a_layer_says_when_something_inside_blends_past_it() {
    let (plain, multiply) = (BlendMode::SrcOver, BlendMode::Multiply);
    assert_eq!(
        read(&nested(&[plain, plain, multiply, plain])),
        [
            (plain, true),
            (plain, true),
            (multiply, false),
            (plain, false)
        ]
    );
}

#[test]
fn an_unknown_mode_is_refused() {
    // The only layer record's blend is the only 15 in the scene's bytes:
    // find where the bytes of two modes differ.
    let bytes = |mode| nested(&[mode]).to_bytes();
    let (a, b) = (bytes(BlendMode::Color), bytes(BlendMode::Luminosity));
    let at: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
    let at = *at
        .iter()
        .find(|&&i| a[i] == 14 && b[i] == 15)
        .expect("the blend field");
    let mut bad = b;
    bad[at] = 16;
    assert!(Scene::from_bytes(&bad).is_err());
}
