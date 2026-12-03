//! A showcase illustration drawn with 2D-Engine, used in the README.
//!
//! ```sh
//! cargo run --release -p otf-2d-engine-cpu --example showcase
//! ```
//!
//! Writes `docs/images/showcase.png` (or the path given as the first
//! argument). The scene uses only what the engine draws today: fills, cubic
//! curves, linear and radial gradients, dashes, joins and caps, a rectangular
//! clip, and translucent colours composited in linear light.

use std::path::PathBuf;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{
    Cap, ColorStop, Dash, Extend, FillRule, Join, Paint, Scene, SceneBuilder, StopsRef, StrokeStyle,
};
use otf_2d_engine_testing::image::Image;

const WIDTH: u32 = 1600;
const HEIGHT: u32 = 900;
/// Where the mountains meet the water.
const HORIZON: f64 = 566.0;
/// The sun, and the reflection it lays on the water.
const SUN: Point = Point::new(1070.0, 470.0);
const SUN_RADIUS: f64 = 78.0;

/// A stable value in `0..1` for `(i, salt)`: the artwork never consults an
/// RNG, so it renders the same everywhere.
fn noise(i: u32, salt: u32) -> f64 {
    let mut v = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    v ^= v >> 13;
    v = v.wrapping_mul(0xC2B2_AE35);
    v ^= v >> 16;
    (v & 0xFFFF) as f64 / 65_535.0
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_srgb8(r, g, b, 255)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_srgb8(r, g, b, a)
}

fn linear(sb: &mut SceneBuilder<'_>, start: Point, end: Point, stops: &[(f32, Color)]) -> Paint {
    Paint::LinearGradient {
        start,
        end,
        stops: intern(sb, stops),
        extend: Extend::Pad,
    }
}

fn radial(sb: &mut SceneBuilder<'_>, center: Point, radius: f64, stops: &[(f32, Color)]) -> Paint {
    Paint::RadialGradient {
        center,
        radius,
        focal: None,
        stops: intern(sb, stops),
        extend: Extend::Pad,
    }
}

fn intern(sb: &mut SceneBuilder<'_>, stops: &[(f32, Color)]) -> StopsRef {
    let stops: Vec<ColorStop> = stops.iter().map(|&(o, c)| ColorStop::new(o, c)).collect();
    sb.intern_stops(&stops).expect("gradient stops are valid")
}

fn fill_rect(sb: &mut SceneBuilder<'_>, rect: Rect, paint: &Paint) {
    let path = PathBuilder::new().rect(rect).build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, paint, &path)
        .expect("rectangle");
}

/// A ridge line: a run of cubic segments across the frame, closed at the
/// bottom. `peaks` are `(x, y)` control poles; the curve passes near them.
fn ridge(peaks: &[(f64, f64)]) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(Point::new(0.0, peaks[0].1));
    for pair in peaks.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        let mid = (x0 + x1) * 0.5;
        b.curve_to(Point::new(mid, y0), Point::new(mid, y1), Point::new(x1, y1));
    }
    let (last_x, _) = peaks[peaks.len() - 1];
    b.line_to(Point::new(last_x, HORIZON + 4.0));
    b.line_to(Point::new(0.0, HORIZON + 4.0));
    b.close();
    b.build()
}

/// A pine silhouette with three tiers, rooted at `(x, base)`.
fn pine(x: f64, base: f64, height: f64, width: f64) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(Point::new(x, base - height));
    let tiers = 3;
    for tier in 0..tiers {
        let t = (tier + 1) as f64 / tiers as f64;
        let y = base - height * (1.0 - t);
        let half = width * 0.5 * t;
        b.line_to(Point::new(x + half, y));
        b.line_to(Point::new(x + half * 0.5, y));
    }
    b.line_to(Point::new(x + width * 0.28, base));
    b.line_to(Point::new(x - width * 0.28, base));
    for tier in (0..tiers).rev() {
        let t = (tier + 1) as f64 / tiers as f64;
        let y = base - height * (1.0 - t);
        let half = width * 0.5 * t;
        b.line_to(Point::new(x - half * 0.5, y));
        b.line_to(Point::new(x - half, y));
    }
    b.close();
    b.build()
}

