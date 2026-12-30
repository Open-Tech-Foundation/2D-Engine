//! T2.3 + T2.4 acceptance tests for stage 6.
//!
//! A run of pixels must blend bit for bit as each does alone (I-5), and the u8
//! pipeline must stay within tolerance of the linear `f32` model it is a fast path for
//! (Doc 01 §7).

use otf_2d_engine_color::{BlendSpace, Color, ColorSpace, linear_to_srgb8, srgb8_to_linear};
use otf_2d_engine_raster::{
    Binner, FineTables, PixelFormat, Segment, SolidPaint, Striper, SurfaceSize, TargetMut,
    TileGeometry, render_solid, render_solid_paint,
};
use otf_2d_engine_scene::FillRule;

fn polygon(points: &[(f32, f32)]) -> Vec<Segment> {
    (0..points.len())
        .map(|i| {
            let (x0, y0) = points[i];
            let (x1, y1) = points[(i + 1) % points.len()];
            Segment::new(x0, y0, x1, y1)
        })
        .collect()
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Segment> {
    polygon(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

/// Renders one solid fill onto a background, returning the pixel bytes.
fn render(
    segments: &[Segment],
    color: Color,
    background: Color,
    surface: SurfaceSize,
    format: PixelFormat,
    tables: &FineTables,
) -> Vec<u8> {
    let mut binner = Binner::new();
    let bins = binner.bin(segments, TileGeometry::new(16, 4), surface);
    let mut striper = Striper::new();
    let strips = striper.generate(&bins, FillRule::NonZero);

    let mut data = vec![0u8; (surface.width * surface.height) as usize * 4];
    let mut target =
        TargetMut::new(&mut data, surface.width, surface.height, format).expect("target");
    target.clear(background, tables);
    render_solid(&mut target, &strips, color, tables, None);
    data
}

fn white() -> Color {
    Color::from_srgb8(255, 255, 255, 255)
}

fn black() -> Color {
    Color::from_srgb8(0, 0, 0, 255)
}

fn pixel(data: &[u8], surface: SurfaceSize, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * surface.width + x) * 4) as usize;
    [data[at], data[at + 1], data[at + 2], data[at + 3]]
}

// ------------------------------------------------------------ bit-identity

/// The core of I-5: a pixel blended in a run, by whatever the compiler made of
/// the loop, must hold what it does blended alone — for every combination of
/// destination byte and coverage, not merely the ones a corpus of pictures
/// happens to contain.
///
/// The sweep is exhaustive in both — 256 destinations × 256 coverages — because
/// the interesting divergences are exact ties in the fixed-point rounding, and
/// a sampled sweep walks straight past them.
#[test]
fn every_destination_and_coverage_blends_in_a_run_as_it_does_alone() {
    let coverage: Vec<u8> = (0..=255u8).collect();
    for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
        let tables = FineTables::for_space(space);
        for format in [PixelFormat::Rgba8Premul, PixelFormat::Bgra8Premul] {
            for paint_color in [
                Color::from_srgb8(0, 0, 0, 255),
                Color::from_srgb8(255, 255, 255, 255),
                Color::from_srgb8(255, 0, 0, 255),
                Color::from_srgb8(31, 97, 200, 128),
                Color::from_srgb8(200, 10, 90, 1),
                Color::from_srgb8(0, 0, 0, 0),
                Color::from_srgb8(188, 188, 188, 128),
            ] {
                let paint = SolidPaint::new(paint_color, format, &tables);
                for destination in 0..=255u8 {
                    let mut run = vec![destination; coverage.len() * 4];
                    let mut alone = run.clone();
                    blend_span(&mut run, &paint, &tables, &coverage, format);
                    for (pixel, cov) in alone.as_chunks_mut::<4>().0.iter_mut().zip(&coverage) {
                        let cov = core::slice::from_ref(cov);
                        blend_span(pixel, &paint, &tables, cov, format);
                    }
                    assert_eq!(
                        run, alone,
                        "dst {destination}, {format:?}, {space:?}, {paint_color:?}"
                    );
                }
            }
        }
    }
}

/// A vectorized loop leaves the pixels past its last whole vector to another,
/// so the seam between them needs its own sweep: at every width, with one
/// coverage throughout and with a different one at each pixel.
#[test]
fn every_width_blends_in_a_run_as_its_pixels_do_alone() {
    let tables = FineTables::new();
    let format = PixelFormat::Rgba8Premul;
    let paint = SolidPaint::new(Color::from_srgb8(31, 97, 200, 200), format, &tables);

    for width in (1..40usize).chain([95, 96, 97, 130]) {
        let varied: Vec<u8> = (0..width).map(|i| ((i * 37 + 11) % 256) as u8).collect();
        for coverage in [varied, vec![90; width], vec![255; width]] {
            for destination in [0u8, 1, 17, 128, 200, 254, 255] {
                let mut run = vec![destination; width * 4];
                let mut alone = run.clone();
                blend_span(&mut run, &paint, &tables, &coverage, format);
                for (pixel, cov) in alone.as_chunks_mut::<4>().0.iter_mut().zip(&coverage) {
                    let cov = core::slice::from_ref(cov);
                    blend_span(pixel, &paint, &tables, cov, format);
                }
                assert_eq!(run, alone, "width {width}, dst {destination}");
            }
        }
    }
}

