//! The blend space as scene data (D-100).
//!
//! A scene blends in linear light unless its producer declares
//! [`BlendSpace::Srgb`], as content from CSS, Canvas 2D or PDF does. These
//! tests pin what the declaration changes — fills, coverage, layer opacity,
//! images and shadows, in both pipelines — and what it does not: gradient
//! interpolation, and every scene that does not declare it.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{CpuRenderer, ImageView, Pipeline, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_raster::float_pixel_at;
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, ColorStop, EncodeError, Extend, FillRule, ImageRef, Paint, Sampling,
    Scene, SceneBuilder,
};

use support::rect;

const BLACK: Color = Color::BLACK;

fn white(alpha: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(255, 255, 255, alpha).into())
}

fn scene(space: BlendSpace, build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.set_blend_space(space).unwrap();
        build(&mut sb);
        sb.finish().unwrap();
    }
    scene
}

/// Renders into an 8-bit target over `base` with `pipeline`.
fn render(scene: &Scene, width: u32, height: u32, base: Color, pipeline: Pipeline) -> Pixmap {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = base;
    params.pipeline = pipeline;
    let stats = CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    assert_eq!(stats.pipeline, pipeline);
    pixmap
}

fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * pixmap.width() + x) * 4) as usize;
    pixmap.data()[at..at + 4].try_into().unwrap()
}

/// Typeset's measurement: 60% white over black is 153 in sRGB, as Chrome
/// draws it, and 203 in linear light.
#[test]
fn sixty_percent_white_over_black() {
    let alpha = (0.6f32 * 255.0).round() as u8;
    for (space, want) in [(BlendSpace::Srgb, 153), (BlendSpace::LinearLight, 203)] {
        let scene = scene(space, |sb| {
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &white(alpha),
                &rect(0.0, 0.0, 8.0, 8.0),
            )
            .unwrap();
        });
        for pipeline in [Pipeline::U8, Pipeline::F32] {
            let got = pixel(&render(&scene, 8, 8, BLACK, pipeline), 4, 4);
            for channel in &got[..3] {
                assert!(
                    channel.abs_diff(want) <= 1,
                    "{space:?} {pipeline:?}: {got:?}, want {want}"
                );
            }
            assert_eq!(got[3], 255);
        }
        // A float target holds linear light whatever the scene's space.
        let mut pixmap = Pixmap::new(8, 8, PixelFormat::Rgba32FPremul);
        let mut params = RenderParams::new(8, 8);
        params.base_color = BLACK;
        CpuRenderer::new()
            .render(&scene, &mut pixmap.as_target(), &params)
            .unwrap();
        let linear = float_pixel_at(pixmap.data(), 8, 4, 4).unwrap();
        let encoded = otf_2d_engine_color::linear_to_srgb8(linear[0]);
        assert!(
            encoded.abs_diff(want) <= 1,
            "{space:?} into a float target: {linear:?} encodes to {encoded}"
        );
    }
}