/// A four-point sparkle, used sparingly for the brightest stars.
fn sparkle(center: Point, reach: f64) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(Point::new(center.x, center.y - reach));
    b.curve_to(
        Point::new(center.x + reach * 0.12, center.y - reach * 0.12),
        Point::new(center.x + reach * 0.12, center.y - reach * 0.12),
        Point::new(center.x + reach, center.y),
    );
    b.curve_to(
        Point::new(center.x + reach * 0.12, center.y + reach * 0.12),
        Point::new(center.x + reach * 0.12, center.y + reach * 0.12),
        Point::new(center.x, center.y + reach),
    );
    b.curve_to(
        Point::new(center.x - reach * 0.12, center.y + reach * 0.12),
        Point::new(center.x - reach * 0.12, center.y + reach * 0.12),
        Point::new(center.x - reach, center.y),
    );
    b.curve_to(
        Point::new(center.x - reach * 0.12, center.y - reach * 0.12),
        Point::new(center.x - reach * 0.12, center.y - reach * 0.12),
        Point::new(center.x, center.y - reach),
    );
    b.close();
    b.build()
}

/// One horizontal ruff on the water, centred at `x`.
fn ripple(sb: &mut SceneBuilder<'_>, x: f64, y: f64, half_width: f64, alpha: u8) {
    let paint = Paint::solid(rgba(255, 214, 168, alpha));
    let path = PathBuilder::new()
        .rounded_rect(Rect::new(x - half_width, y, x + half_width, y + 2.0), 1.0)
        .build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &path)
        .expect("ripple");
}

/// A small star field; the hash keeps the layout fixed and reproducible.
fn star_field(sb: &mut SceneBuilder<'_>) {
    for i in 0..110u32 {
        let x = 40.0 + noise(i, 1) * (WIDTH as f64 - 80.0);
        // Keep the field above the glow and the mountains.
        let sky_top = 20.0;
        let sky_bottom = 380.0 - noise(i, 2) * 90.0;
        let y = sky_top + noise(i, 3) * (sky_bottom - sky_top);
        let distance = ((x - SUN.x).powi(2) + (y - SUN.y).powi(2)).sqrt();
        if distance < 240.0 {
            continue;
        }
        let size = 0.7 + noise(i, 4) * 1.6;
        let alpha = 90 + (noise(i, 5) * 140.0) as u8;
        let paint = Paint::solid(rgba(226, 232, 255, alpha));
        let path = PathBuilder::new().circle(Point::new(x, y), size).build();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &path)
            .expect("star");
    }
}

/// A thin, soft cloud: three low-alpha strips stacked, so the edges fade
/// instead of reading as a solid lozenge.
fn cloud(sb: &mut SceneBuilder<'_>, cx: f64, cy: f64, half: f64, thickness: f64, alpha: u8) {
    for (dy, width, weight) in [
        (-thickness * 0.55, 0.72, 0.5),
        (0.0, 1.0, 1.0),
        (thickness * 0.55, 0.85, 0.6),
    ] {
        let a = (alpha as f64 * weight) as u8;
        let paint = linear(
            sb,
            Point::new(cx - half * width, cy + dy),
            Point::new(cx + half * width, cy + dy),
            &[
                (0.0, rgba(255, 196, 160, 0)),
                (0.35, rgba(255, 205, 170, a)),
                (0.72, rgba(255, 224, 190, a)),
                (1.0, rgba(255, 226, 190, 0)),
            ],
        );
        let path = PathBuilder::new()
            .ellipse(
                Point::new(cx, cy + dy),
                Point::new(half * width, thickness * 0.55),
            )
            .build();
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &path)
            .expect("cloud");
    }
}

/// The cloud deck, lit from the right where the sun sits.
fn clouds(sb: &mut SceneBuilder<'_>) {
    let bars: [(f64, f64, f64, f64, u8); 7] = [
        (250.0, 300.0, 330.0, 7.0, 20),
        (620.0, 250.0, 300.0, 5.0, 16),
        (1120.0, 330.0, 280.0, 6.0, 26),
        (760.0, 400.0, 460.0, 8.0, 18),
        (1310.0, 390.0, 220.0, 5.0, 24),
        (420.0, 455.0, 380.0, 6.0, 22),
        (1010.0, 505.0, 330.0, 4.0, 30),
    ];
    for (cx, cy, half, thickness, alpha) in bars {
        cloud(sb, cx, cy, half, thickness, alpha);
    }
}

