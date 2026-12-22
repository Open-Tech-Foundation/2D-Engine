//! Isolated and knockout groups (D-104): against Ghostscript, and the rules
//! PDF states for them, one at a time.

mod support;
mod svg_round_trip;
mod usvg_scene;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::{
    CpuRenderer, ImageSource, ImageView, PixelFormat, Pixmap, RenderParams, RenderStats, Simd,
    ThreadPool,
};
use otf_2d_engine_geom::{Affine, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, FillRule, ImageRef, LayerOptions, Paint, Sampling, Scene, SceneBuilder,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};
use otf_2d_engine_testing::golden::{GoldenCase, GoldenSuite};
use otf_2d_engine_testing::image::Image;
use otf_2d_engine_testing::pool::ScopedPool;

use support::{rect, render_case, star};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

fn color(r: u8, g: u8, b: u8) -> Color {
    Color::from_srgb8(r, g, b, 255)
}

fn fill(sb: &mut SceneBuilder<'_>, c: Color, x0: u32, y0: u32, x1: u32, y1: u32) {
    let path = rect(x0 as f64, y0 as f64, x1 as f64, y1 as f64);
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::Solid(c.into()),
        &path,
    )
    .expect("fill");
}

const PLAIN: LayerOptions = LayerOptions {
    blend: BlendMode::SrcOver,
    alpha: 1.0,
    isolated: false,
    knockout: false,
};
const KNOCKOUT: LayerOptions = LayerOptions {
    knockout: true,
    ..PLAIN
};
const ISOLATED: LayerOptions = LayerOptions {
    isolated: true,
    ..PLAIN
};

fn faded(alpha: f32) -> LayerOptions {
    LayerOptions { alpha, ..PLAIN }
}

fn blended(blend: BlendMode, alpha: f32) -> LayerOptions {
    LayerOptions {
        blend,
        alpha,
        ..PLAIN
    }
}

/// `inside` in a layer.
fn group<'a>(
    sb: &mut SceneBuilder<'a>,
    options: LayerOptions,
    inside: impl FnOnce(&mut SceneBuilder<'a>),
) {
    sb.push_layer_with(&options, Affine::IDENTITY, None)
        .expect("push");
    inside(sb);
    sb.pop_layer().expect("pop");
}

/// The page of `tests/ghostscript/groups.py`, its group as `outer`.
fn page(sb: &mut SceneBuilder<'_>, outer: LayerOptions) {
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    let bands = [
        color(255, 255, 255),
        color(206, 68, 44),
        color(24, 142, 96),
        color(40, 60, 210),
    ];
    for (i, band) in bands.into_iter().enumerate() {
        let x = i as u32 * 24;
        fill(sb, band, x, 0, x + 24, HEIGHT);
    }
    group(sb, outer, |sb| {
        fill(sb, color(230, 180, 40), 8, 8, 56, 30);
        group(sb, faded(0.5), |sb| {
            fill(sb, color(24, 42, 196), 20, 4, 68, 22);
        });
        group(sb, blended(BlendMode::Screen, 0.8), |sb| {
            fill(sb, color(200, 40, 120), 4, 16, 48, 44);
        });
        group(sb, faded(0.6), |sb| {
            fill(sb, color(250, 220, 90), 40, 26, 72, 46);
            group(sb, blended(BlendMode::Difference, 1.0), |sb| {
                fill(sb, color(90, 200, 160), 56, 34, 88, 54);
            });
        });
    });
}

const fn outer(isolated: bool, knockout: bool, faded: bool) -> LayerOptions {
    LayerOptions {
        blend: if faded {
            BlendMode::Multiply
        } else {
            BlendMode::SrcOver
        },
        alpha: if faded { 0.7 } else { 1.0 },
        isolated,
        knockout,
    }
}

const CASES: [(&str, LayerOptions); 8] = [
    ("group_plain", outer(false, false, false)),
    ("group_plain_faded_multiply", outer(false, false, true)),
    ("group_isolated", outer(true, false, false)),
    ("group_isolated_faded_multiply", outer(true, false, true)),
    ("group_knockout", outer(false, true, false)),
    ("group_knockout_faded_multiply", outer(false, true, true)),
    ("group_isolated_knockout", outer(true, true, false)),
    (
        "group_isolated_knockout_faded_multiply",
        outer(true, true, true),
    ),
];

struct Render {
    data: Vec<u8>,
    stats: RenderStats,
}

impl Render {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * WIDTH + x) * 4) as usize;
        self.data[i..i + 4].try_into().unwrap()
    }
}

