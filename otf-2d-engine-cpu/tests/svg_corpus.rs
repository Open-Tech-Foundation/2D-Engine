//! The M3 gate: resvg's SVG test corpus renders correctly (D-88).
//!
//! Each file under `tests/svg/` is parsed once with `usvg`, which resolves
//! CSS, `use`, units, markers and the like into a plain tree. That tree is
//! drawn twice — through `resvg`, the reference, and through this engine via
//! [`convert`] — so the comparison measures rasterization alone, not SVG
//! parsing, which is not this engine's job.
//!
//! # The comparison
//!
//! Both render onto a transparent target and are read back as straight
//! alpha and straight sRGB colour, each in its own convention (D-32 here,
//! sRGB-byte premultiplication in resvg). Alpha is linear in both, so where a
//! pixel's alpha differs, coverage or opacity differs. Colour is compared
//! where the pixel is substantially opaque in both, weighted by alpha.
//!
//! A pixel is an *edge* pixel when the reference changes within its 3×3
//! neighbourhood: antialiasing lands there, and the engine blends in linear
//! light where resvg blends sRGB bytes (D-31), so edges legitimately differ.
//! Away from edges the two must agree tightly; on edges a looser bound
//! catches a misplaced edge without flagging the blend.
//!
//! # The manifest
//!
//! `tests/svg/manifest.txt` lists every file with its outcome:
//!
//! - `pass`;
//! - `unsupported: <feature>` — not drawn by the engine at M3, so not drawn;
//! - `blend: <why>` — alpha is compared as usual, colour is not, because it
//!   differs by design: translucent or partly covering paint composited in
//!   linear light (D-31), gradient stops interpolated premultiplied (D-71);
//! - `differs: <why>` — rendered, not compared, because neither reference
//!   models what the engine does; each one checked by hand and explained.
//!
//! The test fails when any file's outcome differs from the manifest, so a
//! regression, a newly passing file and a new corpus file all show up.
//! `OTF_BLESS=1` rewrites it: `pass` and `unsupported` are written as found;
//! `blend` and `differs` entries are hand-written and kept, and a file that
//! fails without one stops the bless.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path as FsPath, PathBuf};

use otf_2d_engine_color::{BlendMode, Color, srgb8_to_linear};
use otf_2d_engine_cpu::{CpuRenderer, Pipeline, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point};
use otf_2d_engine_scene::{
    Cap, ColorStop, Dash, DashPattern, Extend, FillRule, Join, Paint, Scene, SceneBuilder,
    StrokeStyle,
};
use resvg::tiny_skia;
use resvg::usvg;

// ------------------------------------------------------------- thresholds

/// Away from edges: alpha within this many codes.
const INTERIOR_ALPHA: u8 = 2;
/// Away from edges: straight colour within this many codes, scaled by the
/// smaller alpha.
const INTERIOR_COLOR: f32 = 3.0;
/// On edges: alpha within this many codes. Coverage agrees closely (D-40);
/// a misplaced edge is off by far more.
const EDGE_ALPHA: u8 = 48;
/// The share of edge pixels allowed beyond [`EDGE_ALPHA`]: corners of
/// joins and caps, where the two strokers place a sliver differently.
const EDGE_SHARE: f64 = 0.02;
/// Colour is compared only where both alphas reach this.
const OPAQUE_ENOUGH: u8 = 128;

// ----------------------------------------------------------- the converter

/// Why a tree cannot be drawn by the engine at M3.
type Unsupported = String;

/// Builds `tree` into a scene, or says which feature it needs that M3 does
/// not draw.
fn convert(tree: &usvg::Tree) -> Result<Scene, Unsupported> {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        group(&mut sb, tree.root(), Affine::IDENTITY)?;
        sb.finish().map_err(|e| format!("scene: {e}"))?;
    }
    Ok(scene)
}

fn affine(t: tiny_skia::Transform) -> Affine {
    Affine::new([
        t.sx as f64,
        t.ky as f64,
        t.kx as f64,
        t.sy as f64,
        t.tx as f64,
        t.ty as f64,
    ])
}

