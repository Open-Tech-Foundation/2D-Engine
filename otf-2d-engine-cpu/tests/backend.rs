//! The raster seam (TV.1, D-81): `Renderer` runs stage 2 and hands the
//! resolved frame to any `RasterBackend`.
//!
//! The golden corpus already renders through `CpuRenderer`, now an alias for
//! `Renderer<CpuBackend>`; these tests check the seam itself — that a
//! generic caller works, that the renderer adds nothing the backend would not
//! do driven by hand, that stage 2 sees the parameters, and that errors and
//! memory accounting pass through.

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{
    Capabilities, CpuBackend, CpuRenderer, PixelFormat, Pixmap, RasterBackend, RenderError,
    RenderParams, RenderStats, Renderer, Simd,
};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{
    ColorStop, Extend, FillRule, Paint, ResolveParams, ResolvedScene, Resolver, Scene,
    SceneBuilder, StrokeStyle,
};

const SIZE: u32 = 64;

fn solid(r: u8, g: u8, b: u8) -> Paint {
    Paint::Solid(Color::from_srgb8(r, g, b, 255).into())
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    PathBuilder::new().rect(Rect::new(x0, y0, x1, y1)).build()
}

fn scene_of(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

/// Every kind of work the CPU backend does: fills, a stroke, a gradient and
/// a path clip, which builds a mask.
fn busy_scene() -> Scene {
    scene_of(|sb| {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &solid(206, 68, 44),
            &rect(4.0, 4.0, 40.0, 30.0),
        )
        .unwrap();
        let stops = sb
            .intern_stops(&[
                ColorStop::new(0.0, Color::from_srgb8(0, 90, 200, 255)),
                ColorStop::new(1.0, Color::from_srgb8(250, 200, 0, 255)),
            ])
            .unwrap();
        let gradient = Paint::LinearGradient {
            start: Point::new(0.0, 0.0),
            end: Point::new(64.0, 0.0),
            stops,
            extend: Extend::Pad,
        };
        sb.push_layer(
            BlendMode::SrcOver,
            1.0,
            Affine::IDENTITY,
            Some(
                &PathBuilder::new()
                    .move_to(Point::new(32.0, 8.0))
                    .line_to(Point::new(60.0, 56.0))
                    .line_to(Point::new(4.0, 56.0))
                    .close()
                    .build(),
            ),
        )
        .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &gradient,
            &rect(0.0, 20.0, 64.0, 64.0),
        )
        .unwrap();
        sb.pop_layer().unwrap();
        sb.stroke(
            &StrokeStyle::new(3.0),
            Affine::IDENTITY,
            &solid(20, 120, 60),
            &PathBuilder::new()
                .move_to(Point::new(6.0, 50.0))
                .quad_to(Point::new(32.0, 0.0), Point::new(58.0, 50.0))
                .build(),
        )
        .unwrap();
    })
}

fn params() -> RenderParams<'static> {
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    params
}

/// A caller written against the trait alone.
fn frame<B: RasterBackend>(
    renderer: &mut Renderer<B>,
    scene: &Scene,
    target: &mut B::Target<'_>,
    params: &RenderParams<'_>,
) -> Result<RenderStats, B::Error> {
    renderer.render(scene, target, params)
}

#[test]
fn a_generic_caller_renders_the_cpu_backend_through_the_trait() {
    let scene = scene_of(|sb| {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &solid(255, 0, 0),
            &rect(8.0, 8.0, 24.0, 24.0),
        )
        .unwrap();
    });
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut renderer: Renderer<CpuBackend> = Renderer::new();
    let stats = frame(&mut renderer, &scene, &mut pixmap.as_target(), &params()).unwrap();
    assert_eq!(stats.draws_resolved, 1);
    assert_eq!(pixmap.pixel(16, 16), Some([255, 0, 0, 255]));
    assert_eq!(pixmap.pixel(2, 2), Some([255, 255, 255, 255]));
}

#[test]
fn the_renderer_matches_the_backend_driven_by_hand() {
    let scene = busy_scene();
    let params = params();

    let mut through = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut renderer = CpuRenderer::new();
    let via_renderer = renderer
        .render(&scene, &mut through.as_target(), &params)
        .unwrap();

    let mut by_hand = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut resolver = Resolver::default();
    let mut backend = CpuBackend::new();
    let resolved = resolver.resolve(
        &scene,
        &ResolveParams::new(Rect::new(0.0, 0.0, SIZE as f64, SIZE as f64)),
    );
    let via_backend = backend
        .rasterize(&resolved, &mut by_hand.as_target(), &params)
        .unwrap();

    assert_eq!(through.data(), by_hand.data(), "the seam changed a pixel");
    assert!(via_renderer.clip_masks == 1 && via_renderer.draws_masked == 1);
    assert_eq!(
        RenderStats {
            peak_memory: 0,
            ..via_renderer
        },
        RenderStats {
            peak_memory: 0,
            ..via_backend
        },
        "the seam changed what the backend did"
    );
    assert_eq!(
        via_renderer.peak_memory,
        via_backend.peak_memory + resolver.memory_usage(),
        "peak memory is the backend's plus stage 2's"
    );
}

