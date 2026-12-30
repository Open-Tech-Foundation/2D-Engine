//! The render origin's fuzz target (D-98): random scenes, rendered whole and
//! through random windows, must agree byte for byte.
//!
//! Proptest, as the other fuzz targets are (`otf-2d-engine-scene/tests/
//! builder_fuzz.rs`, `otf-2d-engine-svg/tests/fuzz.rs`). The scenes mix
//! every draw kind — fills either rule, strokes with joins, caps and dashes,
//! gradients, images, glyph runs, box shadows, translucent layers with path
//! clips — at
//! fractional positions, some reaching off the surface. The render varies
//! too: surface size, tile geometry, pipeline, target format, threads, and
//! the scene's blend space (D-100).
//!
//! The property: every window's pixels inside the surface are the whole
//! render's bytes there, and its pixels outside are the base colour. Drawn
//! onto pixels already there (D-107), any bytes at all, they are left alone.

mod support;

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{Backdrop, CpuRenderer, ImageView, Pipeline, PixelFormat, RenderParams};
use otf_2d_engine_geom::{Affine, CornerRadii, Path, PathBuilder, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_raster::TileGeometry;
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, Cap, ColorStop, Dash, DropShadow, Extend, FillRule, FontIdentity,
    FontRef, Glyph, GlyphOptions, ImageRef, Join, LayerOptions, MaskKind, Paint, Sampling, Scene,
    SceneBuilder, SceneUnit, StrokeStyle, TextRenderMode, TextRun, Tiling, TransformRef,
};
use otf_2d_engine_testing::fonts;
use otf_2d_engine_testing::pool::ScopedPool;
use otf_2d_engine_testing::reach::Reach;
use proptest::prelude::*;

use support::tiles;

/// Drop shadows as offset, deviation and colour (D-110).
type Shadows = Vec<(f64, f64, f64, [u8; 4])>;

fn build_shadows(shadows: &Shadows) -> Vec<DropShadow> {
    shadows
        .iter()
        .map(|&(x, y, sigma, [r, g, b, a])| DropShadow {
            offset: Vec2::new(x, y),
            sigma,
            ..DropShadow::new(Color::from_srgb8(r, g, b, a))
        })
        .collect()
}

#[derive(Debug, Clone)]
enum Op {
    Fill {
        even_odd: bool,
        transform: [f64; 6],
        paint: PaintSpec,
        path: Vec<(u8, f64, f64)>,
    },
    Stroke {
        width: f32,
        join: u8,
        caps: u8,
        dash: Option<Vec<f32>>,
        transform: [f64; 6],
        paint: PaintSpec,
        path: Vec<(u8, f64, f64)>,
    },
    Push {
        blend: BlendMode,
        /// Isolated, knockout (D-104).
        group: (bool, bool),
        shadows: Shadows,
        alpha: f32,
        clip: Option<Vec<(u8, f64, f64)>>,
    },
    Pop,
    Image {
        transform: [f64; 6],
        nearest: bool,
        alpha: f32,
    },
    /// A layer clipped to the text before it (D-106).
    TextClip,
    /// A mask for the innermost layer (D-109); the flag is its kind.
    Mask(bool),
    Glyphs {
        ids: Vec<u32>,
        size: f32,
        /// A text render mode, and its stroke's width and paint (D-106).
        mode: u32,
        stroke: (f32, PaintSpec),
        transform: [f64; 6],
    },
    /// A box shadow (D-99): box, radii, offset, blur and spread.
    Shadow {
        rect: (f64, f64, f64, f64),
        /// Across each corner, and how many times that down (D-119).
        radii: ([f64; 4], f64),
        shape: (f64, f64, f64, f64),
        inset: bool,
        transform: [f64; 6],
        color: [u8; 4],
    },
}

/// A colour and a path.
type Shape = ([u8; 4], Vec<(u8, f64, f64)>);

