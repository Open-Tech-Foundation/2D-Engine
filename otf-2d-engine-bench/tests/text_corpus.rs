//! T4.3: the glyph cache's hit rate on the text benchmark corpus.

use otf_2d_engine_bench::text::{HEIGHT, WIDTH, font, page};
use otf_2d_engine_color::Color;
use otf_2d_engine_cpu::{CpuRenderer, PixelFormat, Pixmap, RenderParams};

#[test]
fn the_text_corpus_hits_the_glyph_cache_at_least_95_percent() {
    let fonts = [font()];
    let scene = page(&fonts[0]);
    let mut renderer = CpuRenderer::new();
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::from_srgb8(255, 255, 255, 255);
    params.fonts = Some(&fonts);

    let rate = |renderer: &CpuRenderer| {
        let stats = renderer.backend().cache_stats();
        stats.glyph_hits as f64 / (stats.glyph_hits + stats.glyph_misses) as f64
    };
    // The first frame alone: every distinct glyph, size and subpixel bucket
    // misses once, and the page's repetition carries the rest.
    let first = renderer
        .render(&scene, &mut pixmap.as_target(), &params)
        .expect("render");
    assert!(
        first.glyphs_cached + first.glyphs_rasterized > 3000,
        "{first:?}"
    );
    let first_rate = rate(&renderer);
    assert!(first_rate >= 0.95, "first frame hit rate {first_rate:.4}");
    // Nine more frames of the same page: nothing new to rasterize.
    for _ in 0..9 {
        let stats = renderer
            .render(&scene, &mut pixmap.as_target(), &params)
            .expect("render");
        assert_eq!(stats.glyphs_rasterized, 0);
    }
    let overall = rate(&renderer);
    assert!(overall >= 0.95, "hit rate over ten frames {overall:.4}");
    eprintln!("hit rate: first frame {first_rate:.4}, ten frames {overall:.4}");
}