/// The sun's broken column on the water: a broad glow, with the reflection
/// itself broken into short bars that widen and fade with distance.
fn sun_column(sb: &mut SceneBuilder<'_>) {
    let glow = radial(
        sb,
        Point::new(SUN.x, 748.0),
        215.0,
        &[
            (0.0, rgba(255, 205, 145, 58)),
            (0.40, rgba(255, 190, 130, 34)),
            (0.75, rgba(255, 165, 118, 12)),
            (1.0, rgba(255, 150, 110, 0)),
        ],
    );
    let glow_path = PathBuilder::new()
        .ellipse(Point::new(SUN.x, 744.0), Point::new(322.0, 212.0))
        .build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &glow, &glow_path)
        .expect("sun glow");

    for i in 0..44u32 {
        let t = i as f64 / 43.0;
        let jitter = (i as f64 * 2.7).sin();
        let y = HORIZON + 4.0 + t.powf(1.42) * (HEIGHT as f64 - HORIZON - 24.0) + jitter * 2.5;
        let spread = 0.62 + 0.38 * (i as f64 * 1.7).sin().abs();
        let half = (7.0 + t * 124.0) * spread + (i as f64 * 2.1).cos().abs() * 12.0;
        let shift = (i as f64 * 1.37).sin() * (8.0 + t * 46.0);
        let alpha = (136.0 * (1.0 - t * 0.86) * (0.8 + 0.2 * jitter.abs())).max(14.0) as u8;
        ripple(sb, SUN.x + shift, y, half, alpha);
    }
}

/// Three birds, as two strokes each.
fn birds(sb: &mut SceneBuilder<'_>) {
    let ink = Paint::solid(rgba(20, 16, 42, 210));
    let style = StrokeStyle::new(2.6)
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    for (x, y, s) in [
        (430.0, 250.0, 1.0),
        (505.0, 220.0, 0.8),
        (565.0, 268.0, 0.65),
    ] {
        for (dir, lift) in [(-1.0, 10.0), (1.0, 10.0)] {
            let path = PathBuilder::new()
                .move_to(Point::new(x, y))
                .quad_to(
                    Point::new(x + dir * s * 16.0, y + s * lift * 0.1),
                    Point::new(x + dir * s * 30.0, y + s * lift * 0.6),
                )
                .build();
            sb.stroke(&style, Affine::IDENTITY, &ink, &path)
                .expect("bird");
        }
    }
}