/// `group`'s children, drawn under `parent` (the transform of the space
/// `group` sits in).
fn group(
    sb: &mut SceneBuilder<'_>,
    group: &usvg::Group,
    parent: Affine,
) -> Result<(), Unsupported> {
    if group.mask().is_some() {
        return Err("mask".into());
    }
    if !group.filters().is_empty() {
        return Err("filter".into());
    }
    if group.blend_mode() != usvg::BlendMode::Normal {
        return Err("blend mode (M6)".into());
    }
    let space = affine(group.transform()).then(parent);
    let opacity = group.opacity().get();

    // A clip path's own clip path clips it in turn: open that layer first,
    // so the clip is the intersection.
    let mut layers = 0;
    let mut clip = group.clip_path();
    let mut clips = Vec::new();
    while let Some(c) = clip {
        clips.push(c);
        clip = c.clip_path();
    }
    for c in clips.iter().rev() {
        let path = clip_outline(c)?;
        sb.push_layer(
            BlendMode::SrcOver,
            1.0,
            affine(c.transform()).then(space),
            Some(&path),
        )
        .map_err(|e| format!("clip: {e}"))?;
        layers += 1;
    }
    if opacity < 1.0 {
        sb.push_layer(BlendMode::SrcOver, opacity, Affine::IDENTITY, None)
            .map_err(|e| format!("layer: {e}"))?;
        layers += 1;
    }
    for child in group.children() {
        match child {
            usvg::Node::Group(g) => self::group(sb, g, space)?,
            usvg::Node::Path(p) => path(sb, p, space)?,
            usvg::Node::Image(_) => return Err("image".into()),
            usvg::Node::Text(_) => return Err("text".into()),
        }
    }
    for _ in 0..layers {
        sb.pop_layer().map_err(|e| format!("layer: {e}"))?;
    }
    Ok(())
}

/// A clip path's shapes as one outline in the clip's own space, filled
/// non-zero (D-73).
///
/// resvg unions the shapes. Laid end to end and filled non-zero, they union
/// only while every subpath winds the same way; and an even-odd clip rule
/// is not in the scene's API (D-73). Both are refused rather than drawn
/// wrong.
fn clip_outline(clip: &usvg::ClipPath) -> Result<Path, Unsupported> {
    let mut builder = PathBuilder::new();
    let mut winding = 0.0f64;
    clip_children(clip.root(), Affine::IDENTITY, &mut builder, &mut winding)?;
    Ok(builder.build())
}

fn clip_children(
    group: &usvg::Group,
    parent: Affine,
    builder: &mut PathBuilder,
    winding: &mut f64,
) -> Result<(), Unsupported> {
    for child in group.children() {
        match child {
            usvg::Node::Path(p) => {
                if !p.is_visible() {
                    continue;
                }
                let Some(fill) = p.fill() else { continue };
                let outline = outline(p.data()).transformed(parent);
                if fill.rule() == usvg::FillRule::EvenOdd {
                    return Err("even-odd clip rule (D-73)".into());
                }
                for area in subpath_areas(&outline) {
                    if area == 0.0 {
                        continue;
                    }
                    if *winding != 0.0 && area.signum() != winding.signum() {
                        return Err("clip shapes wound both ways (non-zero union)".into());
                    }
                    *winding = area;
                }
                builder.extend_from_path(&outline);
            }
            usvg::Node::Group(g) => {
                if g.clip_path().is_some() {
                    return Err("clip path inside a clip path's shape".into());
                }
                if g.mask().is_some() || !g.filters().is_empty() {
                    return Err("mask or filter in a clip path".into());
                }
                clip_children(g, affine(g.transform()).then(parent), builder, winding)?;
            }
            usvg::Node::Image(_) => return Err("image".into()),
            usvg::Node::Text(_) => return Err("text".into()),
        }
    }
    Ok(())
}

/// The signed area of each subpath's control polygon: enough to tell which
/// way it winds.
fn subpath_areas(path: &Path) -> Vec<f64> {
    let mut areas = Vec::new();
    let mut ring: Vec<Point> = Vec::new();
    let flush = |ring: &mut Vec<Point>, areas: &mut Vec<f64>| {
        if ring.len() > 2 {
            let mut a = 0.0;
            for i in 0..ring.len() {
                let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
                a += p.x * q.y - q.x * p.y;
            }
            areas.push(a * 0.5);
        }
        ring.clear();
    };
    let mut points = path.points().iter();
    for verb in path.verbs() {
        use otf_2d_engine_geom::PathVerb as V;
        let take = match verb {
            V::MoveTo => {
                flush(&mut ring, &mut areas);
                1
            }
            V::LineTo => 1,
            V::QuadTo => 2,
            V::CurveTo => 3,
            V::ClosePath => 0,
        };
        for _ in 0..take {
            if let Some(p) = points.next() {
                ring.push(*p);
            }
        }
    }
    flush(&mut ring, &mut areas);
    areas
}