/// A named construct, the pixel to read, and its value in sRGB.
type Case = (
    &'static str,
    (u32, u32),
    u8,
    Box<dyn Fn(&mut SceneBuilder<'_>)>,
);

/// Each construct D-100 names, drawn at 60% white over black in sRGB, gives
/// Chrome's 153, in both pipelines: layer opacity, an image's alpha, a box
/// shadow's colour; and an antialiased edge half covering gives the half
/// of 255 that an sRGB blend makes, not linear light's 188.
#[test]
fn every_construct_blends_in_the_declared_space() {
    let opaque_white = [255u8, 255, 255, 255];
    let image = [opaque_white; 16].concat();
    let views = [ImageView::new(&image, 4, 4, PixelFormat::Rgba8Premul)];
    let cases: [Case; 4] = [
        (
            "layer opacity",
            (4, 4),
            153,
            Box::new(|sb| {
                sb.push_layer(BlendMode::SrcOver, 0.6, Affine::IDENTITY, None)
                    .unwrap();
                sb.fill(
                    FillRule::NonZero,
                    Affine::IDENTITY,
                    &white(255),
                    &rect(0.0, 0.0, 8.0, 8.0),
                )
                .unwrap();
                sb.pop_layer().unwrap();
            }),
        ),
        (
            "image alpha",
            (4, 4),
            153,
            Box::new(|sb| {
                sb.draw_image(ImageRef::new(0), Affine::scale(2.0), Sampling::Nearest, 0.6)
                    .unwrap();
            }),
        ),
        (
            "shadow colour",
            (4, 4),
            153,
            Box::new(|sb| {
                // No blur: inside its spread a shadow is its colour.
                let shadow = BoxShadow {
                    spread: 20.0,
                    ..BoxShadow::new(Rect::new(6.0, 6.0, 7.0, 7.0), RectRadii::ZERO)
                };
                let color = Color::from_srgb8(255, 255, 255, 153);
                sb.box_shadow(&shadow, Affine::IDENTITY, color.into())
                    .unwrap();
            }),
        ),
        (
            "half coverage",
            (4, 1),
            128,
            Box::new(|sb| {
                // Column 4 is half inside.
                sb.fill(
                    FillRule::NonZero,
                    Affine::IDENTITY,
                    &white(255),
                    &rect(0.0, 0.0, 4.5, 8.0),
                )
                .unwrap();
            }),
        ),
    ];
    for (name, (x, y), srgb_value, build) in &cases {
        for (space, linear_differs) in [(BlendSpace::Srgb, false), (BlendSpace::LinearLight, true)]
        {
            let scene = scene(space, |sb| build(sb));
            for pipeline in [Pipeline::U8, Pipeline::F32] {
                let mut pixmap = Pixmap::new(8, 8, PixelFormat::Rgba8Premul);
                let mut params = RenderParams::new(8, 8);
                params.base_color = BLACK;
                params.pipeline = pipeline;
                params.images = Some(&views);
                CpuRenderer::new()
                    .render(&scene, &mut pixmap.as_target(), &params)
                    .unwrap();
                let got = pixel(&pixmap, *x, *y)[0];
                if linear_differs {
                    assert!(
                        got > srgb_value + 30,
                        "{name}, linear light, {pipeline:?}: {got} is not lighter than sRGB"
                    );
                } else {
                    assert!(
                        got.abs_diff(*srgb_value) <= 1,
                        "{name}, sRGB, {pipeline:?}: {got}, want {srgb_value}"
                    );
                }
            }
        }
    }
}

/// Gradient interpolation is the paint's (D-71), so an opaque gradient,
/// which blends with nothing, is the same bytes in either space.
#[test]
fn an_opaque_gradient_is_the_same_in_both_spaces() {
    let build = |sb: &mut SceneBuilder<'_>| {
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(206, 68, 44, 255)),
                ColorStop::new(1.0, Color::from_srgb8(24, 42, 96, 255)),
            ])
            .unwrap();
        let paint = Paint::LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(64.0, 0.0),
            stops,
            extend: Extend::Pad,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 64.0, 8.0),
        )
        .unwrap();
    };
    for pipeline in [Pipeline::U8, Pipeline::F32] {
        let linear = render(
            &scene(BlendSpace::LinearLight, build),
            64,
            8,
            BLACK,
            pipeline,
        );
        let srgb = render(&scene(BlendSpace::Srgb, build), 64, 8, BLACK, pipeline);
        // The f32 pipeline in sRGB keeps the interpolated value unrounded;
        // linear light rounds through its decode, so allow a code there.
        let worst = linear
            .data()
            .iter()
            .zip(srgb.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        let bound = if pipeline == Pipeline::U8 { 0 } else { 1 };
        assert!(worst <= Some(bound), "{pipeline:?}: worst {worst:?}");
    }
}