/// Runs one coverage span through stage 6. The point is the blend, not the
/// path that reached it.
fn blend_span(
    data: &mut [u8],
    paint: &SolidPaint,
    tables: &FineTables,
    coverage: &[u8],
    format: PixelFormat,
) {
    let width = coverage.len() as u32;
    let mut striper = Striper::new();
    let strips = striper.from_coverage(coverage, width);
    let mut target = TargetMut::new(data, width, 1, format).expect("target");
    render_solid_paint(&mut target, &strips, paint, tables, None);
}

// ------------------------------------------------------------ correctness

#[test]
fn full_coverage_by_an_opaque_paint_writes_the_paint_exactly() {
    let tables = FineTables::new();
    let surface = SurfaceSize::new(16, 16);
    let color = Color::from_srgb8(37, 200, 91, 255);
    let data = render(
        &rect(0.0, 0.0, 16.0, 16.0),
        color,
        white(),
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    for &chunk in data.as_chunks::<4>().0 {
        assert_eq!(chunk, [37, 200, 91, 255]);
    }
}

#[test]
fn zero_coverage_leaves_the_destination_bit_identical() {
    let tables = FineTables::new();
    let surface = SurfaceSize::new(32, 32);
    let background = Color::from_srgb8(17, 200, 43, 255);
    let data = render(
        &rect(40.0, 40.0, 50.0, 50.0),
        black(),
        background,
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    for &chunk in data.as_chunks::<4>().0 {
        assert_eq!(chunk, [17, 200, 43, 255], "an untouched pixel changed");
    }
}

#[test]
fn the_channel_order_follows_the_format() {
    let tables = FineTables::new();
    let surface = SurfaceSize::new(8, 8);
    let color = Color::from_srgb8(10, 20, 30, 255);
    let rgba = render(
        &rect(0.0, 0.0, 8.0, 8.0),
        color,
        white(),
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    let bgra = render(
        &rect(0.0, 0.0, 8.0, 8.0),
        color,
        white(),
        surface,
        PixelFormat::Bgra8Premul,
        &tables,
    );
    assert_eq!(pixel(&rgba, surface, 0, 0), [10, 20, 30, 255]);
    assert_eq!(pixel(&bgra, surface, 0, 0), [30, 20, 10, 255]);
}

#[test]
fn blending_happens_in_linear_light_not_in_srgb_space() {
    // Half-covered black over white. Compositing the bytes directly would give
    // 128; the linear-light answer is the sRGB encoding of 0.5, which is 188.
    // This single number is the difference D-31 exists to protect.
    let tables = FineTables::new();
    let surface = SurfaceSize::new(8, 8);
    let data = render(
        &rect(0.0, 0.0, 4.0, 8.0),
        black(),
        white(),
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    // Column 3 is fully covered, column 4 is not covered; use a half-covered
    // strip instead.
    let half = render(
        &rect(0.0, 0.0, 3.5, 8.0),
        black(),
        white(),
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    assert_eq!(pixel(&data, surface, 0, 0), [0, 0, 0, 255]);
    let edge = pixel(&half, surface, 3, 0);
    let expected = linear_to_srgb8(0.5);
    assert!(
        (edge[0] as i32 - expected as i32).abs() <= 1,
        "half coverage gave {edge:?}, linear light says {expected}"
    );
    assert!(edge[0] > 150, "this looks like an sRGB-space blend");
}

/// The u8 pipeline is a fast path for the linear `f32` model, so it has to
/// agree with it. This computes the reference in `f32` and compares.
#[test]
fn the_u8_pipeline_matches_an_f32_reference() {
    let tables = FineTables::new();
    let width = 256u32;

    for paint_color in [
        Color::from_srgb8(0, 0, 0, 255),
        Color::from_srgb8(255, 255, 255, 255),
        Color::from_srgb8(64, 160, 255, 255),
        Color::from_srgb8(200, 40, 10, 128),
        Color::from_srgb8(9, 240, 130, 40),
    ] {
        for background in [0u8, 1, 64, 128, 200, 255] {
            let paint = SolidPaint::new(paint_color, PixelFormat::Rgba8Premul, &tables);
            let coverage: Vec<u8> = (0..width).map(|i| i as u8).collect();
            let mut data = vec![background; width as usize * 4];
            let mut striper = Striper::new();
            let strips = striper.from_coverage(&coverage, width);
            let mut target =
                TargetMut::new(&mut data, width, 1, PixelFormat::Rgba8Premul).expect("target");
            render_solid_paint(&mut target, &strips, &paint, &tables, None);

            let source = paint_color.convert_to(ColorSpace::Srgb).to_premul();
            for (index, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
                let cov = coverage[index] as f32 / 255.0;
                let inverse = 1.0 - source[3] * cov;
                for channel in 0..3 {
                    let reference = source[channel] * cov + srgb8_to_linear(background) * inverse;
                    let expected = linear_to_srgb8(reference);
                    let error = (chunk[channel] as i32 - expected as i32).abs();
                    assert!(
                        error <= 1,
                        "{paint_color:?} over {background} at coverage {}: got {} want {expected}",
                        coverage[index],
                        chunk[channel]
                    );
                }
            }
        }
    }
}

#[test]
fn compositing_a_translucent_paint_accumulates_alpha() {
    let tables = FineTables::new();
    let surface = SurfaceSize::new(8, 8);
    let transparent = Color::from_rgba_f32(0.0, 0.0, 0.0, 0.0);
    let half = Color::from_srgb8(255, 255, 255, 128);
    let data = render(
        &rect(0.0, 0.0, 8.0, 8.0),
        half,
        transparent,
        surface,
        PixelFormat::Rgba8Premul,
        &tables,
    );
    let got = pixel(&data, surface, 0, 0);
    assert_eq!(got[3], 128, "alpha did not composite");
}

#[test]
fn a_target_must_be_large_enough() {
    let mut data = vec![0u8; 16];
    assert!(TargetMut::new(&mut data, 8, 8, PixelFormat::Rgba8Premul).is_err());
    let mut data = vec![0u8; 8 * 8 * 4];
    assert!(TargetMut::new(&mut data, 8, 8, PixelFormat::Rgba8Premul).is_ok());
    let mut data = vec![0u8; 8 * 8 * 4];
    assert!(TargetMut::with_stride(&mut data, 8, 8, 4, PixelFormat::Rgba8Premul).is_err());
}

#[test]
fn a_strided_target_writes_only_its_own_rows() {
    let tables = FineTables::new();
    let stride = 8 * 4 + 16;
    let mut data = vec![0xccu8; stride * 4];
    {
        let mut target = TargetMut::with_stride(&mut data, 8, 4, stride, PixelFormat::Rgba8Premul)
            .expect("target");
        target.clear(black(), &tables);
    }
    for row in 0..4 {
        let start = row * stride;
        assert!(data[start..start + 32].iter().all(|&b| b != 0xcc));
        assert!(
            data[start + 32..start + stride].iter().all(|&b| b == 0xcc),
            "padding after row {row} was written"
        );
    }
}

/// Reports what stage 6 costs a pixel. Not asserted: a throughput
/// threshold on a shared machine is a flaky test, and T2.4's criteria are
/// about correctness, not speed. Recorded so the number is
/// visible rather than assumed.
#[test]
#[ignore = "wall-clock measurement; run with --ignored"]
fn report_blend_throughput() {
    let tables = FineTables::new();
    let surface = SurfaceSize::new(1920, 1080);
    let segments = rect(0.5, 0.5, 1919.5, 1079.5);
    let mut binner = Binner::new();
    let bins = binner.bin(&segments, TileGeometry::DEFAULT, surface);
    let mut striper = Striper::new();
    let strips = striper.generate(&bins, FillRule::NonZero);

    for (label, color) in [
        ("translucent", Color::from_srgb8(20, 40, 200, 160)),
        ("opaque", Color::from_srgb8(20, 40, 200, 255)),
    ] {
        let paint = SolidPaint::new(color, PixelFormat::Rgba8Premul, &tables);
        let mut data = vec![0u8; (surface.width * surface.height) as usize * 4];
        let mut target = TargetMut::new(
            &mut data,
            surface.width,
            surface.height,
            PixelFormat::Rgba8Premul,
        )
        .expect("target");
        render_solid_paint(&mut target, &strips, &paint, &tables, None);
        let best = (0..7)
            .map(|_| {
                let start = std::time::Instant::now();
                render_solid_paint(&mut target, &strips, &paint, &tables, None);
                start.elapsed()
            })
            .min()
            .expect("seven runs");
        let pixels = (surface.width * surface.height) as f64;
        println!(
            "{label}: {best:?} ({:.2} ns/pixel)",
            best.as_secs_f64() * 1e9 / pixels
        );
    }

    // The per-pixel-coverage path, which no map can collapse: this is what an
    // antialiased edge costs.
    let width = 4096u32;
    let coverage: Vec<u8> = (0..width).map(|i| (i % 255) as u8 + 1).collect();
    let paint = SolidPaint::new(
        Color::from_srgb8(20, 40, 200, 160),
        PixelFormat::Rgba8Premul,
        &tables,
    );
    let mut striper = Striper::new();
    let strips = striper.from_coverage(&coverage, width);
    let mut data = vec![128u8; width as usize * 4];
    let mut target = TargetMut::new(&mut data, width, 1, PixelFormat::Rgba8Premul).expect("target");
    render_solid_paint(&mut target, &strips, &paint, &tables, None);
    let best = (0..2000)
        .map(|_| {
            let start = std::time::Instant::now();
            render_solid_paint(&mut target, &strips, &paint, &tables, None);
            start.elapsed()
        })
        .min()
        .expect("runs");
    println!(
        "varying coverage: {best:?} ({:.2} ns/pixel)",
        best.as_secs_f64() * 1e9 / width as f64
    );
}