fn outline(data: &tiny_skia::Path) -> Path {
    let mut b = PathBuilder::new();
    let p = |p: tiny_skia::Point| Point::new(p.x as f64, p.y as f64);
    for segment in data.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(a) => {
                b.move_to(p(a));
            }
            tiny_skia::PathSegment::LineTo(a) => {
                b.line_to(p(a));
            }
            tiny_skia::PathSegment::QuadTo(c, a) => {
                b.quad_to(p(c), p(a));
            }
            tiny_skia::PathSegment::CubicTo(c1, c2, a) => {
                b.curve_to(p(c1), p(c2), p(a));
            }
            tiny_skia::PathSegment::Close => {
                b.close();
            }
        }
    }
    b.build()
}

fn path(sb: &mut SceneBuilder<'_>, path: &usvg::Path, space: Affine) -> Result<(), Unsupported> {
    if !path.is_visible() {
        return Ok(());
    }
    if !path.rendering_mode().use_shape_antialiasing() {
        return Err("shape-rendering without antialiasing".into());
    }
    let shape = outline(path.data());
    let fill = |sb: &mut SceneBuilder<'_>| -> Result<(), Unsupported> {
        let Some(fill) = path.fill() else {
            return Ok(());
        };
        let rule = match fill.rule() {
            usvg::FillRule::NonZero => FillRule::NonZero,
            usvg::FillRule::EvenOdd => FillRule::EvenOdd,
        };
        let (paint, shift) = paint(sb, fill.paint(), fill.opacity().get(), true)?;
        match shift {
            // The paint lives in a space the path is carried into: draw
            // the path there, under the transform that undoes it.
            Some(g) => {
                let inverse = g.inverse().ok_or("singular gradient transform")?;
                sb.fill(rule, g.then(space), &paint, &shape.transformed(inverse))
            }
            None => sb.fill(rule, space, &paint, &shape),
        }
        .map_err(|e| format!("fill: {e}"))
    };
    let stroke = |sb: &mut SceneBuilder<'_>| -> Result<(), Unsupported> {
        let Some(stroke) = path.stroke() else {
            return Ok(());
        };
        let join = match stroke.linejoin() {
            usvg::LineJoin::Miter => Join::Miter {
                limit: stroke.miterlimit().get(),
            },
            usvg::LineJoin::Round => Join::Round,
            usvg::LineJoin::Bevel => Join::Bevel,
            usvg::LineJoin::MiterClip => return Err("miter-clip join".into()),
        };
        let cap = match stroke.linecap() {
            usvg::LineCap::Butt => Cap::Butt,
            usvg::LineCap::Round => Cap::Round,
            usvg::LineCap::Square => Cap::Square,
        };
        let style = StrokeStyle {
            width: stroke.width().get(),
            join,
            start_cap: cap,
            end_cap: cap,
            dash: stroke.dasharray().map(|pattern| Dash {
                pattern: DashPattern::from_slice(pattern),
                offset: stroke.dashoffset(),
            }),
        };
        let (paint, shift) = paint(sb, stroke.paint(), stroke.opacity().get(), false)?;
        if shift.is_some() {
            return Err("stroke with a skewed radial gradient".into());
        }
        sb.stroke(&style, space, &paint, &shape)
            .map_err(|e| format!("stroke: {e}"))
    };
    match path.paint_order() {
        usvg::PaintOrder::FillAndStroke => {
            fill(sb)?;
            stroke(sb)
        }
        usvg::PaintOrder::StrokeAndFill => {
            stroke(sb)?;
            fill(sb)
        }
    }
}