fn render_with(
    scene: &Scene,
    format: PixelFormat,
    simd: Simd,
    threads: Option<&dyn ThreadPool>,
) -> Render {
    // One opaque texel and one half-transparent red one.
    let texels = [255, 255, 255, 255, 128, 0, 0, 128];
    let views = [ImageView::new(&texels, 2, 1, PixelFormat::Rgba8Premul)];
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, format);
    let mut params = RenderParams::new(WIDTH, HEIGHT);
    params.base_color = Color::WHITE;
    params.simd = simd;
    params.threads = threads;
    params.images = Some(&views as &dyn ImageSource);
    let stats = CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    Render {
        data: pixmap.into_data(),
        stats,
    }
}

fn render(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Render {
    render_with(
        &scene(build),
        PixelFormat::Rgba8Premul,
        Simd::detect(),
        None,
    )
}

fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.set_blend_space(BlendSpace::Srgb).expect("space");
    build(&mut sb);
    sb.finish().expect("balanced");
    scene
}

#[track_caller]
fn near(got: [u8; 4], want: [u8; 3]) {
    let want = [want[0], want[1], want[2], 255];
    assert!(
        (0..4).all(|c| got[c].abs_diff(want[c]) <= 1),
        "{got:?}, want {want:?}"
    );
}

// ----------------------------------------------------------------- goldens

/// `render_case` also checks the `f32` pipeline and every tiling of each.
#[test]
fn golden_corpus_matches() {
    macro_rules! goldens {
        ($suite:ident; $($index:literal)*) => {$(
            $suite.register(GoldenCase::new(CASES[$index].0, |_| {
                render_case(WIDTH, HEIGHT, |sb| page(sb, CASES[$index].1))
            }));
        )*};
    }
    let mut suite = GoldenSuite::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"));
    goldens!(suite; 0 1 2 3 4 5 6 7);
    assert_eq!(suite.len(), CASES.len());
    suite.run_or_panic();
}

/// The most a channel may differ from Ghostscript's, which computes in
/// bytes throughout, truncating at each step.
const GHOSTSCRIPT: u8 = 3;

/// Where Ghostscript 10.05 strays from PDF: a nested group knocking out
/// earlier elements of a non-isolated knockout group. PDF gives the group
/// the alpha αg = (1 − fs)·αg + αs there, 0.6 here; Ghostscript leaves it
/// at the 1 it was, which shows once the group itself blends or fades.
/// `a_nested_group_knocks_out_by_the_formula` checks these pixels.
fn ghostscript_strays(name: &str, x: u32, y: u32) -> bool {
    let nested = (40..72).contains(&x) && (26..46).contains(&y);
    let yellow = (8..56).contains(&x) && (8..30).contains(&y);
    let pink = (4..48).contains(&x) && (16..44).contains(&y);
    name == "group_knockout_faded_multiply" && nested && (yellow || pink)
}

/// PDF 32000-1, 11.4.6: at (55, 29) the nested group's (250, 220, 90) at
/// 0.6 is all the group holds. Multiplied with the green band beneath and
/// laid on at 0.6 · 0.7: 0.58·Cb + 0.42·Cb·Cs.
#[test]
fn a_nested_group_knocks_out_by_the_formula() {
    let image = render(|sb| page(sb, outer(false, true, true)));
    near(image.at(55, 29), [24, 134, 70]);
}