#[derive(Debug, Clone)]
enum PaintSpec {
    /// A tiling pattern (D-105): tile size, overlap or gap, transform, an
    /// uncoloured one's colour, and shapes; `nested` fills one more with it.
    Pattern {
        size: (f64, f64),
        step: (f64, f64),
        transform: [f64; 6],
        color: Option<[u8; 4]>,
        shapes: Vec<Shape>,
        nested: bool,
    },
    Solid([u8; 4]),
    Linear((f64, f64), (f64, f64), [u8; 4], u8),
    Radial((f64, f64), f64, [u8; 4], u8),
    /// Centre, start angle, where the stops lie in turns.
    Conic((f64, f64), f64, (f64, f64), [u8; 4], u8),
}

/// Coordinates mostly on the surface, at any fraction of a pixel, and now
/// and then well off it.
fn coordinate() -> impl Strategy<Value = f64> {
    prop_oneof![
        8 => -8.0..72.0f64,
        1 => -500.0..500.0f64,
    ]
}

fn transform() -> impl Strategy<Value = [f64; 6]> {
    prop_oneof![
        3 => Just([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        2 => (-20.0..20.0f64, -20.0..20.0f64).prop_map(|(x, y)| [1.0, 0.0, 0.0, 1.0, x, y]),
        2 => (0.2..3.0f64, -3.2..3.2f64, -30.0..30.0f64, -30.0..30.0f64)
            .prop_map(|(s, r, x, y)| [s * r.cos(), s * r.sin(), -s * r.sin(), s * r.cos(), x, y]),
    ]
}

fn path() -> impl Strategy<Value = Vec<(u8, f64, f64)>> {
    prop::collection::vec((0u8..5, coordinate(), coordinate()), 1..10)
}

/// Boxed, so the nested strategy stays off a debug build's stack.
fn pattern() -> BoxedStrategy<PaintSpec> {
    let shape = prop::collection::vec((0u8..5, -4.0..34.0f64, -4.0..34.0f64), 2..7);
    (
        (1.0..30.0f64, 1.0..30.0f64),
        (0.3..1.7f64, 0.3..1.7f64),
        transform(),
        prop::option::of(any::<[u8; 4]>()),
        prop::collection::vec((any::<[u8; 4]>(), shape), 0..3),
        any::<bool>(),
    )
        .prop_map(
            |(size, step, transform, color, shapes, nested)| PaintSpec::Pattern {
                size,
                step,
                transform,
                color,
                shapes,
                nested,
            },
        )
        .boxed()
}

fn paint() -> impl Strategy<Value = PaintSpec> {
    let point = || (coordinate(), coordinate());
    prop_oneof![
        1 => pattern(),
        3 => any::<[u8; 4]>().prop_map(PaintSpec::Solid),
        1 => (point(), point(), any::<[u8; 4]>(), 0u8..3)
            .prop_map(|(a, b, c, e)| PaintSpec::Linear(a, b, c, e)),
        1 => (point(), 1.0..60.0f64, any::<[u8; 4]>(), 0u8..3)
            .prop_map(|(c, r, k, e)| PaintSpec::Radial(c, r, k, e)),
        1 => (point(), -9.0..9.0f64, (-1.5..1.5f64, -1.5..1.5f64), any::<[u8; 4]>(), 0u8..3)
            .prop_map(|(c, a, t, k, e)| PaintSpec::Conic(c, a, t, k, e)),
    ]
}

/// Any blend mode, source-over half the time (D-103).
fn blend() -> impl Strategy<Value = BlendMode> {
    prop_oneof![
        Just(BlendMode::SrcOver),
        (0..BlendMode::ALL.len()).prop_map(|i| BlendMode::ALL[i]),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (any::<bool>(), transform(), paint(), path())
            .prop_map(|(even_odd, transform, paint, path)| Op::Fill { even_odd, transform, paint, path }),
        3 => (
            0.1f32..9.0, 0u8..3, 0u8..3,
            prop::option::of(prop::collection::vec(0.5f32..9.0, 1..4)),
            transform(), paint(), path(),
        )
            .prop_map(|(width, join, caps, dash, transform, paint, path)| Op::Stroke {
                width, join, caps, dash, transform, paint, path,
            }),
        2 => (blend(), (any::<(bool, bool)>(), prop_oneof![2 => Just(Vec::new()), 1 => prop::collection::vec((-60.0f64..60.0, -60.0f64..60.0, 0.0f64..9.0, any::<[u8; 4]>()), 1..3)]), 0.05f32..1.2, prop::option::of(path()))
            .prop_map(|(blend, (group, shadows), alpha, clip)| Op::Push { blend, group, shadows, alpha: alpha.min(1.0), clip }),
        2 => Just(Op::Pop),
        1 => (transform(), any::<bool>(), 0.1f32..1.0)
            .prop_map(|(transform, nearest, alpha)| Op::Image { transform, nearest, alpha }),
        2 => (
            prop::collection::vec(0u32..300, 1..6), 4.0f32..40.0, transform(),
            0u32..8, (0.1f32..5.0, paint()),
        )
            .prop_map(|(ids, size, transform, mode, stroke)| Op::Glyphs {
                ids, size, transform, mode, stroke,
            }),
        2 => Just(Op::TextClip),
        1 => any::<bool>().prop_map(Op::Mask),
        2 => shadow(),
    ]
}

/// Boxed, so the nested strategy stays off a debug build's stack.
fn shadow() -> BoxedStrategy<Op> {
    (
        (coordinate(), coordinate(), 0.0..48.0f64, 0.0..48.0f64),
        (
            prop::array::uniform4(0.0..20.0f64),
            prop_oneof![Just(1.0), 0.0..3.0f64],
        ),
        (
            -12.0..12.0f64,
            -12.0..12.0f64,
            // No blur is drawn another way (D-120).
            prop_oneof![1 => Just(0.0), 2 => 0.0..40.0f64],
            -10.0..10.0f64,
        ),
        any::<bool>(),
        transform(),
        any::<[u8; 4]>(),
    )
        .prop_map(|(rect, radii, shape, inset, transform, color)| Op::Shadow {
            rect,
            radii,
            shape,
            inset,
            transform,
            color,
        })
        .boxed()
}

fn build_path(spec: &[(u8, f64, f64)]) -> Path {
    let mut b = PathBuilder::new();
    let mut started = false;
    for &(verb, x, y) in spec {
        let p = Point::new(x, y);
        match (verb, started) {
            (0, _) | (_, false) => {
                b.move_to(p);
                started = true;
            }
            (1, _) => {
                b.line_to(p);
            }
            (2, _) => {
                b.quad_to(Point::new(y, x), p);
            }
            (3, _) => {
                b.curve_to(Point::new(x, y + 9.0), Point::new(x + 9.0, y), p);
            }
            _ => {
                b.close();
            }
        }
    }
    b.build()
}

fn rgba(c: [u8; 4]) -> Color {
    Color::from_srgb8(c[0], c[1], c[2], c[3])
}

fn make_pattern(sb: &mut SceneBuilder<'_>, spec: &PaintSpec) -> Option<Paint> {
    let PaintSpec::Pattern {
        size,
        step,
        transform,
        color,
        shapes,
        nested,
    } = spec
    else {
        return None;
    };
    // Whole steps now and then, where cells map to pixels one to one.
    let along = |size: f64, step: f64| (size * step).max(0.5);
    let tiling = Tiling {
        x_step: along(size.0, step.0),
        y_step: along(size.1, step.1).ceil(),
        uncolored: color.is_some(),
        ..Tiling::new(Rect::new(1.5, -2.0, 1.5 + size.0, -2.0 + size.1))
    };
    sb.push_pattern(&tiling).ok()?;
    for (shade, shape) in shapes {
        let paint = Paint::Solid(rgba(*shade).into());
        let _ = sb.fill(
            FillRule::EvenOdd,
            Affine::IDENTITY,
            &paint,
            &build_path(shape),
        );
    }
    let inner = Paint::Pattern {
        pattern: sb.pop_pattern().ok()?,
        transform: sb.intern_transform(Affine::new(*transform)).ok()?,
        color: color.map(|c| rgba(c).into()),
    };
    if !nested {
        return Some(inner);
    }
    sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 23.0, 17.5)))
        .ok()?;
    let disc = PathBuilder::new()
        .circle(Point::new(11.0, 9.0), 8.0)
        .build();
    let _ = sb.fill(FillRule::NonZero, Affine::IDENTITY, &inner, &disc);
    Some(Paint::Pattern {
        pattern: sb.pop_pattern().ok()?,
        transform: TransformRef::NONE,
        color: None,
    })
}