/// `paint` at `opacity`, in the path's space; or in the space of the
/// returned transform, for a radial gradient whose transform is not a
/// similarity (an elliptical gradient the scene's circles cannot express
/// otherwise). `may_shift` is false for strokes, which cannot be carried.
fn paint(
    sb: &mut SceneBuilder<'_>,
    paint: &usvg::Paint,
    opacity: f32,
    may_shift: bool,
) -> Result<(Paint, Option<Affine>), Unsupported> {
    match paint {
        usvg::Paint::Color(c) => {
            let alpha = (opacity * 255.0 + 0.5) as u8;
            Ok((
                Paint::Solid(Color::from_srgb8(c.red, c.green, c.blue, alpha).into()),
                None,
            ))
        }
        usvg::Paint::Pattern(_) => Err("pattern".into()),
        usvg::Paint::LinearGradient(g) => {
            let stops = stops(sb, g, opacity)?;
            let inverse = affine(g.transform())
                .inverse()
                .ok_or("singular gradient transform")?;
            let [a, b, c, d, e, f] = inverse.as_coefficients();
            let (sx, sy) = (g.x1() as f64, g.y1() as f64);
            let (vx, vy) = (g.x2() as f64 - sx, g.y2() as f64 - sy);
            let length2 = vx * vx + vy * vy;
            if length2 <= 0.0 {
                return Err("degenerate linear gradient".into());
            }
            // t(p) = (G⁻¹p − start)·v / |v|², an affine function of p:
            // its gradient w and value at the origin give the same ramp
            // as a start and end in the path's own space.
            let w = ((a * vx + b * vy) / length2, (c * vx + d * vy) / length2);
            let t0 = ((e - sx) * vx + (f - sy) * vy) / length2;
            let w2 = w.0 * w.0 + w.1 * w.1;
            if w2 <= 0.0 {
                return Err("degenerate linear gradient".into());
            }
            let start = Point::new(-t0 * w.0 / w2, -t0 * w.1 / w2);
            let end = Point::new(start.x + w.0 / w2, start.y + w.1 / w2);
            Ok((
                Paint::LinearGradient {
                    start,
                    end,
                    stops,
                    extend: extend(g.spread_method()),
                },
                None,
            ))
        }
        usvg::Paint::RadialGradient(g) => {
            if g.fr().get() > 0.0 {
                return Err("radial gradient with a focal radius".into());
            }
            let stops = stops(sb, g, opacity)?;
            let transform = affine(g.transform());
            let [a, b, c, d, _, _] = transform.as_coefficients();
            let similarity = ((a - d).abs() < 1e-6 && (b + c).abs() < 1e-6)
                || ((a + d).abs() < 1e-6 && (b - c).abs() < 1e-6);
            let local = |x: f32, y: f32| Point::new(x as f64, y as f64);
            if similarity {
                let scale = (a * a + b * b).sqrt();
                Ok((
                    Paint::RadialGradient {
                        center: transform.transform_point(local(g.cx(), g.cy())),
                        radius: g.r().get() as f64 * scale,
                        focal: Some(transform.transform_point(local(g.fx(), g.fy()))),
                        stops,
                        extend: extend(g.spread_method()),
                    },
                    None,
                ))
            } else if may_shift {
                Ok((
                    Paint::RadialGradient {
                        center: local(g.cx(), g.cy()),
                        radius: g.r().get() as f64,
                        focal: Some(local(g.fx(), g.fy())),
                        stops,
                        extend: extend(g.spread_method()),
                    },
                    Some(transform),
                ))
            } else {
                Ok((Paint::Solid(Color::TRANSPARENT.into()), Some(transform)))
            }
        }
    }
}

fn extend(spread: usvg::SpreadMethod) -> Extend {
    match spread {
        usvg::SpreadMethod::Pad => Extend::Pad,
        usvg::SpreadMethod::Reflect => Extend::Reflect,
        usvg::SpreadMethod::Repeat => Extend::Repeat,
    }
}

fn stops(
    sb: &mut SceneBuilder<'_>,
    gradient: &usvg::BaseGradient,
    opacity: f32,
) -> Result<otf_2d_engine_scene::StopsRef, Unsupported> {
    if gradient.color_interpolation() != usvg::ColorInterpolation::SRGB {
        return Err("linearRGB gradient interpolation".into());
    }
    let stops: Vec<ColorStop> = gradient
        .stops()
        .iter()
        .map(|stop| {
            let c = stop.color();
            // resvg rounds the stop's alpha to a byte; so does this.
            let alpha = ((stop.opacity().get() * opacity) * 255.0 + 0.5) as u8;
            ColorStop::new(
                stop.offset().get(),
                Color::from_srgb8(c.red, c.green, c.blue, alpha),
            )
        })
        .collect();
    sb.intern_stops(&stops).map_err(|e| format!("stops: {e}"))
}