/// The whole illustration.
fn build(sb: &mut SceneBuilder<'_>) {
    let width = WIDTH as f64;
    let height = HEIGHT as f64;

    // Sky: deep indigo overhead, a warm band at the horizon.
    let sky = linear(
        sb,
        Point::new(0.0, 0.0),
        Point::new(0.0, HORIZON + 40.0),
        &[
            (0.0, rgb(9, 13, 40)),
            (0.30, rgb(25, 30, 78)),
            (0.58, rgb(71, 45, 92)),
            (0.80, rgb(150, 72, 82)),
            (0.94, rgb(214, 112, 74)),
            (1.0, rgb(240, 158, 92)),
        ],
    );
    fill_rect(sb, Rect::new(0.0, 0.0, width, HORIZON + 1.0), &sky);

    star_field(sb);

    // Three bright stars get a sparkle of their own.
    let sparkle_paint = Paint::solid(rgba(236, 240, 255, 170));
    for (x, y, reach) in [
        (232.0, 96.0, 9.0),
        (888.0, 148.0, 7.0),
        (1418.0, 82.0, 11.0),
    ] {
        let path = sparkle(Point::new(x, y), reach);
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &sparkle_paint, &path)
            .expect("sparkle");
    }

    // The sun's halo, then the disc, then the disc's warmer rim.
    let halo = radial(
        sb,
        SUN,
        300.0,
        &[
            (0.0, rgba(255, 190, 120, 120)),
            (0.35, rgba(255, 150, 100, 52)),
            (0.70, rgba(255, 120, 90, 14)),
            (1.0, rgba(255, 110, 90, 0)),
        ],
    );
    let halo_path = PathBuilder::new().circle(SUN, 300.0).build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &halo, &halo_path)
        .expect("halo");

    clouds(sb);

    let disc = radial(
        sb,
        Point::new(SUN.x, SUN.y - 18.0),
        SUN_RADIUS,
        &[
            (0.0, rgb(255, 246, 210)),
            (0.55, rgb(255, 230, 160)),
            (0.88, rgb(255, 196, 116)),
            (1.0, rgb(255, 168, 96)),
        ],
    );
    let disc_path = PathBuilder::new().circle(SUN, SUN_RADIUS).build();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &disc, &disc_path)
        .expect("sun");

    birds(sb);

    // Far ridge: hazy, lighter, catching a little of the sky.
    let far = linear(
        sb,
        Point::new(0.0, 330.0),
        Point::new(0.0, HORIZON),
        &[
            (0.0, rgb(78, 62, 108)),
            (0.55, rgb(96, 67, 107)),
            (1.0, rgb(126, 79, 96)),
        ],
    );
    let far_ridge = ridge(&[
        (0.0, 470.0),
        (250.0, 400.0),
        (520.0, 440.0),
        (760.0, 352.0),
        (1010.0, 430.0),
        (1270.0, 378.0),
        (1600.0, 452.0),
    ]);
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &far, &far_ridge)
        .expect("far ridge");

    // Middle ridge, darker and closer.
    let mid = linear(
        sb,
        Point::new(0.0, 430.0),
        Point::new(0.0, HORIZON),
        &[(0.0, rgb(42, 33, 70)), (1.0, rgb(62, 40, 78))],
    );
    let mid_ridge = ridge(&[
        (0.0, 520.0),
        (330.0, 455.0),
        (600.0, 505.0),
        (880.0, 448.0),
        (1180.0, 515.0),
        (1420.0, 462.0),
        (1600.0, 505.0),
    ]);
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &mid, &mid_ridge)
        .expect("middle ridge");

    // Water.
    let water = linear(
        sb,
        Point::new(0.0, HORIZON),
        Point::new(0.0, height),
        &[
            (0.0, rgb(176, 110, 96)),
            (0.10, rgb(128, 78, 94)),
            (0.35, rgb(60, 42, 82)),
            (0.70, rgb(30, 25, 62)),
            (1.0, rgb(16, 16, 44)),
        ],
    );
    fill_rect(sb, Rect::new(0.0, HORIZON, width, height), &water);

    // Everything below is on the water: a rect clip is folded into the
    // geometry, so it costs no mask.
    let water_clip = PathBuilder::new()
        .rect(Rect::new(0.0, HORIZON, width, height))
        .build();
    sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&water_clip))
        .expect("water clip");

    // The sun's light on the water: a soft glow with a broken column of
    // reflection bars.
    sun_column(sb);

    // Long, low ripples across the whole water. Dashes are a path transform
    // in stage 3, so each one is just a dashed line with round caps.
    for i in 0..26u32 {
        let y = HORIZON + 14.0 + noise(i, 1) * (height - HORIZON - 40.0);
        let half = 50.0 + noise(i, 2) * 300.0;
        let center = 100.0 + noise(i, 3) * (width - 200.0);
        let paint = Paint::solid(rgba(255, 205, 168, 42));
        let style = StrokeStyle::new(1.5)
            .with_caps(Cap::Round)
            .with_dash(Dash::new(
                &[46.0, 26.0, 12.0, 34.0],
                (noise(i, 4) * 240.0) as f32,
            ));
        let path = PathBuilder::new()
            .move_to(Point::new(center - half, y))
            .line_to(Point::new(center + half, y))
            .build();
        sb.stroke(&style, Affine::IDENTITY, &paint, &path)
            .expect("wide ripple");
    }

    sb.pop_layer().expect("water clip");

    // A dark foreground shore, framing the bottom corners.
    let shore = linear(
        sb,
        Point::new(0.0, 760.0),
        Point::new(0.0, height),
        &[(0.0, rgb(14, 14, 36)), (1.0, rgb(8, 8, 24))],
    );
    let mut b = PathBuilder::new();
    b.move_to(Point::new(0.0, 900.0));
    b.line_to(Point::new(0.0, 820.0));
    b.curve_to(
        Point::new(90.0, 800.0),
        Point::new(190.0, 848.0),
        Point::new(330.0, 838.0),
    );
    b.curve_to(
        Point::new(410.0, 832.0),
        Point::new(430.0, 862.0),
        Point::new(520.0, 900.0),
    );
    b.close();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &shore, &b.build())
        .expect("left shore");

    let mut b = PathBuilder::new();
    b.move_to(Point::new(1600.0, 900.0));
    b.line_to(Point::new(1600.0, 848.0));
    b.curve_to(
        Point::new(1490.0, 830.0),
        Point::new(1410.0, 872.0),
        Point::new(1280.0, 866.0),
    );
    b.curve_to(
        Point::new(1190.0, 862.0),
        Point::new(1110.0, 886.0),
        Point::new(1040.0, 900.0),
    );
    b.close();
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &shore, &b.build())
        .expect("right shore");

    // Pines on the left shore.
    let silhouette = Paint::solid(rgb(7, 8, 22));
    for (x, base, h, w) in [
        (78.0, 852.0, 150.0, 74.0),
        (158.0, 868.0, 210.0, 92.0),
        (238.0, 872.0, 120.0, 60.0),
        (300.0, 884.0, 164.0, 78.0),
    ] {
        let path = pine(x, base, h, w);
        sb.fill(FillRule::NonZero, Affine::IDENTITY, &silhouette, &path)
            .expect("pine");
    }

    // A few reeds at the right edge.
    let reed = Paint::solid(rgb(10, 10, 28));
    let reed_style = StrokeStyle::new(2.0).with_caps(Cap::Round);
    for (x, base, h, lean) in [
        (1330.0, 900.0, 190.0, -18.0),
        (1362.0, 900.0, 240.0, 10.0),
        (1392.0, 900.0, 165.0, -12.0),
        (1424.0, 900.0, 215.0, 16.0),
        (1470.0, 900.0, 150.0, -8.0),
    ] {
        let path = PathBuilder::new()
            .move_to(Point::new(x, base))
            .quad_to(
                Point::new(x + lean * 0.4, base - h * 0.55),
                Point::new(x + lean, base - h),
            )
            .build();
        sb.stroke(&reed_style, Affine::IDENTITY, &reed, &path)
            .expect("reed");
    }

    // A gentle vignette: transparent in the middle, cool and dark at the
    // corners, so the eye settles on the sun.
    let vignette = radial(
        sb,
        Point::new(width * 0.5, height * 0.46),
        980.0,
        &[
            (0.0, rgba(6, 8, 24, 0)),
            (0.55, rgba(6, 8, 24, 0)),
            (0.82, rgba(6, 8, 24, 26)),
            (1.0, rgba(6, 8, 24, 84)),
        ],
    );
    fill_rect(sb, Rect::new(0.0, 0.0, width, height), &vignette);
}