fn make_paint(sb: &mut SceneBuilder<'_>, spec: &PaintSpec) -> Option<Paint> {
    if matches!(spec, PaintSpec::Pattern { .. }) {
        return make_pattern(sb, spec);
    }
    let extend = |e: u8| [Extend::Pad, Extend::Repeat, Extend::Reflect][e as usize % 3];
    let mut stops = |c: [u8; 4]| {
        sb.intern_stops(&[
            ColorStop::new(0.0, rgba(c)),
            ColorStop::new(0.5, Color::from_srgb8(250, 220, 90, 128)),
            ColorStop::new(1.0, Color::from_srgb8(c[2], c[0], c[1], 255)),
        ])
        .ok()
    };
    Some(match *spec {
        PaintSpec::Pattern { .. } => return None,
        PaintSpec::Solid(c) => Paint::Solid(rgba(c).into()),
        PaintSpec::Linear(a, b, c, e) => Paint::LinearGradient {
            start: Point::new(a.0, a.1),
            end: Point::new(b.0, b.1),
            stops: stops(c)?,
            extend: extend(e),
        },
        PaintSpec::Radial(center, radius, c, e) => Paint::RadialGradient {
            center: Point::new(center.0, center.1),
            radius,
            focal: None,
            stops: stops(c)?,
            extend: extend(e),
        },
        PaintSpec::Conic(center, start_angle, turns, c, e) => Paint::ConicGradient {
            center: Point::new(center.0, center.1),
            start_angle,
            turns,
            stops: stops(c)?,
            extend: extend(e),
        },
    })
}