#[test]
fn every_combination_matches_ghostscript() {
    let mut failed = Vec::new();
    for (name, options) in CASES {
        let ours = render(|sb| page(sb, options));
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ghostscript");
        let theirs = Image::read_png(format!("{dir}/{name}.png")).expect("the reference");
        assert_eq!((theirs.width(), theirs.height()), (WIDTH, HEIGHT));
        let mut worst = (0, 0, 0);
        let mut far = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if ghostscript_strays(name, x, y) {
                    continue;
                }
                let (a, b) = (ours.at(x, y), theirs.pixel(x, y));
                let off = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                worst = worst.max((off, x, y));
                far += u32::from(off > GHOSTSCRIPT);
            }
        }
        let (off, x, y) = worst;
        if off > GHOSTSCRIPT {
            failed.push(format!(
                "{name}: {far} pixels, worst ({x}, {y}): {:?}, Ghostscript {:?}",
                ours.at(x, y),
                theirs.pixel(x, y)
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

// --------------------------------------------------------------- isolation

#[test]
fn an_isolated_group_stops_a_blend_at_its_edge() {
    let page = |options| {
        render(|sb| {
            fill(sb, color(0, 255, 0), 0, 0, WIDTH, HEIGHT);
            group(sb, options, |sb| {
                fill(sb, color(255, 0, 0), 0, 0, 20, 20);
                group(sb, blended(BlendMode::Multiply, 1.0), |sb| {
                    fill(sb, color(128, 255, 255), 10, 0, 40, 20);
                });
            });
        })
    };
    let (open, closed) = (page(PLAIN), page(ISOLATED));
    // Over the group's own red both multiply.
    near(open.at(15, 5), [128, 0, 0]);
    near(closed.at(15, 5), [128, 0, 0]);
    // Over the page, only the open one does.
    near(open.at(30, 5), [0, 255, 0]);
    near(closed.at(30, 5), [128, 255, 255]);
}

/// Isolation with nothing to isolate costs no buffer and changes no byte.
#[test]
fn an_isolated_group_without_blends_is_a_plain_one() {
    let page = |options| {
        render(|sb| {
            group(sb, options, |sb| {
                fill(sb, Color::from_srgb8(200, 30, 90, 140), 4, 4, 60, 40);
                fill(sb, Color::from_srgb8(20, 130, 90, 90), 30, 20, 90, 60);
            });
        })
    };
    let (plain, isolated) = (page(PLAIN), page(ISOLATED));
    assert!(plain.data == isolated.data);
    assert_eq!(isolated.stats.layers_composited, 0);
}

// ---------------------------------------------------------------- knockout

#[test]
fn a_later_element_replaces_an_earlier_one() {
    let half = |c: u8| Color::from_srgb8(c, 0, 0, 128);
    let image = render(|sb| {
        group(sb, KNOCKOUT, |sb| {
            fill(sb, color(0, 0, 255), 0, 0, 30, 30);
            fill(sb, half(255), 10, 0, 40, 30);
        });
    });
    near(image.at(5, 5), [0, 0, 255]);
    // No blue under the translucent red: white shows through instead.
    near(image.at(20, 5), [255, 127, 127]);
    near(image.at(35, 5), [255, 127, 127]);
    // Not the same group without knockout.
    let over = render(|sb| {
        group(sb, PLAIN, |sb| {
            fill(sb, color(0, 0, 255), 0, 0, 30, 30);
            fill(sb, half(255), 10, 0, 40, 30);
        });
    });
    near(over.at(20, 5), [128, 0, 127]);
}

/// Shape, not opacity, decides: an element nobody sees still knocks out.
#[test]
fn an_invisible_element_knocks_out_what_is_under_it() {
    let hidden: [&dyn Fn(&mut SceneBuilder<'_>); 4] = [
        &|sb| fill(sb, Color::from_srgb8(9, 9, 9, 0), 10, 10, 40, 40),
        &|sb| {
            group(sb, faded(0.0), |sb| {
                fill(sb, color(9, 9, 9), 10, 10, 40, 40);
            })
        },
        // Faded inside a group that is not.
        &|sb| {
            group(sb, PLAIN, |sb| {
                group(sb, faded(0.0), |sb| {
                    fill(sb, color(9, 9, 9), 10, 10, 40, 40);
                })
            })
        },
        &|sb| {
            sb.draw_image(
                ImageRef::new(0),
                Affine::new([15.0, 0.0, 0.0, 30.0, 10.0, 10.0]),
                Sampling::Nearest,
                0.0,
            )
            .unwrap()
        },
    ];
    for (index, draw) in hidden.into_iter().enumerate() {
        let image = render(|sb| {
            fill(sb, color(0, 200, 0), 0, 0, WIDTH, HEIGHT);
            group(sb, KNOCKOUT, |sb| {
                fill(sb, color(0, 0, 255), 0, 0, 60, 60);
                draw(sb);
            });
        });
        assert_eq!(image.at(20, 20), [0, 200, 0, 255], "case {index}: hole");
        assert_eq!(image.at(50, 50), [0, 0, 255, 255], "case {index}: around");
    }
}

/// An image's alpha is opacity: its whole rectangle is its shape.
#[test]
fn an_image_knocks_out_by_its_rectangle() {
    let image = render(|sb| {
        group(sb, KNOCKOUT, |sb| {
            fill(sb, color(0, 0, 255), 0, 0, 60, 60);
            sb.draw_image(
                ImageRef::new(0),
                Affine::new([20.0, 0.0, 0.0, 20.0, 0.0, 0.0]),
                Sampling::Nearest,
                1.0,
            )
            .unwrap();
        });
    });
    near(image.at(10, 10), [255, 255, 255]);
    near(image.at(30, 10), [255, 127, 127]);
}

/// Half-covered pixels replace half: no seam of the colour beneath beyond
/// what coverage leaves.
#[test]
fn an_antialiased_edge_replaces_by_its_coverage() {
    let image = render(|sb| {
        group(sb, KNOCKOUT, |sb| {
            fill(sb, color(0, 0, 255), 0, 0, 60, 60);
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(Color::from_srgb8(255, 0, 0, 0).into()),
                &rect(10.5, 0.0, 40.0, 60.0),
            )
            .unwrap();
        });
    });
    near(image.at(10, 5), [127, 127, 255]);
    near(image.at(20, 5), [255, 255, 255]);
}

/// Opaque elements knock out exactly what they would have covered, blurred
/// and slanted edges included; an element's pixels and its shape each round
/// to a byte on the way.
#[test]
fn opaque_elements_look_the_same_with_and_without_knockout() {
    let page = |options| {
        render(|sb| {
            group(sb, options, |sb| {
                fill(sb, color(240, 200, 60), 6, 6, 80, 50);
                sb.fill(
                    FillRule::EvenOdd,
                    Affine::rotate(0.1),
                    &Paint::Solid(color(30, 90, 160).into()),
                    &star((44.0, 30.0), 24.0, 5),
                )
                .unwrap();
                let shadow = BoxShadow {
                    offset: Vec2::new(3.0, 4.0),
                    blur: 8.0,
                    ..BoxShadow::new(Rect::new(50.0, 20.0, 80.0, 44.0), RectRadii::uniform(6.0))
                };
                sb.box_shadow(&shadow, Affine::IDENTITY, color(90, 0, 60).into())
                    .unwrap();
            });
        })
    };
    let (knockout, plain) = (page(KNOCKOUT), page(PLAIN));
    let worst = knockout
        .data
        .iter()
        .zip(&plain.data)
        .map(|(a, b)| a.abs_diff(*b))
        .max();
    assert!(worst <= Some(2), "{worst:?}");
}

/// An element blends with what the group began on, not with its siblings;
/// in an isolated knockout group, with nothing.
#[test]
fn an_element_blends_with_the_groups_backdrop() {
    let page = |options| {
        render(|sb| {
            fill(sb, color(200, 100, 50), 0, 0, WIDTH, HEIGHT);
            group(sb, options, |sb| {
                fill(sb, color(0, 0, 255), 0, 0, 60, 60);
                // In a layer of its own, one element: its inside blends
                // with the group's backdrop too.
                group(sb, PLAIN, |sb| {
                    group(sb, blended(BlendMode::Multiply, 1.0), |sb| {
                        fill(sb, color(128, 128, 255), 10, 10, 40, 40);
                    });
                });
            });
        })
    };
    near(page(KNOCKOUT).at(20, 20), [100, 50, 50]);
    let isolated = LayerOptions {
        isolated: true,
        ..KNOCKOUT
    };
    near(page(isolated).at(20, 20), [128, 128, 255]);
}

// --------------------------------------------------------- the invariants

fn busy(sb: &mut SceneBuilder<'_>) {
    page(sb, outer(false, true, true));
    group(sb, KNOCKOUT, |sb| {
        for i in 0..4 {
            sb.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &Paint::Solid(Color::from_srgb8(60 * i, 90, 200, 150).into()),
                &star((30.0 + 10.0 * i as f64, 32.0), 22.0, 5),
            )
            .unwrap();
        }
        group(sb, outer(true, true, true), |sb| {
            fill(sb, color(90, 200, 30), 40, 10, 80, 50);
            fill(sb, Color::from_srgb8(9, 20, 130, 90), 50, 20, 90, 60);
        });
    });
}

#[test]
fn kernels_threads_and_formats_agree() {
    let scene = scene(busy);
    for format in [
        PixelFormat::Rgba8Premul,
        PixelFormat::Bgra8Premul,
        PixelFormat::Rgba32FPremul,
    ] {
        let reference = render_with(&scene, format, Simd::Scalar, None).data;
        let simd = render_with(&scene, format, Simd::detect(), None).data;
        assert!(reference == simd, "{format:?}");
        let pool = ScopedPool::new(4);
        let threaded = render_with(&scene, format, Simd::detect(), Some(&pool)).data;
        assert!(reference == threaded, "{format:?} threaded");
    }
}

#[test]
fn a_steady_state_frame_of_groups_allocates_nothing() {
    let scene = scene(busy);
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT, PixelFormat::Rgba8Premul);
    let params = RenderParams::new(WIDTH, HEIGHT);
    let mut renderer = CpuRenderer::new();
    let mut frame = || {
        measure(|| {
            renderer
                .render(&scene, &mut pixmap.as_target(), &params)
                .unwrap()
        })
        .1
        .acquisitions()
    };
    assert!(frame() > 0, "the counting allocator is not installed");
    assert_eq!(frame(), 0);
}
