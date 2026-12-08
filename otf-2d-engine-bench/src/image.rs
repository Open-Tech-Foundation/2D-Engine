//! Image benchmarks (T3.6).
//!
//! A large image drawn turned, which is the case where every pixel takes the
//! full sampler — an inverse transform and four texel reads — rather than a
//! row the sampler could have walked. The image is made once, outside the
//! measured region; decoding is the caller's (D-84).

use std::hint::black_box;

use criterion::Criterion;
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, ImageView, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Vec2};
use otf_2d_engine_scene::{ImageRef, Sampling, Scene, SceneBuilder};

use crate::Registry;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const SIDE: u32 = 1024;

/// A 1024² opaque image with detail at every scale: a ramp in red and green,
/// and a fine pattern in blue.
fn pixels() -> Vec<u8> {
    let mut bytes = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            bytes.extend([(x / 4) as u8, (y / 4) as u8, ((x ^ y) & 0xff) as u8, 255]);
        }
    }
    bytes
}

/// The image turned 20° about its centre, centred on the surface, at
/// `scale`.
fn scene(sampling: Sampling, scale: f64) -> Scene {
    let half = SIDE as f64 * 0.5;
    let place = Affine::translate(Vec2::new(-half, -half))
        .then(Affine::scale(scale))
        .then(Affine::rotate(20f64.to_radians()))
        .then(Affine::translate(Vec2::new(
            WIDTH as f64 * 0.5,
            HEIGHT as f64 * 0.5,
        )));
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.draw_image(ImageRef::new(0), place, sampling, 1.0)
            .expect("image");
        sb.finish().expect("balanced");
    }
    scene
}

/// Registers the group.
pub fn register(criterion: &mut Criterion, registry: &mut Registry) {
    let bytes = pixels();
    let views = [ImageView::new(&bytes, SIDE, SIDE, PixelFormat::Rgba8Premul)];
    let cases = [
        ("rotated_bilinear_1080p", Sampling::Bilinear, 1.0),
        ("rotated_nearest_1080p", Sampling::Nearest, 1.0),
    ];

    let mut group = criterion.benchmark_group("image");
    for (name, sampling, scale) in cases {
        let scene = scene(sampling, scale);
        let mut renderer = CpuRenderer::new();
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(WIDTH, HEIGHT);
        params.base_color = Color::from_srgb8(255, 255, 255, 255);
        params.images = Some(&views);

        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                let mut target = pixmap.as_target();
                let stats = renderer
                    .render(black_box(&scene), &mut target, &params)
                    .expect("render");
                black_box(stats.draws_resolved)
            });
        });
        registry.record("image", name);
    }
    group.finish();
}