/// Builds what the builder accepts of `ops`.
fn scene(ops: &[Op], space: BlendSpace) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.set_blend_space(space).expect("before any draw");
        let font = &fonts_used()[0];
        sb.add_font(
            FontRef::new(0),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .expect("a font");
        let mut layers = 0;
        for op in ops {
            match op {
                Op::Fill {
                    even_odd,
                    transform,
                    paint,
                    path,
                } => {
                    if let Some(paint) = make_paint(&mut sb, paint) {
                        let rule = if *even_odd {
                            FillRule::EvenOdd
                        } else {
                            FillRule::NonZero
                        };
                        let _ = sb.fill(rule, Affine::new(*transform), &paint, &build_path(path));
                    }
                }
                Op::Stroke {
                    width,
                    join,
                    caps,
                    dash,
                    transform,
                    paint,
                    path,
                } => {
                    if let Some(paint) = make_paint(&mut sb, paint) {
                        let cap = [Cap::Butt, Cap::Round, Cap::Square][*caps as usize % 3];
                        let style = StrokeStyle {
                            width: *width,
                            join: [Join::Miter { limit: 4.0 }, Join::Round, Join::Bevel]
                                [*join as usize % 3],
                            start_cap: cap,
                            end_cap: cap,
                            dash: dash.as_ref().map(|p| Dash::new(p, 0.5)),
                        };
                        let _ =
                            sb.stroke(&style, Affine::new(*transform), &paint, &build_path(path));
                    }
                }
                Op::Push {
                    blend,
                    group,
                    shadows,
                    alpha,
                    clip,
                } => {
                    let clip = clip.as_ref().map(|c| build_path(c));
                    if sb
                        .push_layer_with_shadows(
                            &LayerOptions {
                                blend: *blend,
                                alpha: *alpha,
                                isolated: group.0,
                                knockout: group.1,
                            },
                            &build_shadows(shadows),
                            Affine::IDENTITY,
                            clip.as_ref(),
                        )
                        .is_ok()
                    {
                        layers += 1;
                    }
                }
                Op::Mask(light) => {
                    let kind = if *light {
                        MaskKind::Luminosity
                    } else {
                        MaskKind::Alpha
                    };
                    if sb.push_mask(kind).is_ok() {
                        layers += 1;
                    }
                }
                Op::TextClip => {
                    if sb.push_text_clip().is_ok() {
                        layers += 1;
                    }
                }
                Op::Pop => {
                    if layers > 0 && sb.pop_layer().is_ok() {
                        layers -= 1;
                    }
                }
                Op::Shadow {
                    rect: (x, y, w, h),
                    radii: ([tl, tr, br, bl], down),
                    shape: (dx, dy, blur, spread),
                    inset,
                    transform,
                    color,
                } => {
                    let shadow = BoxShadow {
                        offset: Vec2::new(*dx, *dy),
                        blur: *blur,
                        spread: *spread,
                        inset: *inset,
                        ..BoxShadow::new(
                            Rect::new(*x, *y, x + w, y + h),
                            CornerRadii::from(RectRadii::new(*tl, *tr, *br, *bl))
                                .map(|r| Vec2::new(r.x, r.y * down)),
                        )
                    };
                    let _ = sb.box_shadow(&shadow, Affine::new(*transform), rgba(*color).into());
                }
                Op::Image {
                    transform,
                    nearest,
                    alpha,
                } => {
                    let sampling = if *nearest {
                        Sampling::Nearest
                    } else {
                        Sampling::Bilinear
                    };
                    let _ =
                        sb.draw_image(ImageRef::new(0), Affine::new(*transform), sampling, *alpha);
                }
                Op::Glyphs {
                    ids,
                    size,
                    transform,
                    mode,
                    stroke,
                } => {
                    let glyphs: Vec<Glyph> = ids
                        .iter()
                        .enumerate()
                        .map(|(i, &id)| Glyph {
                            id,
                            x: i as f32 * size * 0.6,
                            y: 30.0,
                        })
                        .collect();
                    let paint = Paint::Solid(Color::from_srgb8(20, 30, 90, 255).into());
                    let mode = TextRenderMode::from_u32(*mode).expect("a mode");
                    let style = StrokeStyle::new(stroke.0);
                    let Some(ink) = make_paint(&mut sb, &stroke.1) else {
                        continue;
                    };
                    let _ = sb.draw_text_run(&TextRun {
                        transform: Affine::new(*transform),
                        options: GlyphOptions::default(),
                        mode,
                        stroke: mode.strokes().then_some((&style, &ink)),
                        ..TextRun::new(FontRef::new(0), *size, &paint, &glyphs)
                    });
                }
            }
        }
        while layers > 0 && sb.pop_layer().is_ok() {
            layers -= 1;
        }
        let _ = sb.finish();
    }
    scene
}

