//! Box-shadow benchmarks (D-99).
//!
//! A 1080p page of cards, as a stylesheet draws them: 24 cards with
//! Tailwind's `shadow-lg` (two shadows each) and a panel with
//! `shadow-2xl`. A shadow is evaluated per pixel, analytically, so the cost
//! is the shadowed area times the work per pixel; the cards' corners are
//! where that work is greatest.

use std::hint::black_box;

use criterion::Criterion;
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{BoxShadow, Scene, SceneBuilder};

use crate::Registry;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

/// One CSS shadow: offset y, blur, spread, alpha; black.
fn shadow(
    sb: &mut SceneBuilder<'_>,
    rect: Rect,
    radius: f64,
    (y, blur, spread, alpha): (f64, f64, f64, f32),
) {
    let shadow = BoxShadow {
        offset: Vec2::new(0.0, y),
        blur,
        spread,
        ..BoxShadow::new(rect, RectRadii::uniform(radius))
    };
    let color = Color::from_rgba_f32(0.0, 0.0, 0.0, alpha);
    sb.box_shadow(&shadow, Affine::IDENTITY, color.into())
        .expect("shadow");
}

fn scene() -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for row in 0..4 {
            for column in 0..6 {
                let (x, y) = (80.0 + column as f64 * 300.0, 80.0 + row as f64 * 200.0);
                let card = Rect::new(x, y, x + 240.0, y + 140.0);
                // CSS paints a list's last shadow first.
                shadow(&mut sb, card, 12.0, (4.0, 6.0, -4.0, 0.1));
                shadow(&mut sb, card, 12.0, (10.0, 15.0, -3.0, 0.1));
            }
        }
        let panel = Rect::new(560.0, 360.0, 1360.0, 720.0);
        shadow(&mut sb, panel, 24.0, (25.0, 50.0, -12.0, 0.25));
        sb.finish().expect("balanced");
    }
    scene
}

/// One wide shadow of a rounded panel, turned: no row or column of pixels
/// shares any of its work (D-126).
fn turned() -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        let panel = BoxShadow {
            blur: 60.0,
            ..BoxShadow::new(
                Rect::new(480.0, 240.0, 1440.0, 760.0),
                RectRadii::uniform(40.0),
            )
        };
        let color = Color::from_rgba_f32(0.0, 0.0, 0.0, 0.5);
        sb.box_shadow(&panel, Affine::rotate(0.05), color.into())
            .expect("shadow");
        sb.finish().expect("balanced");
    }
    scene
}

/// Registers the group.
pub fn register(criterion: &mut Criterion, registry: &mut Registry) {
    let mut group = criterion.benchmark_group("shadow");
    let cases = [("cards_1080p", scene()), ("turned_1080p", turned())];
    for (name, scene) in &cases {
        let mut renderer = CpuRenderer::new();
        let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(WIDTH, HEIGHT);
        params.base_color = Color::from_srgb8(255, 255, 255, 255);
        group.bench_function(*name, |bencher| {
            bencher.iter(|| {
                let mut target = pixmap.as_target();
                let stats = renderer
                    .render(black_box(scene), &mut target, &params)
                    .expect("render");
                black_box(stats.draws_resolved)
            });
        });
    }
    group.finish();
    for (name, _) in &cases {
        registry.record("shadow", *name);
    }
}
