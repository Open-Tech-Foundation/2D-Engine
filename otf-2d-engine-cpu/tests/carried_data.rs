//! Data the scene carries for vector writers and the raster path must ignore:
//! source text (TV.6), print colours and overprint (TV.7), content tags
//! (TV.8). Each pair of scenes here differs only in that data, and must
//! render to the same bytes with the same statistics.
//!
//! Glyph runs are skipped by the renderer until M4 draws them, so for source
//! text this pins the contract now and checks it for real from T4.6 on, when
//! the same test starts rendering the runs.

use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams, RenderStats};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_scene::{
    FillRule, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SourceText, StrokeStyle,
};

const SIZE: u32 = 64;

fn render(build: impl FnOnce(&mut SceneBuilder<'_>)) -> (Vec<u8>, RenderStats) {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    let mut pixmap = Pixmap::new(SIZE, SIZE, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(SIZE, SIZE);
    params.base_color = Color::WHITE;
    let mut stats = CpuRenderer::new()
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    // Memory differs by the size of the carried data; that is not output.
    stats.peak_memory = 0;
    (pixmap.into_data(), stats)
}

/// Shapes around the carried data, so a difference would have something to
/// disturb.
fn surroundings(sb: &mut SceneBuilder<'_>) {
    let disc = PathBuilder::new()
        .circle(Point::new(32.0, 32.0), 20.0)
        .build();
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x204080ff),
        &disc,
    )
    .unwrap();
    let bar = PathBuilder::new()
        .rect(Rect::new(4.0, 40.0, 60.0, 48.0))
        .build();
    sb.stroke(
        &StrokeStyle::new(3.0),
        Affine::IDENTITY,
        &Paint::hex(0xc04020ff),
        &bar,
    )
    .unwrap();
}

fn run(sb: &mut SceneBuilder<'_>, text: Option<SourceText<'_>>) {
    let glyphs = [
        Glyph::new(3, 0.0, 0.0),
        Glyph::new(7, 9.0, 0.0),
        Glyph::new(4, 17.0, 0.0),
    ];
    sb.draw_glyphs(
        FontRef::new(0),
        14.0,
        Affine::translate(Vec2::new(8.0, 20.0)),
        &Paint::Solid(Color::BLACK),
        &glyphs,
        GlyphOptions::default(),
        text,
    )
    .unwrap();
}

#[test]
fn source_text_does_not_change_a_byte() {
    let plain = render(|sb| {
        surroundings(sb);
        run(sb, None);
    });
    let carried = render(|sb| {
        surroundings(sb);
        run(sb, Some(SourceText::with_clusters("நன்றி", &[0, 3, 12])));
    });
    assert!(plain.0 == carried.0, "source text changed the pixels");
    assert_eq!(plain.1, carried.1);
}
