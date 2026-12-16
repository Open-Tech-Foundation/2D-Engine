//! Images end to end (T3.6, D-85).
//!
//! The golden cases show what each sampler does under each kind of transform;
//! the tests around them state, byte for byte where it can be worked out on
//! paper, what must hold: an image drawn at identity comes back exactly, a
//! missing or malformed image fails the render before a pixel is written, the
//! choice of threads and kernels changes nothing, a steady-state frame
//! allocates nothing, and no transform makes the sampler panic.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{
    CpuRenderer, FineTables, ImageError, ImageSource, ImageView, PixelFormat, Pixmap,
    RasterBackend, RenderError, RenderParams, Simd, ThreadPool,
};
use otf_2d_engine_geom::{Affine, PathBuilder, Point, Rect, Vec2};
use otf_2d_engine_raster::encode_color;
use otf_2d_engine_scene::{
    FillRule, ImageRef, Paint, Sampling, Scene, SceneBuilder, StrokeStyle, TransformRef,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{background, ink, rect, star};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

/// Texels along each side of the test image.
const TEX: u32 = 16;

/// The opaque test image, in RGBA.
const OPAQUE: ImageRef = ImageRef::new(0);
/// The same picture with alpha running from opaque to clear, in RGBA.
const TRANSLUCENT: ImageRef = ImageRef::new(1);
/// The opaque image again, stored BGRA.
const OPAQUE_BGRA: ImageRef = ImageRef::new(2);

/// A 16×16 picture every texel of which differs from its neighbours: red
/// runs across, green down, blue against both, and a dark cross marks the
/// middle so a flip or a half-texel shift shows. With `translucent`, alpha
/// cycles through five levels from opaque to clear along the diagonals.
///
/// The bytes follow the target convention (D-85), so they are made with
/// the encoder the renderer itself uses.
fn texture(format: PixelFormat, translucent: bool) -> Vec<u8> {
    let tables = FineTables::new();
    let mut bytes = Vec::with_capacity((TEX * TEX * 4) as usize);
    for y in 0..TEX {
        for x in 0..TEX {
            let cross = x == TEX / 2 || y == TEX / 2;
            let (r, g, b) = if cross {
                (20, 24, 30)
            } else {
                (
                    (x * 16 + 8) as u8,
                    (y * 16 + 8) as u8,
                    (255 - (x + y) * 8) as u8,
                )
            };
            let a = if translucent {
                [255, 192, 128, 64, 0][((x + y) % 5) as usize]
            } else {
                255
            };
            bytes.extend(encode_color(Color::from_srgb8(r, g, b, a), format, &tables));
        }
    }
    bytes
}

/// The three test images, owned, for the views to borrow.
struct Textures {
    opaque: Vec<u8>,
    translucent: Vec<u8>,
    opaque_bgra: Vec<u8>,
}

impl Textures {
    fn new() -> Textures {
        Textures {
            opaque: texture(PixelFormat::Rgba8Premul, false),
            translucent: texture(PixelFormat::Rgba8Premul, true),
            opaque_bgra: texture(PixelFormat::Bgra8Premul, false),
        }
    }

    /// The registry: indexed by `OPAQUE`, `TRANSLUCENT` and `OPAQUE_BGRA`.
    fn views(&self) -> [ImageView<'_>; 3] {
        [
            ImageView::new(&self.opaque, TEX, TEX, PixelFormat::Rgba8Premul),
            ImageView::new(&self.translucent, TEX, TEX, PixelFormat::Rgba8Premul),
            ImageView::new(&self.opaque_bgra, TEX, TEX, PixelFormat::Bgra8Premul),
        ]
    }
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

/// How a test renders.
struct Setup<'a> {
    width: u32,
    height: u32,
    base: Color,
    format: PixelFormat,
    images: Option<&'a dyn ImageSource>,
    simd: Simd,
    threads: Option<&'a dyn ThreadPool>,
}

impl<'a> Setup<'a> {
    fn new(width: u32, height: u32, images: &'a dyn ImageSource) -> Setup<'a> {
        Setup {
            width,
            height,
            base: background(),
            format: PixelFormat::Rgba8Premul,
            images: Some(images),
            simd: Simd::detect(),
            threads: None,
        }
    }

    fn render(&self, scene: &Scene) -> Result<Vec<u8>, RenderError> {
        let mut pixmap = Pixmap::new(self.width, self.height, self.format);
        self.render_into(scene, &mut pixmap)?;
        Ok(pixmap.into_data())
    }

    fn render_into(&self, scene: &Scene, pixmap: &mut Pixmap) -> Result<(), RenderError> {
        let mut params = RenderParams::new(self.width, self.height);
        params.base_color = self.base;
        params.simd = self.simd;
        params.threads = self.threads;
        params.images = self.images;
        CpuRenderer::new().render(scene, &mut pixmap.as_target(), &params)?;
        support::pipelines_agree(scene, &params, self.format, pixmap.data())
            .expect("u8 and f32 agree");
        support::tiles::tiles_match(scene, &params, self.format).expect("tiles match the whole");
        Ok(())
    }
}

fn at(data: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

fn translate(x: f64, y: f64) -> Affine {
    Affine::translate(Vec2::new(x, y))
}

// ------------------------------------------------------------ golden cases

const GOLDEN_W: u32 = 112;
const GOLDEN_H: u32 = 56;

/// Renders a golden case over the white background, with the three test
/// images lent.
fn golden(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<Image, String> {
    let textures = Textures::new();
    let views = textures.views();
    let data = Setup::new(GOLDEN_W, GOLDEN_H, &views)
        .render(&scene(build))
        .map_err(|e| format!("render failed: {e}"))?;
    Image::from_rgba8(GOLDEN_W, GOLDEN_H, data).map_err(|e| format!("{e}"))
}

/// The opaque image placed by `place` twice: nearest in the left half,
/// bilinear in the right, each half's origin at its top-left corner.
fn both_samplers(sb: &mut SceneBuilder<'_>, place: Affine) {
    for (index, sampling) in [Sampling::Nearest, Sampling::Bilinear]
        .into_iter()
        .enumerate()
    {
        let half = translate(index as f64 * 56.0, 0.0);
        sb.draw_image(OPAQUE, place.then(half), sampling, 1.0)
            .expect("image");
    }
}

/// Turns the 16-texel image `radians` about its own centre, at `scale`,
/// centred in a 56×56 half.
fn turned(scale: f64, radians: f64) -> Affine {
    Affine::scale(scale)
        .then(translate(-8.0 * scale, -8.0 * scale))
        .then(Affine::rotate(radians))
        .then(translate(28.0, 28.0))
}

/// A case's name and builder, kept so the SVG round trip can read it.
type Case = (&'static str, fn(&mut SceneBuilder<'_>));

macro_rules! golden_cases {
    ($suite:expr, $cases:expr; $( $name:ident = $build:expr; )*) => {
        $(
            fn $name(_bypass_caches: bool) -> Result<Image, String> {
                golden($build)
            }
            $suite.register(GoldenCase::new(stringify!($name), $name));
            let build: fn(&mut SceneBuilder<'_>) = $build;
            $cases.push((stringify!($name), build));
        )*
    };
}

fn suite() -> GoldenSuite {
    corpus().0
}

fn corpus() -> (GoldenSuite, Vec<Case>) {
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    let mut cases: Vec<Case> = Vec::new();
    golden_cases! { suite, cases;
        image_identity = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::IDENTITY);
        };
        image_integer_offset = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, translate(21.0, 19.0));
        };
        image_scaled_up_two = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::scale(2.0).then(translate(12.0, 12.0)));
        };
        image_scaled_up_three = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::scale(3.0).then(translate(4.0, 4.0)));
        };
        image_scaled_down_half = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::scale(0.5).then(translate(24.0, 24.0)));
        };
        image_non_uniform_scale = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::scale_non_uniform(3.0, 1.25).then(translate(4.25, 17.5)));
        };
        image_rotated_thirty_degrees = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, turned(2.0, 30f64.to_radians()));
        };
        image_skewed = |sb: &mut SceneBuilder<'_>| {
            both_samplers(sb, Affine::scale(2.0).then(Affine::skew(0.5, 0.2)).then(translate(4.0, 3.0)));
        };
        image_with_alpha = |sb: &mut SceneBuilder<'_>| {
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(0.0, 20.0, 112.0, 36.0))
                .expect("fill");
            sb.draw_image(OPAQUE, turned(2.5, 0.2), Sampling::Bilinear, 0.6).expect("image");
            sb.draw_image(OPAQUE, Affine::scale(2.5).then(translate(68.0, 8.0)), Sampling::Nearest, 0.3)
                .expect("image");
        };
        image_paint_fills_a_star = |sb: &mut SceneBuilder<'_>| {
            // The star reaches past the image, whose paint is transparent
            // beyond its own rectangle: only the part over the image shows.
            let transform = sb.intern_transform(Affine::scale(2.5).then(translate(36.0, 8.0)))
                .expect("transform");
            let paint = Paint::Image { image: OPAQUE, sampling: Sampling::Bilinear, transform };
            sb.fill(FillRule::NonZero, Affine::IDENTITY, &paint, &star((56.0, 28.0), 27.0, 5))
                .expect("fill");
        };
        image_paint_strokes_a_path = |sb: &mut SceneBuilder<'_>| {
            // The paint is placed in the path's space, so the draw's own
            // transform moves and scales it with the stroke.
            let transform = sb.intern_transform(Affine::scale(2.0)).expect("transform");
            let paint = Paint::Image { image: OPAQUE, sampling: Sampling::Nearest, transform };
            let mut b = PathBuilder::new();
            b.move_to(Point::new(2.0, 26.0));
            b.curve_to(Point::new(8.0, -4.0), Point::new(24.0, 34.0), Point::new(30.0, 4.0));
            sb.stroke(&StrokeStyle::new(5.0), Affine::scale(1.6).then(translate(30.0, 2.0)), &paint, &b.build())
                .expect("stroke");
        };
        image_under_a_rect_clip = |sb: &mut SceneBuilder<'_>| {
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&rect(14.5, 10.25, 97.75, 41.5)))
                .expect("clip");
            sb.draw_image(OPAQUE, Affine::scale_non_uniform(6.0, 3.0).then(translate(8.0, 4.0)), Sampling::Bilinear, 1.0)
                .expect("image");
            sb.pop_layer().expect("pop");
        };
        image_under_two_path_clips = |sb: &mut SceneBuilder<'_>| {
            let disc = PathBuilder::new().circle(Point::new(48.0, 28.0), 26.0).build();
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&disc)).expect("clip");
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, Some(&star((64.0, 28.0), 30.0, 7)))
                .expect("clip");
            sb.draw_image(OPAQUE, turned(3.0, -0.4).then(translate(28.0, 0.0)), Sampling::Bilinear, 1.0)
                .expect("image");
            sb.pop_layer().expect("pop");
            sb.pop_layer().expect("pop");
        };
        image_translucent_texels = |sb: &mut SceneBuilder<'_>| {
            // Stripes underneath, so every alpha level shows what it lets
            // through; nearest left, bilinear right.
            for index in 0..7 {
                let x = index as f64 * 16.0;
                sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &rect(x, 0.0, x + 8.0, 56.0))
                    .expect("fill");
            }
            for (index, sampling) in [Sampling::Nearest, Sampling::Bilinear].into_iter().enumerate() {
                let place = Affine::scale(3.0).then(translate(4.0 + index as f64 * 56.0, 4.0));
                sb.draw_image(TRANSLUCENT, place, sampling, 1.0).expect("image");
            }
        };
        image_bgra_source = |sb: &mut SceneBuilder<'_>| {
            for (index, sampling) in [Sampling::Nearest, Sampling::Bilinear].into_iter().enumerate() {
                let place = turned(2.0, 30f64.to_radians()).then(translate(index as f64 * 56.0, 0.0));
                sb.draw_image(OPAQUE_BGRA, place, sampling, 1.0).expect("image");
            }
        };
    }
    (suite, cases)
}