fn fonts_used() -> &'static Vec<Font> {
    static FONTS: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| vec![Font::from_bytes(fonts::bytes(fonts::TRUETYPE_VARIABLE), 0).unwrap()])
}

/// A 6 × 5 picture with translucent texels.
fn picture() -> Vec<u8> {
    (0..30u32)
        .flat_map(|i| {
            let a = if i % 4 == 0 { 128 } else { 255 };
            let c = |v: u32| ((v * a) / 255) as u8;
            [c(i * 8 % 256), c(255 - i * 8), c(i * 40 % 256), a as u8]
        })
        .collect()
}

/// Pixels unrelated to their neighbours, and not all premultiplied: colour
/// above alpha, and for a float target components outside `0..=1`.
fn noise(seed: u32, x: i32, y: i32, format: PixelFormat) -> [u8; 16] {
    let mut v = seed ^ (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b);
    let mut out = [0; 16];
    for channel in out.as_chunks_mut::<4>().0 {
        v = (v ^ (v >> 15)).wrapping_mul(0x2c1b_3c6d);
        v ^= v >> 13;
        *channel = if format.is_float() {
            ((v % 1000) as f32 / 700.0 - 0.2).to_ne_bytes()
        } else {
            v.to_ne_bytes()
        };
    }
    out
}

