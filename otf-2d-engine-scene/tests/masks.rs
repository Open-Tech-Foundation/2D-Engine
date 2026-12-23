//! Soft masks in the scene (D-109): where one may be, what follows it, what
//! read-back says of it, and what the decoder refuses.

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
use otf_2d_engine_scene::{
    ContentTag, DrawItem, EncodeError, FillRule, ImageRef, LAYER_MASKED, MAX_LAYER_DEPTH, MaskKind,
    Paint, ResolveParams, Resolver, Sampling, Scene, SceneBuilder, StrokeStyle, Tiling,
};

fn build(content: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    content(&mut sb);
    sb.finish().unwrap();
    scene
}

fn fill(sb: &mut SceneBuilder<'_>, size: f64) -> Result<(), EncodeError> {
    let square = PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, size, size))
        .build();
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x336699ff),
        &square,
    )
}

fn layer(sb: &mut SceneBuilder<'_>) -> Result<(), EncodeError> {
    sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
}

fn masked(sb: &mut SceneBuilder<'_>, kind: MaskKind) {
    layer(sb).unwrap();
    fill(sb, 8.0).unwrap();
    sb.push_mask(kind).unwrap();
    fill(sb, 20.0).unwrap();
    sb.pop_layer().unwrap();
    sb.pop_layer().unwrap();
}

#[test]
fn a_mask_needs_a_layer_directly_around_it() {
    let none = Err(EncodeError::NoMaskedLayer);
    build(|sb| {
        assert_eq!(sb.push_mask(MaskKind::Alpha), none);
        layer(sb).unwrap();
        sb.push_tag(&ContentTag::role("P")).unwrap();
        assert_eq!(sb.push_mask(MaskKind::Alpha), none, "a tag is in between");
        sb.pop_tag().unwrap();
        sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 9.0, 9.0)))
            .unwrap();
        assert_eq!(sb.push_mask(MaskKind::Alpha), none, "a pattern is");
        masked(sb, MaskKind::Alpha);
        sb.pop_pattern().unwrap();
        sb.push_mask(MaskKind::Alpha).unwrap();
        assert_eq!(sb.push_mask(MaskKind::Alpha), none, "a mask is no layer");
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
    });
}

#[test]
fn nothing_follows_a_mask_in_its_layer() {
    let after = EncodeError::AfterMask;
    build(|sb| {
        layer(sb).unwrap();
        sb.push_mask(MaskKind::Luminosity).unwrap();
        sb.pop_layer().unwrap();
        assert_eq!(fill(sb, 4.0), Err(after));
        assert_eq!(layer(sb), Err(after));
        assert_eq!(sb.push_mask(MaskKind::Alpha), Err(after));
        assert_eq!(sb.push_text_clip(), Err(after));
        assert_eq!(sb.push_tag(&ContentTag::role("P")), Err(after));
        assert_eq!(
            sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 9.0, 9.0))),
            Err(after)
        );
        let line = PathBuilder::new()
            .rect(Rect::new(0.0, 0.0, 1.0, 1.0))
            .build();
        assert_eq!(
            sb.stroke(
                &StrokeStyle::new(1.0),
                Affine::IDENTITY,
                &Paint::hex(0xff),
                &line
            ),
            Err(after)
        );
        assert_eq!(
            sb.draw_image(ImageRef::new(0), Affine::IDENTITY, Sampling::Nearest, 1.0),
            Err(after)
        );
        sb.pop_layer().unwrap();
        fill(sb, 4.0).unwrap();
    });
}

#[test]
fn a_mask_holds_no_content_tag_and_counts_as_a_layer() {
    build(|sb| {
        layer(sb).unwrap();
        sb.push_mask(MaskKind::Alpha).unwrap();
        let tag = ContentTag::role("P");
        assert_eq!(sb.push_tag(&tag), Err(EncodeError::InMask));
        layer(sb).unwrap();
        assert_eq!(sb.push_tag(&tag), Err(EncodeError::InMask), "at any depth");
        for _ in 0..3 {
            sb.pop_layer().unwrap();
        }
        sb.push_tag(&tag).unwrap();
        sb.pop_tag().unwrap();
    });
    build(|sb| {
        for _ in 0..MAX_LAYER_DEPTH {
            layer(sb).unwrap();
        }
        assert_eq!(
            sb.push_mask(MaskKind::Alpha),
            Err(EncodeError::LayerDepthExceeded {
                max: MAX_LAYER_DEPTH
            })
        );
        for _ in 0..MAX_LAYER_DEPTH {
            sb.pop_layer().unwrap();
        }
    });
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    layer(&mut sb).unwrap();
    sb.push_mask(MaskKind::Alpha).unwrap();
    assert!(sb.finish().is_err(), "left open");
}

#[test]
fn read_back_names_the_mask_and_its_layer() {
    for kind in [MaskKind::Alpha, MaskKind::Luminosity] {
        let scene = build(|sb| masked(sb, kind));
        let mut resolver = Resolver::new();
        let params = ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0));
        let resolved = resolver.resolve(&scene, &params);
        let found: Vec<_> = resolved
            .items()
            .filter_map(|item| match item {
                DrawItem::BeginLayer {
                    masked,
                    mask,
                    isolated,
                    ..
                } => Some((masked, mask, isolated)),
                _ => None,
            })
            .collect();
        assert_eq!(found, [(true, None, false), (false, Some(kind), true)]);
        assert_eq!(
            resolved.layers()[0].bounds,
            Rect::new(0.0, 0.0, 8.0, 8.0),
            "a mask makes its layer no larger"
        );
    }
}

/// Every byte changed: refused, or a scene with every mask where the
/// builder would have put it.
#[test]
fn damaged_masks_are_refused_or_harmless() {
    let scene = build(|sb| {
        masked(sb, MaskKind::Luminosity);
        layer(sb).unwrap();
        masked(sb, MaskKind::Alpha);
        fill(sb, 3.0).unwrap();
        sb.push_mask(MaskKind::Alpha).unwrap();
        masked(sb, MaskKind::Alpha);
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
    });
    let bytes = scene.to_bytes();
    let whole = Scene::from_bytes(&bytes).unwrap();
    assert_eq!(whole.content_hash(), scene.content_hash());
    let mut refused = 0;
    for at in 0..bytes.len() {
        for change in [1, 2, 4, 8, 16, 0x80, 0xff] {
            let mut damaged = bytes.clone();
            damaged[at] ^= change;
            let Ok(scene) = Scene::from_bytes(&damaged) else {
                refused += 1;
                continue;
            };
            assert_eq!(
                scene
                    .layers()
                    .iter()
                    .filter(|l| l.flags & LAYER_MASKED != 0)
                    .count(),
                4
            );
            let mut resolver = Resolver::new();
            let params = ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0));
            let resolved = resolver.resolve(&scene, &params);
            let masks = resolved.layers().iter().filter(|l| l.mask.is_some());
            assert_eq!(masks.count(), 4);
        }
    }
    assert!(refused > bytes.len(), "{refused} of {}", bytes.len() * 7);
}