/// In sRGB the two pipelines agree as closely as in linear light (D-87),
/// and the space is a scene property the builder sets once.
#[test]
fn the_setting_is_scene_data() {
    let build = |sb: &mut SceneBuilder<'_>| {
        let mut b = PathBuilder::new();
        b.move_to(Point::new(3.3, 2.0));
        b.curve_to(
            Point::new(60.0, -10.0),
            Point::new(10.0, 70.0),
            Point::new(58.0, 46.0),
        );
        b.close();
        let path = b.build();
        sb.push_layer(BlendMode::SrcOver, 0.7, Affine::IDENTITY, None)
            .unwrap();
        sb.fill(
            FillRule::EvenOdd,
            Affine::translate(Vec2::new(0.25, 0.5)),
            &Paint::Solid(Color::from_srgb8(206, 68, 44, 200).into()),
            &path,
        )
        .unwrap();
        sb.pop_layer().unwrap();
    };
    let srgb = scene(BlendSpace::Srgb, build);
    let linear = scene(BlendSpace::LinearLight, build);
    let mut params = RenderParams::new(64, 48);
    params.base_color = Color::from_srgb8(240, 236, 220, 255);
    let u8 = render(&srgb, 64, 48, params.base_color, Pipeline::U8);
    support::pipelines_agree(&srgb, &params, PixelFormat::Rgba8Premul, u8.data()).unwrap();
    let other = render(&linear, 64, 48, params.base_color, Pipeline::U8);
    assert_ne!(u8.data(), other.data(), "the space changed nothing");

    // Saved and read back, with the content hash telling the two apart.
    assert_eq!(srgb.blend_space(), BlendSpace::Srgb);
    assert_eq!(Scene::new().blend_space(), BlendSpace::LinearLight);
    let read = Scene::from_bytes(&srgb.to_bytes()).unwrap();
    assert_eq!(read.blend_space(), BlendSpace::Srgb);
    let mut resolver = otf_2d_engine_scene::Resolver::new();
    let params = otf_2d_engine_scene::ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 48.0));
    // Front-ends read it through the vector interface.
    assert_eq!(
        resolver.resolve(&srgb, &params).blend_space(),
        BlendSpace::Srgb
    );
    assert_eq!(read.content_hash(), srgb.content_hash());
    assert_ne!(srgb.content_hash(), linear.content_hash());

    // Set once, before anything is drawn.
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(BlendSpace::Srgb).unwrap();
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &white(255),
        &rect(0.0, 0.0, 1.0, 1.0),
    )
    .unwrap();
    assert_eq!(sb.set_blend_space(BlendSpace::Srgb), Ok(()));
    assert_eq!(
        sb.set_blend_space(BlendSpace::LinearLight),
        Err(EncodeError::BlendSpaceTooLate)
    );
    sb.finish().unwrap();
    // A new frame is the content's to declare again.
    scene.reset();
    assert_eq!(scene.blend_space(), BlendSpace::LinearLight);
}

/// The SVG writer: an sRGB scene is drawn by an SVG viewer exactly as
/// here, since SVG composites in sRGB; a linear-light scene keeps its
/// documented difference wherever it is translucent (D-62, D-100).
#[test]
fn an_svg_viewer_draws_an_srgb_scene_as_here() {
    let alpha = (0.6f32 * 255.0).round() as u8;
    for (space, differs) in [(BlendSpace::Srgb, false), (BlendSpace::LinearLight, true)] {
        let scene = svg_round_trip::pixel_scene(|sb| {
            sb.set_blend_space(space).unwrap();
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(Color::from_srgb8(0, 0, 0, alpha).into()),
                &rect(0.0, 0.0, 8.0, 8.0),
            )
            .unwrap();
        });
        let svg = svg_round_trip::write(&scene, 8, 8, &Default::default()).unwrap();
        let viewer = svg_round_trip::viewer(&svg, 8, 8).unwrap();
        let ours = svg_round_trip::render(&scene, 8, 8, None, None).unwrap();
        // 60% black over the white base: 102 in sRGB, 136 in linear light.
        assert!(viewer[0].abs_diff(102) <= 1, "the viewer: {}", viewer[0]);
        let gap = viewer[0].abs_diff(ours[0]);
        if differs {
            assert!(gap > 30, "{space:?}: only {gap} codes apart");
        } else {
            assert!(gap <= 1, "{space:?}: {gap} codes apart");
        }
    }
}