// --------------------------------------------------------- rendering both

struct Picture {
    width: u32,
    height: u32,
    /// Straight alpha, `0..=255`, per pixel.
    alpha: Vec<u8>,
    /// Straight sRGB colour per pixel, `0..=1`; zero where alpha is zero.
    color: Vec<[f32; 3]>,
}

/// How much finer the second reference is rendered.
///
/// resvg at 1× carries two approximations of its own: tiny-skia draws a
/// stroke no wider than a device pixel as a hairline, which spreads coverage
/// by its own rule rather than by area, and it flattens curves and measures
/// dashes more coarsely than the engine. Rendered at four times the size
/// and box-filtered down, every stroke is filled as an area and each pixel
/// is the mean of sixteen antialiased samples — close to exact area. But
/// compositing per sample also removes the *conflation* of per-pixel
/// compositing: where two shapes share an antialiased edge, the one beneath
/// shows through a little. resvg at 1× and this engine both do that, by
/// design. So a file passes when it agrees with either reference: each is a
/// legitimate render under its own antialiasing model, and a wrong shape,
/// paint or edge disagrees with both.
const SUPERSAMPLE: u32 = 4;

fn reference(tree: &usvg::Tree, width: u32, height: u32, n: u32) -> Picture {
    let mut pixmap = tiny_skia::Pixmap::new(width * n, height * n).expect("size");
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(n as f32, n as f32),
        &mut pixmap.as_mut(),
    );
    let mut picture = Picture::new(width, height);
    let data = pixmap.data();
    let samples = (n * n) as f32;
    for y in 0..height {
        for x in 0..width {
            // Premultiplied bytes average to the premultiplied mean.
            let mut sum = [0.0f32; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let at = (((y * n + sy) * width * n + x * n + sx) * 4) as usize;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += data[at + c] as f32;
                    }
                }
            }
            let i = (y * width + x) as usize;
            let a = sum[3] / samples;
            picture.alpha[i] = (a + 0.5) as u8;
            if a > 0.0 {
                let s = |c: f32| (c / samples / a).min(1.0);
                picture.color[i] = [s(sum[0]), s(sum[1]), s(sum[2])];
            }
        }
    }
    picture
}

fn ours(scene: &Scene, width: u32, height: u32, pipeline: Pipeline) -> Picture {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = Color::TRANSPARENT;
    params.pipeline = pipeline;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .expect("render");
    let mut picture = Picture::new(width, height);
    for (i, p) in pixmap.data().as_chunks::<4>().0.iter().enumerate() {
        let a = p[3];
        picture.alpha[i] = a;
        if a > 0 {
            // D-32: each byte encodes the premultiplied linear value.
            let alpha = a as f32 / 255.0;
            let s =
                |c: u8| otf_2d_engine_color::linear_to_srgb((srgb8_to_linear(c) / alpha).min(1.0));
            picture.color[i] = [s(p[0]), s(p[1]), s(p[2])];
        }
    }
    picture
}

impl Picture {
    fn new(width: u32, height: u32) -> Picture {
        let n = width as usize * height as usize;
        Picture {
            width,
            height,
            alpha: vec![0; n],
            color: vec![[0.0; 3]; n],
        }
    }

    /// Whether the picture changes anywhere in the 3×3 block around `i`.
    fn is_edge(&self, i: usize) -> bool {
        let (w, h) = (self.width as i64, self.height as i64);
        let (x, y) = ((i as i64) % w, (i as i64) / w);
        let here = (self.alpha[i], self.color[i]);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                let j = (ny * w + nx) as usize;
                if self.alpha[j].abs_diff(here.0) > 2 {
                    return true;
                }
                let alpha = self.alpha[j].min(here.0) as f32 / 255.0;
                let differs =
                    (0..3).any(|c| (self.color[j][c] - here.1[c]).abs() * alpha * 255.0 > 2.0);
                if differs {
                    return true;
                }
            }
        }
        false
    }
}

/// How two pictures differ.
#[derive(Debug, Default, Clone)]
struct Difference {
    interior_alpha: usize,
    interior_color: usize,
    edge_pixels: usize,
    edge_alpha: usize,
    worst_interior_alpha: u8,
    worst_interior_color: f32,
}