/// The test picture as a PNG file, straight alpha: what a caller hands the
/// SVG writer for the same image.
fn texture_png(translucent: bool) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((TEX * TEX * 4) as usize);
    for y in 0..TEX {
        for x in 0..TEX {
            let cross = x == TEX / 2 || y == TEX / 2;
            let (r, g, b) = if cross {
                (20, 24, 30)
            } else {
                (
                    (x * 16 + 8) as u8,
                    (y * 16 + 8) as u8,
                    (255 - (x + y) * 8) as u8,
                )
            };
            let a = if translucent {
                [255, 192, 128, 64, 0][((x + y) % 5) as usize]
            } else {
                255
            };
            rgba.extend([r, g, b, a]);
        }
    }
    svg_round_trip::png(TEX, TEX, &rgba)
}

/// Every image golden, written to SVG with the pictures as PNG files and
/// rendered back, matches its own render within the parity tolerance
/// (`svg_round_trip`). An image paint has no SVG 1.1 form the writer uses,
/// so those two cases are refused, by name.
#[test]
fn the_image_goldens_survive_svg() {
    let textures = Textures::new();
    let views = textures.views();
    let (opaque, translucent) = (texture_png(false), texture_png(true));
    let lent = svg_round_trip::Lent {
        fonts: None,
        images: Some(&views),
        files: vec![
            otf_2d_engine_svg::EncodedImage::new(&opaque, TEX, TEX),
            otf_2d_engine_svg::EncodedImage::new(&translucent, TEX, TEX),
            otf_2d_engine_svg::EncodedImage::new(&opaque, TEX, TEX),
        ],
        ..Default::default()
    };
    let refused = ["image_paint_fills_a_star", "image_paint_strokes_a_path"];
    let (_, cases) = corpus();
    for (name, build) in cases {
        let scene = svg_round_trip::pixel_scene(build);
        let result = svg_round_trip::round_trip(&scene, GOLDEN_W, GOLDEN_H, &lent);
        if refused.contains(&name) {
            let error = result.expect_err(name);
            assert!(
                error.contains("a path painted with an image"),
                "{name}: {error}"
            );
        } else {
            result.unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}

#[test]
fn image_golden_corpus() {
    let suite = suite();
    assert!(suite.len() >= 15, "the image corpus has {}", suite.len());
    suite.run_or_panic();
}

#[test]
fn a_bgra_image_renders_exactly_as_its_rgba_twin() {
    let draw = |image| {
        move |sb: &mut SceneBuilder<'_>| {
            for (index, sampling) in [Sampling::Nearest, Sampling::Bilinear]
                .into_iter()
                .enumerate()
            {
                let place =
                    turned(2.0, 30f64.to_radians()).then(translate(index as f64 * 56.0, 0.0));
                sb.draw_image(image, place, sampling, 1.0).expect("image");
            }
        }
    };
    let rgba = golden(draw(OPAQUE)).expect("rgba");
    let bgra = golden(draw(OPAQUE_BGRA)).expect("bgra");
    assert!(rgba.data() == bgra.data());
}

// ------------------------------------------------------------ exactness

#[test]
fn at_identity_and_whole_pixel_offsets_both_samplers_return_the_source_bytes() {
    let textures = Textures::new();
    let views = textures.views();
    for sampling in [Sampling::Nearest, Sampling::Bilinear] {
        for (dx, dy) in [(0u32, 0u32), (3, 5), (17, 2)] {
            for image in [OPAQUE, TRANSLUCENT] {
                let mut setup = Setup::new(40, 24, &views);
                setup.base = Color::TRANSPARENT;
                let data = setup
                    .render(&scene(|sb| {
                        sb.draw_image(image, translate(dx as f64, dy as f64), sampling, 1.0)
                            .expect("image");
                    }))
                    .expect("render");
                let source = &views[image.index() as usize];
                for y in 0..24 {
                    for x in 0..40 {
                        let inside = (dx..dx + TEX).contains(&x) && (dy..dy + TEX).contains(&y);
                        let expected = if inside {
                            let at = (((y - dy) * TEX + (x - dx)) * 4) as usize;
                            source.pixels[at..at + 4].try_into().unwrap()
                        } else {
                            [0; 4]
                        };
                        assert_eq!(
                            at(&data, 40, x, y),
                            expected,
                            "{sampling:?} image {} at offset ({dx}, {dy}), pixel ({x}, {y})",
                            image.index()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_rendered_pixmap_draws_back_unchanged_in_either_byte_order() {
    let textures = Textures::new();
    let views = textures.views();
    // Render something translucent and antialiased, into each format.
    for format in [PixelFormat::Rgba8Premul, PixelFormat::Bgra8Premul] {
        let mut setup = Setup::new(48, 40, &views);
        setup.base = Color::TRANSPARENT;
        setup.format = format;
        let mut first = Pixmap::new(48, 40, format);
        setup
            .render_into(
                &scene(|sb| {
                    sb.draw_image(TRANSLUCENT, turned(2.0, 0.5), Sampling::Bilinear, 0.8)
                        .expect("image");
                }),
                &mut first,
            )
            .expect("first");
        // Draw it back, at identity, into the other format.
        let back = [first.as_image()];
        let other = match format {
            PixelFormat::Rgba8Premul => PixelFormat::Bgra8Premul,
            _ => PixelFormat::Rgba8Premul,
        };
        for sampling in [Sampling::Nearest, Sampling::Bilinear] {
            let mut setup = Setup::new(48, 40, &back);
            setup.base = Color::TRANSPARENT;
            setup.format = other;
            let data = setup
                .render(&scene(|sb| {
                    sb.draw_image(ImageRef::new(0), Affine::IDENTITY, sampling, 1.0)
                        .expect("image");
                }))
                .expect("second");
            for (out, original) in data.chunks(4).zip(first.data().chunks(4)) {
                let swapped = [original[2], original[1], original[0], original[3]];
                assert_eq!(
                    out, swapped,
                    "{format:?} drawn back as {other:?}, {sampling:?}"
                );
            }
        }
    }
}

#[test]
fn alpha_fades_the_image_in_linear_light() {
    // One white texel, stretched over four pixels at half alpha, over black:
    // half the light, which is 188 in sRGB — not 128.
    let white = [255u8; 4];
    let views = [ImageView::new(&white, 1, 1, PixelFormat::Rgba8Premul)];
    let mut setup = Setup::new(4, 4, &views);
    setup.base = Color::BLACK;
    for sampling in [Sampling::Nearest, Sampling::Bilinear] {
        let data = setup
            .render(&scene(|sb| {
                sb.draw_image(ImageRef::new(0), Affine::scale(4.0), sampling, 0.5)
                    .expect("image");
            }))
            .expect("render");
        for pixel in data.chunks(4) {
            assert_eq!(pixel, [188, 188, 188, 255], "{sampling:?}");
        }
    }
}

#[test]
fn an_image_paint_shows_nothing_beyond_the_image() {
    let textures = Textures::new();
    let views = textures.views();
    let setup = Setup::new(64, 64, &views);
    let data = setup
        .render(&scene(|sb| {
            let transform = sb
                .intern_transform(Affine::scale(2.0).then(translate(16.0, 16.0)))
                .expect("transform");
            let paint = Paint::Image {
                image: OPAQUE,
                sampling: Sampling::Bilinear,
                transform,
            };
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &paint,
                &rect(0.0, 0.0, 64.0, 64.0),
            )
            .expect("fill");
        }))
        .expect("render");
    for y in 0..64 {
        for x in 0..64 {
            let inside = (16..48).contains(&x) && (16..48).contains(&y);
            let pixel = at(&data, 64, x, y);
            if inside {
                assert_eq!(pixel[3], 255, "({x}, {y}) inside");
            } else {
                assert_eq!(pixel, [255; 4], "({x}, {y}) outside is the background");
            }
        }
    }
}

#[test]
fn an_image_draw_antialiases_its_own_edge() {
    // Half a pixel off the grid: the edge columns are half covered, and the
    // half they cover shows the edge texel, not nothing.
    let red = [255u8, 0, 0, 255];
    let views = [ImageView::new(&red, 1, 1, PixelFormat::Rgba8Premul)];
    let mut setup = Setup::new(8, 3, &views);
    setup.base = Color::TRANSPARENT;
    let data = setup
        .render(&scene(|sb| {
            sb.draw_image(
                ImageRef::new(0),
                Affine::scale_non_uniform(4.0, 1.0).then(translate(1.5, 1.0)),
                Sampling::Bilinear,
                1.0,
            )
            .expect("image");
        }))
        .expect("render");
    assert_eq!(at(&data, 8, 0, 1), [0, 0, 0, 0]);
    // Half coverage of red, premultiplied linear 0.5, is sRGB 188.
    assert_eq!(at(&data, 8, 1, 1), [188, 0, 0, 128]);
    for x in 2..5 {
        assert_eq!(at(&data, 8, x, 1), red);
    }
    assert_eq!(at(&data, 8, 5, 1), [188, 0, 0, 128]);
    assert_eq!(at(&data, 8, 6, 1), [0, 0, 0, 0]);
}

// ------------------------------------------------------------ errors

/// A render of `scene` into a target prefilled with a pattern, which must
/// still hold it afterwards.
fn fails_untouched(scene: &Scene, images: Option<&dyn ImageSource>) -> RenderError {
    let mut pixmap = Pixmap::new(8, 8, PixelFormat::Rgba8Premul);
    for (index, byte) in pixmap.data_mut().iter_mut().enumerate() {
        *byte = (index * 7) as u8;
    }
    let before = pixmap.data().to_vec();
    let mut params = RenderParams::new(8, 8);
    params.base_color = Color::WHITE;
    params.images = images;
    let error = CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect_err("the render should fail");
    assert!(pixmap.data() == before, "a failed render wrote pixels");
    error
}

fn draws(image: ImageRef) -> Scene {
    scene(|sb| {
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &ink(),
            &rect(0.0, 0.0, 8.0, 8.0),
        )
        .expect("fill");
        sb.draw_image(image, Affine::IDENTITY, Sampling::Nearest, 1.0)
            .expect("image");
    })
}

#[test]
fn a_missing_image_fails_the_render_before_any_pixel() {
    let pixel = [1u8; 4];
    let views = [ImageView::new(&pixel, 1, 1, PixelFormat::Rgba8Premul)];
    assert_eq!(
        fails_untouched(&draws(ImageRef::new(0)), None),
        RenderError::MissingImage(ImageRef::new(0))
    );
    assert_eq!(
        fails_untouched(&draws(ImageRef::new(1)), Some(&views)),
        RenderError::MissingImage(ImageRef::new(1))
    );
    // An image paint counts as much as an image draw.
    let filled = scene(|sb| {
        let paint = Paint::Image {
            image: ImageRef::new(3),
            sampling: Sampling::Bilinear,
            transform: TransformRef::NONE,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 4.0, 4.0),
        )
        .expect("fill");
    });
    assert_eq!(
        fails_untouched(&filled, Some(&views)),
        RenderError::MissingImage(ImageRef::new(3))
    );
}

#[test]
fn a_missing_image_fails_even_where_the_damage_culls_its_draw() {
    // Whether a render fails depends on the scene and the images, never on
    // which part of the surface is being redrawn.
    let culled = scene(|sb| {
        let paint = Paint::Image {
            image: ImageRef::new(0),
            sampling: Sampling::Nearest,
            transform: TransformRef::NONE,
        };
        sb.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 2.0, 2.0),
        )
        .expect("fill");
    });
    let mut pixmap = Pixmap::new(8, 8, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(8, 8);
    params.damage = Some(Rect::new(6.0, 6.0, 8.0, 8.0));
    assert_eq!(
        CpuRenderer::new().render(&culled, &mut pixmap.as_target(), &params),
        Err(RenderError::MissingImage(ImageRef::new(0)))
    );
}

#[test]
fn a_malformed_image_fails_the_render_before_any_pixel() {
    let bytes = [0u8; 64];
    let format = PixelFormat::Rgba8Premul;
    let cases = [
        (
            ImageView::with_stride(&bytes, 4, 2, 12, format),
            ImageError::StrideTooSmall {
                needed: 16,
                found: 12,
            },
        ),
        (
            ImageView::new(&bytes, 4, 5, format),
            ImageError::TooSmall {
                needed: 80,
                found: 64,
            },
        ),
        (
            ImageView::new(&bytes, 0, 4, format),
            ImageError::Empty {
                width: 0,
                height: 4,
            },
        ),
        (
            ImageView::new(&bytes, 4, 0, format),
            ImageError::Empty {
                width: 4,
                height: 0,
            },
        ),
    ];
    for (view, error) in cases {
        assert_eq!(
            fails_untouched(&draws(ImageRef::new(0)), Some(&[view])),
            RenderError::InvalidImage {
                image: ImageRef::new(0),
                error
            }
        );
    }
}

#[test]
fn errors_describe_themselves() {
    assert_eq!(
        RenderError::MissingImage(ImageRef::new(4)).to_string(),
        "no pixels for image 4"
    );
    assert_eq!(
        RenderError::InvalidImage {
            image: ImageRef::new(2),
            error: ImageError::Empty {
                width: 0,
                height: 3
            }
        }
        .to_string(),
        "image 2: image is 0×3"
    );
}

#[test]
fn the_cpu_backend_reports_that_it_draws_images() {
    assert!(CpuRenderer::new().backend().capabilities().images);
}

// ------------------------------------------------------------ invariants

/// Every kind of image draw at once: both samplers, both edges, alpha, a
/// path clip, a rect clip, a stroke and translucent texels.
fn busy_scene(sb: &mut SceneBuilder<'_>) {
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &ink(),
        &rect(0.0, 40.0, 220.0, 80.0),
    )
    .expect("fill");
    sb.draw_image(OPAQUE, turned(3.0, 0.4), Sampling::Bilinear, 1.0)
        .expect("image");
    sb.draw_image(
        TRANSLUCENT,
        turned(2.5, -0.7).then(translate(60.0, 40.0)),
        Sampling::Nearest,
        0.7,
    )
    .expect("image");
    let transform = sb
        .intern_transform(Affine::scale(4.0).then(translate(120.0, 10.0)))
        .expect("transform");
    let paint = Paint::Image {
        image: OPAQUE_BGRA,
        sampling: Sampling::Bilinear,
        transform,
    };
    sb.push_layer(
        BlendMode::SrcOver,
        1.0,
        Affine::IDENTITY,
        Some(&star((160.0, 60.0), 50.0, 5)),
    )
    .expect("clip");
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &paint,
        &rect(110.0, 0.0, 220.0, 128.0),
    )
    .expect("fill");
    sb.pop_layer().expect("pop");
    let mut b = PathBuilder::new();
    b.move_to(Point::new(10.0, 120.0));
    b.line_to(Point::new(210.0, 100.0));
    sb.stroke(&StrokeStyle::new(9.0), Affine::IDENTITY, &paint, &b.build())
        .expect("stroke");
}

#[test]
fn threads_and_simd_choices_do_not_change_a_byte() {
    let textures = Textures::new();
    let views = textures.views();
    let busy = scene(busy_scene);
    let mut setup = Setup::new(220, 128, &views);
    setup.simd = Simd::Scalar;
    let reference = setup.render(&busy).expect("reference");
    for threads in [1usize, 2, 4, 8] {
        let pool = ScopedPool::new(threads);
        for simd in [Simd::Scalar, Simd::detect()] {
            let mut setup = Setup::new(220, 128, &views);
            setup.simd = simd;
            setup.threads = Some(&pool);
            assert!(
                setup.render(&busy).expect("render") == reference,
                "{threads} threads with {simd:?} differs from one thread scalar"
            );
        }
    }
}

#[test]
fn bypassing_caches_changes_no_byte() {
    let textures = Textures::new();
    let views = textures.views();
    let busy = scene(busy_scene);
    let mut outputs = Vec::new();
    for bypass in [false, true] {
        let mut pixmap = Pixmap::new(220, 128, PixelFormat::Rgba8Premul);
        let mut params = RenderParams::new(220, 128);
        params.bypass_caches = bypass;
        params.images = Some(&views);
        CpuRenderer::new()
            .render(&busy, &mut pixmap.as_target(), &params)
            .expect("render");
        outputs.push(pixmap.into_data());
    }
    assert!(outputs[0] == outputs[1]);
}

#[test]
fn a_steady_state_image_frame_allocates_nothing() {
    // I-9, and T3.6's own criterion: no intermediate image buffer. The first
    // frame grows the workspaces; the second must not touch the heap.
    let textures = Textures::new();
    let views = textures.views();
    let busy = scene(busy_scene);
    let mut pixmap = Pixmap::new(220, 128, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(220, 128);
    params.images = Some(&views);
    let mut renderer = CpuRenderer::new();

    let (_, first) = measure(|| {
        renderer
            .render(&busy, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let (stats, second) = measure(|| {
        renderer
            .render(&busy, &mut pixmap.as_target(), &params)
            .unwrap()
    });
    assert_eq!(
        second.acquisitions(),
        0,
        "a steady-state image frame allocated ({second:?})"
    );
    assert_eq!(stats.draws_skipped, 0);
    assert_eq!(stats.draws_resolved, 5);
}

// ------------------------------------------------------------ reference

/// Against `tiny-skia`'s pattern shader, which also filters stored bytes.
///
/// Edges are compared as coverage at D-40's tolerance — the two rasterizers
/// antialias differently. Opaque interior pixels, where only the sampler
/// speaks, must agree within two codes per channel: `tiny-skia` rounds its
/// bilinear weights its own way.
#[test]
fn images_agree_with_tiny_skia() {
    let textures = Textures::new();
    let views = textures.views();
    let size = 96u32;
    let placements = [
        Affine::scale(3.0).then(translate(20.0, 20.0)),
        Affine::scale(4.0)
            .then(translate(-32.0, -32.0))
            .then(Affine::rotate(0.5))
            .then(translate(48.0, 48.0)),
        // Running off the surface on two sides.
        Affine::scale(4.0)
            .then(translate(-16.0, -16.0))
            .then(Affine::rotate(0.5))
            .then(translate(48.0, 48.0)),
        Affine::scale_non_uniform(5.0, 2.5)
            .then(Affine::skew(0.3, 0.0))
            .then(translate(4.0, 20.0)),
        Affine::scale(0.75).then(translate(30.0, 41.0)),
    ];
    let skia_texture = tiny_skia::Pixmap::from_vec(
        textures.opaque.clone(),
        tiny_skia::IntSize::from_wh(TEX, TEX).unwrap(),
    )
    .expect("texture");

    for (index, place) in placements.into_iter().enumerate() {
        let mut setup = Setup::new(size, size, &views);
        setup.base = Color::TRANSPARENT;
        let ours = setup
            .render(&scene(|sb| {
                sb.draw_image(OPAQUE, place, Sampling::Bilinear, 1.0)
                    .expect("image");
            }))
            .expect("render");

        let mut theirs = tiny_skia::Pixmap::new(size, size).expect("pixmap");
        let [a, b, c, d, e, f] = place.as_coefficients();
        let paint = tiny_skia::Paint {
            shader: tiny_skia::Pattern::new(
                skia_texture.as_ref(),
                tiny_skia::SpreadMode::Pad,
                tiny_skia::FilterQuality::Bilinear,
                1.0,
                tiny_skia::Transform::identity(),
            ),
            anti_alias: true,
            ..tiny_skia::Paint::default()
        };
        theirs.fill_rect(
            tiny_skia::Rect::from_xywh(0.0, 0.0, TEX as f32, TEX as f32).unwrap(),
            &paint,
            tiny_skia::Transform::from_row(
                a as f32, b as f32, c as f32, d as f32, e as f32, f as f32,
            ),
            None,
        );
        let theirs = theirs.data();

        // Coverage: alpha, since both drew an opaque image onto nothing.
        let pixels = (size * size) as usize;
        let mut total_difference = 0.0;
        let (mut area_ours, mut area_theirs) = (0.0, 0.0);
        let mut far = 0usize;
        for i in 0..pixels {
            let (x, y) = (
                ours[i * 4 + 3] as f64 / 255.0,
                theirs[i * 4 + 3] as f64 / 255.0,
            );
            total_difference += (x - y).abs();
            area_ours += x;
            area_theirs += y;
            if (x - y).abs() > 0.1 {
                far += 1;
            }
        }
        let mean = total_difference / pixels as f64;
        eprintln!("placement {index}: area ours {area_ours:.2}, tiny-skia {area_theirs:.2}");
        let area = (area_ours - area_theirs).abs() / area_theirs;
        assert!(
            mean <= 0.01,
            "placement {index}: mean coverage difference {mean}"
        );
        assert!(area <= 0.005, "placement {index}: areas differ by {area}");
        assert!(
            far as f64 <= 0.005 * pixels as f64,
            "placement {index}: {far} pixels differ by more than 0.1"
        );

        // Colour, where both are opaque and so are all their neighbours.
        let opaque = |data: &[u8], x: u32, y: u32| {
            (y.saturating_sub(1)..=(y + 1).min(size - 1)).all(|ny| {
                (x.saturating_sub(1)..=(x + 1).min(size - 1))
                    .all(|nx| data[((ny * size + nx) * 4 + 3) as usize] == 255)
            })
        };
        let mut compared = 0;
        let mut worst = 0;
        for y in 0..size {
            for x in 0..size {
                if !(opaque(&ours, x, y) && opaque(theirs, x, y)) {
                    continue;
                }
                compared += 1;
                let i = ((y * size + x) * 4) as usize;
                for channel in 0..3 {
                    let difference = (ours[i + channel] as i32 - theirs[i + channel] as i32).abs();
                    worst = worst.max(difference);
                    assert!(
                        difference <= 2,
                        "placement {index}: ({x}, {y}) channel {channel}: ours {:?}, tiny-skia {:?}",
                        &ours[i..i + 4],
                        &theirs[i..i + 4]
                    );
                }
            }
        }
        assert!(
            compared > 50,
            "placement {index} compared only {compared} pixels"
        );
        eprintln!("placement {index}: {compared} interior pixels, worst {worst} codes");
    }
}

// ------------------------------------------------------------ robustness

mod robustness {
    use super::*;
    use proptest::prelude::*;

    /// A coefficient: ordinary, huge, tiny, or exactly on a half-pixel.
    fn coefficient() -> impl Strategy<Value = f64> {
        prop_oneof![
            -40.0..40.0f64,
            -1e6..1e6f64,
            -1e-9..1e-9f64,
            (-80i32..80).prop_map(|n| n as f64 * 0.5),
            Just(0.0),
            Just(1e6),
            Just(-1e6),
        ]
    }

    /// Renders one image draw and one image-paint fill under `affine`.
    /// Returns nothing: the claim is that this finishes, without a panic and
    /// without the debug build's texel-index assertion firing.
    pub(super) fn render_under(affine: Affine, sampling: Sampling) {
        let textures = Textures::new();
        let views = textures.views();
        let mut setup = Setup::new(24, 24, &views);
        setup.base = Color::TRANSPARENT;
        let result = setup.render(&scene(|sb| {
            sb.draw_image(TRANSLUCENT, affine, sampling, 0.9)
                .expect("image");
            let transform = sb.intern_transform(affine).expect("transform");
            let paint = Paint::Image {
                image: OPAQUE_BGRA,
                sampling,
                transform,
            };
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &paint,
                &rect(-4.0, -4.0, 28.0, 28.0),
            )
            .expect("fill");
        }));
        assert!(result.is_ok(), "{result:?}");
    }

    fn sampling() -> impl Strategy<Value = Sampling> {
        prop_oneof![Just(Sampling::Nearest), Just(Sampling::Bilinear)]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(192))]

        #[test]
        fn no_transform_panics(
            coefficients in proptest::array::uniform6(coefficient()),
            sampling in sampling(),
        ) {
            render_under(Affine::new(coefficients), sampling);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        /// The long run, for `tsr test:exhaustive`.
        #[test]
        #[ignore = "exhaustive; run with --ignored in release"]
        fn no_transform_panics_exhaustive(
            coefficients in proptest::array::uniform6(coefficient()),
            sampling in sampling(),
        ) {
            render_under(Affine::new(coefficients), sampling);
        }
    }
}

#[test]
fn samples_on_every_image_edge_stay_inside_it() {
    // Pixel centres landing exactly on the image's borders, on texel
    // centres, and a hair either side of both.
    for sampling in [Sampling::Nearest, Sampling::Bilinear] {
        for offset in [-0.5, 0.0, 0.5, 1.0, 15.5, 16.0, 16.5] {
            for nudge in [-1e-12, 0.0, 1e-12] {
                let shift = offset + nudge;
                robustness::render_under(translate(shift, -shift), sampling);
                robustness::render_under(
                    Affine::scale(16.0 / 24.0).then(translate(shift, shift)),
                    sampling,
                );
                robustness::render_under(Affine::scale(1e-6).then(translate(12.0, 12.0)), sampling);
            }
        }
    }
}