/// Renders the illustration. Kept separate from `main` so the test can use it.
fn render() -> (Image, otf_2d_engine_cpu::RenderStats) {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced scene");
    }

    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = rgb(9, 13, 40);
    let stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    // The background is opaque, so the premultiplied target is straight-alpha
    // RGBA8 as the PNG reader and writer expect.
    let image = Image::from_rgba8(WIDTH, HEIGHT, pixmap.into_data()).expect("RGBA8");
    (image, stats)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/images/showcase.png")
        });
    let (image, stats) = render();
    image.write_png(&path)?;
    println!(
        "wrote {} ({}x{}, {} draws, {} masked, {} segments)",
        path.display(),
        WIDTH,
        HEIGHT,
        stats.draws_resolved,
        stats.draws_masked,
        stats.segments_flattened,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showcase_renders_deterministically_and_draws_everything() {
        let (a, stats) = render();
        let (b, _) = render();

        assert_eq!(a, b, "the same scene must render to the same pixels");
        assert_eq!(stats.draws_skipped, 0, "no draw may be skipped");
        assert!(
            stats.draws_resolved > 150,
            "the scene should be substantial, got {}",
            stats.draws_resolved
        );
        assert_eq!(
            stats.clip_masks, 0,
            "the water clip is rectangular, so it folds without a mask"
        );

        // The frame is neither blank nor uniformly one colour.
        let first = a.pixel(WIDTH / 2, HEIGHT / 2);
        assert!(
            (0..HEIGHT).step_by(37).any(|y| a.pixel(17, y) != first),
            "the illustration should vary across the frame"
        );
    }
}