impl Difference {
    fn passes(&self, colour: bool) -> bool {
        self.interior_alpha == 0
            && (!colour || self.interior_color == 0)
            && self.edge_alpha as f64 <= (self.edge_pixels as f64 * EDGE_SHARE).max(4.0)
    }
}

fn compare(expected: &Picture, actual: &Picture) -> Difference {
    let mut d = Difference::default();
    for i in 0..expected.alpha.len() {
        let (ea, aa) = (expected.alpha[i], actual.alpha[i]);
        let alpha_diff = ea.abs_diff(aa);
        let colour_diff = if ea.min(aa) >= OPAQUE_ENOUGH {
            let weight = ea.min(aa) as f32 / 255.0;
            (0..3)
                .map(|c| (expected.color[i][c] - actual.color[i][c]).abs() * weight * 255.0)
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        if expected.is_edge(i) || actual.is_edge(i) {
            d.edge_pixels += 1;
            if alpha_diff > EDGE_ALPHA {
                d.edge_alpha += 1;
            }
        } else {
            if alpha_diff > INTERIOR_ALPHA {
                d.interior_alpha += 1;
            }
            if colour_diff > INTERIOR_COLOR {
                d.interior_color += 1;
            }
            d.worst_interior_alpha = d.worst_interior_alpha.max(alpha_diff);
            d.worst_interior_color = d.worst_interior_color.max(colour_diff);
        }
    }
    d
}

// --------------------------------------------------------------- the test

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/svg")
}

fn svg_files(dir: &FsPath, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            svg_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "svg") {
            out.push(path);
        }
    }
}

/// One file's outcome, as the manifest spells it.
fn outcome(file: &FsPath, recorded: Option<&str>) -> (String, Option<Difference>) {
    let blend = recorded.is_some_and(|r| r.starts_with("blend:"));
    let differs = recorded.is_some_and(|r| r.starts_with("differs:"));
    let data = std::fs::read(file).expect("read");
    let tree = match usvg::Tree::from_data(
        &data,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    ) {
        Ok(tree) => tree,
        Err(e) => return (format!("unsupported: usvg: {e}"), None),
    };
    let size = tree.size().to_int_size();
    let (width, height) = (size.width(), size.height());
    let scene = match convert(&tree) {
        Ok(scene) => scene,
        Err(feature) => return (format!("unsupported: {feature}"), None),
    };
    let references = [
        reference(&tree, width, height, 1),
        reference(&tree, width, height, SUPERSAMPLE),
    ];
    let actual = ours(&scene, width, height, Pipeline::U8);
    // The f32 pipeline must stand up to the same comparison.
    let float = ours(&scene, width, height, Pipeline::F32);
    if differs {
        // Rendered through both pipelines above without error; not compared.
        return (recorded.unwrap_or_default().to_string(), None);
    }
    let mut best = None;
    let mut passes = false;
    for expected in &references {
        let difference = compare(expected, &actual);
        if difference.passes(!blend) && compare(expected, &float).passes(!blend) {
            passes = true;
            best = Some((difference, expected));
            break;
        }
        if best.is_none() {
            best = Some((difference, expected));
        }
    }
    let (difference, expected) = best.expect("two references");
    let verdict = if passes { "pass" } else { "fail" }.to_string();
    if verdict == "fail"
        && let Ok(dir) = std::env::var("OTF_SVG_DUMP")
    {
        let name = file
            .strip_prefix(corpus_dir())
            .unwrap_or(file)
            .with_extension("")
            .to_string_lossy()
            .replace(['/', '\\'], "__");
        side_by_side(expected, &actual)
            .write_png(FsPath::new(&dir).join(format!("{name}.png")))
            .expect("dump");
        std::fs::write(
            FsPath::new(&dir).join(format!("{name}.ref.alpha")),
            &expected.alpha,
        )
        .expect("dump");
        std::fs::write(
            FsPath::new(&dir).join(format!("{name}.ours.alpha")),
            &actual.alpha,
        )
        .expect("dump");
    }
    (verdict, Some(difference))
}