/// Counts what stage 2 hands over, draws nothing.
#[derive(Default)]
struct Recording {
    frames: usize,
    draws: usize,
    culled: usize,
    transforms: Vec<Affine>,
    fail: bool,
}

#[derive(Debug, PartialEq)]
struct Refused;

impl RasterBackend for Recording {
    type Target<'t> = Vec<u8>;
    type Error = Refused;

    fn rasterize(
        &mut self,
        resolved: &ResolvedScene<'_>,
        target: &mut Vec<u8>,
        _params: &RenderParams<'_>,
    ) -> Result<RenderStats, Refused> {
        if self.fail {
            return Err(Refused);
        }
        self.frames += 1;
        self.draws = resolved.draws().len();
        self.culled = resolved.stats().culled;
        self.transforms = resolved.draws().iter().map(|d| d.transform).collect();
        target.push(1);
        Ok(RenderStats {
            draws_resolved: self.draws,
            ..RenderStats::default()
        })
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::NONE
    }

    fn memory_usage(&self) -> usize {
        0
    }
}

/// One rect inside the surface, one far outside it.
fn inside_and_outside() -> Scene {
    scene_of(|sb| {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &rect(4.0, 4.0, 12.0, 12.0),
        )
        .unwrap();
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &solid(0, 0, 0),
            &rect(500.0, 500.0, 520.0, 520.0),
        )
        .unwrap();
    })
}

#[test]
fn stage_2_resolves_over_the_surface_in_the_params() {
    let scene = inside_and_outside();
    let mut renderer = Renderer::with_backend(Recording::default());
    let mut target = Vec::new();
    let stats = renderer.render(&scene, &mut target, &params()).unwrap();
    assert_eq!(stats.draws_resolved, 1);
    assert_eq!(renderer.backend().culled, 1, "the far rect is culled");
    assert_eq!(target, [1], "the backend got the caller's target");

    // A larger surface keeps both.
    renderer
        .render(&scene, &mut target, &RenderParams::new(1024, 1024))
        .unwrap();
    assert_eq!(
        (renderer.backend().draws, renderer.backend().culled),
        (2, 0)
    );
    assert_eq!(renderer.backend().frames, 2);
}

#[test]
fn stage_2_honours_damage_and_the_device_transform() {
    let scene = inside_and_outside();
    let mut renderer = Renderer::with_backend(Recording::default());
    let mut target = Vec::new();

    let mut damaged = params();
    damaged.damage = Some(Rect::new(32.0, 32.0, 64.0, 64.0));
    renderer.render(&scene, &mut target, &damaged).unwrap();
    assert_eq!(renderer.backend().draws, 0, "nothing lies in the damage");

    let mut scaled = params();
    scaled.transform = Affine::scale(2.0);
    renderer.render(&scene, &mut target, &scaled).unwrap();
    assert_eq!(renderer.backend().transforms, [Affine::scale(2.0)]);
}

#[test]
fn a_backend_error_reaches_the_caller_unchanged() {
    let scene = inside_and_outside();
    let mut renderer = Renderer::with_backend(Recording {
        fail: true,
        ..Recording::default()
    });
    let mut target = Vec::new();
    assert_eq!(
        renderer.render(&scene, &mut target, &params()),
        Err(Refused)
    );
    assert!(target.is_empty());
    renderer.backend_mut().fail = false;
    assert!(renderer.render(&scene, &mut target, &params()).is_ok());
    assert_eq!(renderer.into_backend().frames, 1);
}

#[test]
fn the_cpu_backend_checks_the_target_through_the_renderer() {
    let mut pixmap = Pixmap::new(SIZE / 2, SIZE, PixelFormat::Rgba8Premul);
    let result = CpuRenderer::new().render(&busy_scene(), &mut pixmap.as_target(), &params());
    assert_eq!(
        result,
        Err(RenderError::TargetSize {
            expected: (SIZE, SIZE),
            found: (SIZE / 2, SIZE),
        })
    );
}

#[test]
fn the_cpu_backend_says_what_it_draws() {
    let capabilities = CpuBackend::new().capabilities();
    assert!(capabilities.u8_pipeline && !capabilities.f32_pipeline);
    assert!(capabilities.path_clips && capabilities.strokes && capabilities.gradients);
    assert!(capabilities.threads);
    // Not yet: T3.6, T3.7 and M4.
    assert!(!capabilities.images && !capabilities.layers && !capabilities.glyphs);
    assert_eq!(capabilities.simd, Simd::detect());
    assert_eq!(Capabilities::NONE, Capabilities::default());
}

#[test]
fn memory_usage_counts_stage_2_and_the_backend() {
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut renderer = CpuRenderer::new();
    let stats = renderer
        .render(&busy_scene(), &mut pixmap.as_target(), &params())
        .unwrap();
    assert_eq!(stats.peak_memory, renderer.memory_usage());
    assert!(renderer.memory_usage() > renderer.backend().memory_usage());
}
