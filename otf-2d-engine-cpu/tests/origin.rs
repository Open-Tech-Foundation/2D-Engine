//! The render origin (D-98): a target that is a window onto a larger
//! surface. Every golden scene is also checked in tiles (`support::tiles`),
//! and `tiles_fuzz` checks random ones; these are the contract's edges.

mod support;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderError, RenderParams};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, RectRadii};
use otf_2d_engine_scene::{ColorStop, Extend, FillRule, Paint, Scene, SceneBuilder, StrokeStyle};
use otf_2d_engine_testing::pool::ScopedPool;

use support::tiles::{self, Grid};
use support::{accent, ink};

const W: u32 = 61;
const H: u32 = 43;

/// Nested translucent layers, a path clip, a gradient and a stroke, all at
/// fractional positions.
fn layered() -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(250, 220, 90, 255)),
                ColorStop::new(1.0, Color::from_srgb8(40, 90, 200, 160)),
            ])
            .unwrap();
        let gradient = Paint::LinearGradient {
            start: Point::new(3.3, 0.0),
            end: Point::new(57.7, 40.0),
            stops,
            extend: Extend::Reflect,
        };
        let _ = sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &gradient,
            &PathBuilder::new()
                .rect(Rect::new(1.5, 2.25, 59.75, 41.5))
                .build(),
        );
        let clip = PathBuilder::new()
            .rounded_rect(Rect::new(6.4, 5.1, 50.3, 37.7), RectRadii::uniform(9.0))
            .build();
        sb.push_layer(BlendMode::SrcOver, 0.7, Affine::IDENTITY, Some(&clip))
            .unwrap();
        let _ = sb.fill(
            FillRule::EvenOdd,
            Affine::IDENTITY,
            &ink(),
            &support::star((30.2, 21.7), 19.0, 5),
        );
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap();
        let mut line = PathBuilder::new();
        line.move_to(Point::new(-4.0, 30.3));
        line.line_to(Point::new(70.0, 9.6));
        let _ = sb.stroke(
            &StrokeStyle::new(5.5),
            Affine::IDENTITY,
            &accent(),
            &line.build(),
        );
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
        sb.finish().unwrap();
    }
    scene
}

fn params() -> RenderParams<'static> {
    let mut params = RenderParams::new(W, H);
    params.base_color = Color::from_srgb8(255, 255, 255, 255);
    params
}

#[test]
fn a_whole_surface_target_must_still_be_the_surface_size() {
    let mut pixmap = Pixmap::new(W - 1, H, PixelFormat::Rgba8Premul);
    let error = CpuRenderer::new()
        .render(&layered(), &mut pixmap.as_target(), &params())
        .expect_err("a target of the wrong size, with no origin");
    assert_eq!(
        error,
        RenderError::TargetSize {
            expected: (W, H),
            found: (W - 1, H),
        }
    );
}

#[test]
fn a_window_may_be_any_size() {
    for (width, height) in [(1, 1), (W - 1, H), (W * 3, 2), (500, 500)] {
        let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
        CpuRenderer::new()
            .render(
                &layered(),
                &mut pixmap.as_target().with_origin(-7, 3),
                &params(),
            )
            .unwrap_or_else(|e| panic!("{width}×{height}: {e}"));
    }
}

#[test]
fn a_window_at_the_origin_the_size_of_the_surface_is_the_whole_render() {
    let scene = layered();
    let mut renderer = CpuRenderer::new();
    let whole = tiles::render(
        &mut renderer,
        &scene,
        &params(),
        PixelFormat::Rgba8Premul,
        None,
        W,
        H,
    )
    .unwrap();
    let window = tiles::render(
        &mut renderer,
        &scene,
        &params(),
        PixelFormat::Rgba8Premul,
        Some((0, 0)),
        W,
        H,
    )
    .unwrap();
    assert!(whole == window);
}

#[test]
fn a_window_off_the_surface_draws_nothing_and_culls_every_draw() {
    let scene = layered();
    let clear = Color::from_srgb8(255, 255, 255, 255);
    for origin in [
        (W as i32, 0),
        (0, H as i32),
        (-20, -20),
        (i32::MIN, i32::MIN),
        (i32::MAX - 2, i32::MAX - 2),
        (i32::MIN, 0),
    ] {
        let mut pixmap = Pixmap::new(3, 3, PixelFormat::Rgba8Premul);
        let stats = CpuRenderer::new()
            .render(
                &scene,
                &mut pixmap.as_target().with_origin(origin.0, origin.1),
                &params(),
            )
            .unwrap();
        let [r, g, b, a] = clear.to_srgb8();
        assert!(
            pixmap.data().chunks(4).all(|p| p == [r, g, b, a]),
            "{origin:?} drew something"
        );
        assert_eq!(stats.draws_resolved, 0, "{origin:?}");
        assert_eq!(stats.layers_composited, 0, "{origin:?}");
    }
}

#[test]
fn a_window_skips_the_draws_it_cannot_show() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        // One draw in each corner of the surface.
        for (x, y) in [(2.0, 2.0), (40.0, 2.0), (2.0, 30.0), (40.0, 30.0)] {
            let _ = sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &ink(),
                &PathBuilder::new()
                    .rect(Rect::new(x, y, x + 10.0, y + 8.0))
                    .build(),
            );
        }
        sb.finish().unwrap();
    }
    let mut pixmap = Pixmap::new(12, 10, PixelFormat::Rgba8Premul);
    let stats = CpuRenderer::new()
        .render(
            &scene,
            &mut pixmap.as_target().with_origin(40, 30),
            &params(),
        )
        .unwrap();
    // The bottom-right draw is the only one drawn. The bottom-left one is
    // drawn too, since it is left of the window in the same rows: coverage
    // is summed along a scanline from the left. The top two are skipped.
    assert_eq!(stats.draws_resolved, 2);
    assert_eq!(stats.draws_culled, 2);
}

#[test]
fn every_pipeline_and_format_renders_windows_exactly() {
    let scene = layered();
    let pool = ScopedPool::new(3);
    for (pipeline, format) in [
        (Pipeline::Auto, PixelFormat::Rgba8Premul),
        (Pipeline::Auto, PixelFormat::Bgra8Premul),
        (Pipeline::F32, PixelFormat::Rgba8Premul),
        (Pipeline::Auto, PixelFormat::Rgba32FPremul),
    ] {
        for threaded in [false, true] {
            let mut params = params();
            params.pipeline = pipeline;
            if threaded {
                params.threads = Some(&pool);
            }
            tiles::tiles_match(&scene, &params, format)
                .unwrap_or_else(|e| panic!("{pipeline:?} into {format:?}: {e}"));
        }
    }
}

#[test]
fn windows_tile_exactly_under_any_tile_geometry() {
    let scene = layered();
    for (width, height) in [(1, 1), (7, 3), (16, 2), (64, 8)] {
        let mut params = params();
        params.tile = otf_2d_engine_raster::TileGeometry::new(width, height);
        for grid in [
            Grid {
                width: 5,
                height: 3,
                x: -1,
                y: -2,
                step_x: 5,
                step_y: 3,
            },
            Grid {
                width: W,
                height: 1,
                x: 0,
                y: 0,
                step_x: W,
                step_y: 1,
            },
        ] {
            tiles::grid_matches(&scene, &params, PixelFormat::Rgba8Premul, grid, None)
                .unwrap_or_else(|e| panic!("{width}×{height} tiles: {e}"));
        }
    }
}