/// A window: its origin and size.
fn window() -> impl Strategy<Value = (i32, i32, u32, u32)> {
    (-10i32..70, -10i32..70, 1u32..40, 1u32..40)
}

/// Every window of a random scene is the whole render's bytes.
#[test]
fn a_window_is_exactly_the_whole_render_there() {
    let reach = Reach::new("a_window_is_exactly_the_whole_render_there");
    proptest!(ProptestConfig::with_cases(512), |(
        ops in prop::collection::vec(op(), 1..10),
        size in (1u32..64, 1u32..64),
        windows in prop::collection::vec(window(), 1..5),
        tile in prop::sample::select(vec![(256u16, 4u16), (16, 2), (7, 3), (64, 8)]),
        render in prop::sample::select(vec![
            (Pipeline::Auto, PixelFormat::Rgba8Premul),
            (Pipeline::Auto, PixelFormat::Bgra8Premul),
            (Pipeline::F32, PixelFormat::Rgba8Premul),
            (Pipeline::Auto, PixelFormat::Rgba32FPremul),
        ]),
        threaded in any::<bool>(),
        shift in (0.0..1.0f64, 0.0..1.0f64),
        srgb in any::<bool>(),
        onto in prop::option::of(any::<u32>()),
    )| {
        let space = if srgb { BlendSpace::Srgb } else { BlendSpace::LinearLight };
        let scene = scene(&ops, space);
        let pixels = picture();
        let views = [ImageView::new(&pixels, 6, 5, PixelFormat::Rgba8Premul)];
        let pool = ScopedPool::new(3);
        let mut params = RenderParams::new(size.0, size.1);
        params.base_color = Color::from_srgb8(250, 248, 240, 255);
        params.transform = Affine::translate((shift.0, shift.1).into());
        params.tile = TileGeometry::new(tile.0, tile.1);
        params.pipeline = render.0;
        params.images = Some(&views);
        params.fonts = Some(fonts_used());
        if threaded {
            params.threads = Some(&pool);
        }
        let format = render.1;
        if onto.is_some() {
            params.backdrop = Backdrop::Target;
        }
        let seed = onto.unwrap_or(0);
        let noise = |x: i32, y: i32| noise(seed, x, y, format);
        let under: Option<tiles::Under<'_>> = if onto.is_some() { Some(&noise) } else { None };
        let bytes = format.bytes_per_pixel();
        let mut renderer = CpuRenderer::new();
        let whole = tiles::render_onto(&mut renderer, &scene, &params, format, None, size, under)
            .expect("the whole render");
        let base = tiles::render(
            &mut renderer, &scene, &params, format, Some((-100_000, -100_000)), 1, 1,
        )
        .expect("the clear");

        // Reached: the scene drew on the surface.
        let drew = (0..size.0 * size.1).any(|i| {
            let (x, y) = ((i % size.0) as i32, (i / size.0) as i32);
            let at = i as usize * bytes;
            let bare = if onto.is_some() { &noise(x, y)[..bytes] } else { &base[..] };
            whole[at..at + bytes] != *bare
        });
        reach.input(drew);

        for (x, y, width, height) in windows {
            let tile = tiles::render_onto(
                &mut renderer, &scene, &params, format, Some((x, y)), (width, height), under,
            )
            .expect("the window");
            for row in 0..height {
                for column in 0..width {
                    let (dx, dy) = (x + column as i32, y + row as i32);
                    let at = (row * width + column) as usize * bytes;
                    let inside = (0..size.0 as i32).contains(&dx) && (0..size.1 as i32).contains(&dy);
                    let kept = noise(dx, dy);
                    let want = if inside {
                        let at = (dy as usize * size.0 as usize + dx as usize) * bytes;
                        &whole[at..at + bytes]
                    } else if onto.is_some() {
                        &kept[..bytes]
                    } else {
                        &base[..]
                    };
                    prop_assert_eq!(
                        &tile[at..at + bytes], want,
                        "window {}×{} at ({}, {}), device pixel ({}, {})",
                        width, height, x, y, dx, dy
                    );
                }
            }
        }
    });
    reach.check();
}