/// The reference on the left and the engine on the right, over white, at
/// twice the size: for looking at a failure.
fn side_by_side(expected: &Picture, actual: &Picture) -> otf_2d_engine_testing::image::Image {
    let (w, h) = (expected.width, expected.height);
    let mut image = otf_2d_engine_testing::image::Image::new(w * 4 + 8, h * 2);
    for (side, picture) in [expected, actual].into_iter().enumerate() {
        for y in 0..h * 2 {
            for x in 0..w * 2 {
                let i = ((y / 2) * w + x / 2) as usize;
                let a = picture.alpha[i] as f32 / 255.0;
                let c = |k: usize| ((picture.color[i][k] * a + 1.0 - a) * 255.0 + 0.5) as u8;
                image.set_pixel(side as u32 * (w * 2 + 8) + x, y, [c(0), c(1), c(2), 255]);
            }
        }
    }
    image
}

#[test]
fn the_resvg_corpus_renders_as_resvg_does() {
    let root = corpus_dir();
    let manifest_path = root.join("manifest.txt");
    let manifest: BTreeMap<String, String> = std::fs::read_to_string(&manifest_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| l.split_once(" | "))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();

    let mut files = Vec::new();
    svg_files(&root, &mut files);
    // The files are independent; spread them over the machine's cores, so
    // the corpus stays quick in an unoptimised build.
    let names: Vec<String> = files
        .iter()
        .map(|file| {
            file.strip_prefix(&root)
                .expect("inside")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let outcomes = std::sync::Mutex::new(vec![None; files.len()]);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    let found = outcome(file, manifest.get(&names[i]).map(String::as_str));
                    outcomes.lock().expect("no worker panicked")[i] = Some(found);
                }
            });
        }
    });
    let outcomes = outcomes.into_inner().expect("no worker panicked");

    let mut results = BTreeMap::new();
    let mut report = String::new();
    for (name, found) in names.into_iter().zip(outcomes) {
        let recorded = manifest.get(&name).cloned();
        let (verdict, difference) = found.expect("every file was rendered");
        if let Some(d) = &difference {
            let _ = writeln!(
                report,
                "{name}: {verdict} interior a={}/{} c={}/{:.1} edge {}/{}",
                d.interior_alpha,
                d.worst_interior_alpha,
                d.interior_color,
                d.worst_interior_color,
                d.edge_alpha,
                d.edge_pixels
            );
        }
        // A blend entry stands for a pass on alpha: keep its reason.
        let verdict = match (&recorded, verdict.as_str()) {
            (Some(r), "pass") if r.starts_with("blend:") => r.clone(),
            _ => verdict,
        };
        results.insert(name, verdict);
    }
    if let Ok(path) = std::env::var("OTF_SVG_REPORT") {
        std::fs::write(path, &report).expect("report");
    }

    let tally = |prefix: &str| results.values().filter(|v| v.starts_with(prefix)).count();
    eprintln!(
        "{} files: {} pass, {} blend, {} unsupported, {} fail",
        results.len(),
        tally("pass"),
        tally("blend:"),
        tally("unsupported:"),
        tally("fail")
    );

    if std::env::var_os("OTF_BLESS").is_some_and(|v| v != "0") {
        let mut text = String::from(
            "# The M3 SVG gate's outcomes (D-88); see tests/svg_corpus.rs.\n\
             # `blend:` and `differs:` entries are written by hand, after checking the file.\n",
        );
        for (name, verdict) in &results {
            assert!(
                verdict != "fail",
                "{name} fails; fix it or explain it, do not bless it"
            );
            let _ = writeln!(text, "{name} | {verdict}");
        }
        std::fs::write(&manifest_path, text).expect("write manifest");
        return;
    }

    let mut mismatches = Vec::new();
    for (name, verdict) in &results {
        match manifest.get(name) {
            Some(recorded) if recorded == verdict => {}
            Some(recorded) => {
                mismatches.push(format!("{name}: manifest {recorded:?}, now {verdict:?}"))
            }
            None => mismatches.push(format!("{name}: not in the manifest, now {verdict:?}")),
        }
    }
    for name in manifest.keys() {
        if !results.contains_key(name) {
            mismatches.push(format!("{name}: in the manifest but not the corpus"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} files differ from the manifest:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

/// For investigating one file: `OTF_SVG_ONE=<file.svg> OTF_SVG_DUMP=<dir>
/// cargo test --test svg_corpus one_file -- --ignored --nocapture`.
#[test]
#[ignore = "a tool, not a check"]
fn one_file() {
    let Ok(file) = std::env::var("OTF_SVG_ONE") else {
        return;
    };
    let (verdict, difference) = outcome(FsPath::new(&file), None);
    eprintln!("{verdict}: {difference:?}");
}
