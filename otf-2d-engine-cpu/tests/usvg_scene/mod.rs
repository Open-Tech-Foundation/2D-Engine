//! Builds a `usvg` tree into a scene: shared by the resvg corpus test (D-88)
//! and the SVG writer's round trip, which reads `otf-2d-engine-svg` output
//! back through `usvg` and renders it with this engine.
//!
//! Only what the engine draws is converted; anything else is reported as
//! unsupported, never approximated. Images are converted only when asked:
//! the resvg corpus is chosen to use none (D-88).
#![allow(dead_code)]

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Point, Rect};
use otf_2d_engine_scene::{
    BlendSpace, Cap, ColorStop, Dash, DashPattern, Extend, FillRule, ImageRef, Join, LayerOptions,
    MaskKind, Paint, Sampling, Scene, SceneBuilder, SceneUnit, StrokeStyle, Tiling,
};
use resvg::tiny_skia;
use resvg::usvg;

/// Why a tree cannot be drawn by the engine.
pub type Unsupported = String;

/// A converted tree: the scene, and the images it draws as straight RGBA8
/// pixels, indexed by `ImageRef`.
pub struct Converted {
    pub scene: Scene,
    pub images: Vec<DecodedImage>,
}

/// An image the converter decoded: straight-alpha RGBA8, rows packed.
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What the converter accepts beyond paths.
#[derive(Clone, Copy, Default)]
pub struct Accept {
    /// PNG images, decoded into [`Converted::images`].
    pub images: bool,
    /// The scene's blend space (D-100); linear light unless set.
    pub space: BlendSpace,
}

/// Builds `tree` into a scene blending in sRGB, as SVG specifies (D-100),
/// or says which feature it needs that the engine does not draw.
pub fn convert(tree: &usvg::Tree) -> Result<Scene, Unsupported> {
    let accept = Accept {
        space: BlendSpace::Srgb,
        ..Accept::default()
    };
    convert_with(tree, accept, SceneUnit::Logical).map(|c| c.scene)
}

/// [`convert`], accepting `accept` and writing a scene of `unit`.
pub fn convert_with(
    tree: &usvg::Tree,
    accept: Accept,
    unit: SceneUnit,
) -> Result<Converted, Unsupported> {
    let mut scene = Scene::with_unit(unit);
    let mut images = Vec::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.set_blend_space(accept.space)
            .map_err(|e| format!("scene: {e}"))?;
        let mut cx = Cx {
            accept,
            images: &mut images,
        };
        group(&mut sb, &mut cx, tree.root(), Affine::IDENTITY)?;
        sb.finish().map_err(|e| format!("scene: {e}"))?;
    }
    Ok(Converted { scene, images })
}

struct Cx<'a> {
    accept: Accept,
    images: &'a mut Vec<DecodedImage>,
}

fn blend_mode(mode: usvg::BlendMode) -> Result<BlendMode, Unsupported> {
    Ok(match mode {
        usvg::BlendMode::Normal => BlendMode::SrcOver,
        usvg::BlendMode::Multiply => BlendMode::Multiply,
        usvg::BlendMode::Screen => BlendMode::Screen,
        usvg::BlendMode::Overlay => BlendMode::Overlay,
        usvg::BlendMode::Darken => BlendMode::Darken,
        usvg::BlendMode::Lighten => BlendMode::Lighten,
        usvg::BlendMode::ColorDodge => BlendMode::ColorDodge,
        usvg::BlendMode::ColorBurn => BlendMode::ColorBurn,
        usvg::BlendMode::HardLight => BlendMode::HardLight,
        usvg::BlendMode::SoftLight => BlendMode::SoftLight,
        usvg::BlendMode::Difference => BlendMode::Difference,
        usvg::BlendMode::Exclusion => BlendMode::Exclusion,
        usvg::BlendMode::Hue => BlendMode::Hue,
        usvg::BlendMode::Saturation => BlendMode::Saturation,
        usvg::BlendMode::Color => BlendMode::Color,
        usvg::BlendMode::Luminosity => BlendMode::Luminosity,
        usvg::BlendMode::PlusLighter => return Err("plus-lighter".into()),
    })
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
    cx: &mut Cx<'_>,
    group: &usvg::Group,
    parent: Affine,
) -> Result<(), Unsupported> {
    let mut masks = Vec::new();
    let mut mask = group.mask();
    while let Some(m) = mask {
        // The engine measures light in the space the scene blends in.
        let space = match m.color_interpolation() {
            usvg::ColorInterpolation::LinearRGB => BlendSpace::LinearLight,
            _ => BlendSpace::Srgb,
        };
        if m.kind() == usvg::MaskType::Luminance && space != cx.accept.space {
            return Err("a luminance mask in the other colour space".into());
        }
        masks.push(m);
        mask = m.mask();
    }
    if !group.filters().is_empty() {
        return Err("filter".into());
    }
    let blend = blend_mode(group.blend_mode())?;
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
    if opacity < 1.0 || blend != BlendMode::SrcOver {
        sb.push_layer(blend, opacity, Affine::IDENTITY, None)
            .map_err(|e| format!("layer: {e}"))?;
        layers += 1;
    }
    // A layer for each mask, as SVG isolates what it masks.
    for _ in &masks {
        let isolated = LayerOptions {
            isolated: true,
            ..LayerOptions::default()
        };
        sb.push_layer_with(&isolated, Affine::IDENTITY, None)
            .map_err(|e| format!("layer: {e}"))?;
    }
    for child in group.children() {
        match child {
            usvg::Node::Group(g) => self::group(sb, cx, g, space)?,
            usvg::Node::Path(p) => path(sb, cx, p, space)?,
            usvg::Node::Image(i) if cx.accept.images => image(sb, cx, i, space)?,
            usvg::Node::Image(_) => return Err("image".into()),
            usvg::Node::Text(_) => return Err("text".into()),
        }
    }
    for m in &masks {
        let kind = match m.kind() {
            usvg::MaskType::Luminance => MaskKind::Luminosity,
            usvg::MaskType::Alpha => MaskKind::Alpha,
        };
        let r = m.rect();
        let region = PathBuilder::new()
            .rect(Rect::new(
                r.left().into(),
                r.top().into(),
                r.right().into(),
                r.bottom().into(),
            ))
            .build();
        sb.push_mask(kind).map_err(|e| format!("mask: {e}"))?;
        sb.push_layer(BlendMode::SrcOver, 1.0, space, Some(&region))
            .map_err(|e| format!("mask: {e}"))?;
        self::group(sb, cx, m.root(), space)?;
        layers += 3;
        for _ in 0..3 {
            sb.pop_layer().map_err(|e| format!("mask: {e}"))?;
            layers -= 1;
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

fn path(
    sb: &mut SceneBuilder<'_>,
    cx: &mut Cx<'_>,
    path: &usvg::Path,
    space: Affine,
) -> Result<(), Unsupported> {
    if !path.is_visible() {
        return Ok(());
    }
    if !path.rendering_mode().use_shape_antialiasing() {
        return Err("shape-rendering without antialiasing".into());
    }
    let shape = outline(path.data());
    let fill = |sb: &mut SceneBuilder<'_>, cx: &mut Cx<'_>| -> Result<(), Unsupported> {
        let Some(fill) = path.fill() else {
            return Ok(());
        };
        let rule = match fill.rule() {
            usvg::FillRule::NonZero => FillRule::NonZero,
            usvg::FillRule::EvenOdd => FillRule::EvenOdd,
        };
        let (paint, shift) = paint(sb, cx, fill.paint(), fill.opacity().get(), true)?;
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
    let stroke = |sb: &mut SceneBuilder<'_>, cx: &mut Cx<'_>| -> Result<(), Unsupported> {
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
        let (paint, shift) = paint(sb, cx, stroke.paint(), stroke.opacity().get(), false)?;
        if shift.is_some() {
            return Err("stroke with a skewed radial gradient".into());
        }
        sb.stroke(&style, space, &paint, &shape)
            .map_err(|e| format!("stroke: {e}"))
    };
    match path.paint_order() {
        usvg::PaintOrder::FillAndStroke => {
            fill(sb, cx)?;
            stroke(sb, cx)
        }
        usvg::PaintOrder::StrokeAndFill => {
            stroke(sb, cx)?;
            fill(sb, cx)
        }
    }
}

/// `paint` at `opacity`, in the path's space; or in the space of the
/// returned transform, for a radial gradient whose transform is not a
/// similarity (an elliptical gradient the scene's circles cannot express
/// otherwise). `may_shift` is false for strokes, which cannot be carried.
fn paint(
    sb: &mut SceneBuilder<'_>,
    cx: &mut Cx<'_>,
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
        usvg::Paint::Pattern(pattern) => {
            if opacity < 1.0 {
                return Err("pattern under an opacity".into());
            }
            let rect = pattern.rect();
            let tiling = Tiling::new(Rect::new(
                rect.x() as f64,
                rect.y() as f64,
                rect.x() as f64 + rect.width() as f64,
                rect.y() as f64 + rect.height() as f64,
            ));
            sb.push_pattern(&tiling)
                .map_err(|e| format!("pattern: {e}"))?;
            // Its content is measured from the corner of its tile.
            let corner = Affine::translate((tiling.rect.x0, tiling.rect.y0).into());
            group(sb, cx, pattern.root(), corner)?;
            Ok((
                Paint::Pattern {
                    pattern: sb.pop_pattern().map_err(|e| format!("pattern: {e}"))?,
                    transform: sb
                        .intern_transform(affine(pattern.transform()))
                        .map_err(|e| format!("pattern: {e}"))?,
                    color: None,
                },
                None,
            ))
        }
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

/// A PNG image node, decoded and drawn at its pixel size: `usvg` has already
/// folded `x`, `y`, `width`, `height` and `preserveAspectRatio` into the
/// transforms above it.
fn image(
    sb: &mut SceneBuilder<'_>,
    cx: &mut Cx<'_>,
    image: &usvg::Image,
    space: Affine,
) -> Result<(), Unsupported> {
    if !image.is_visible() {
        return Ok(());
    }
    let usvg::ImageKind::PNG(bytes) = image.kind() else {
        return Err("an image that is not a PNG".into());
    };
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
    let mut reader = decoder.read_info().map_err(|e| format!("png: {e}"))?;
    let mut rgba = vec![0; reader.output_buffer_size().ok_or("png: too large")?];
    let info = reader
        .next_frame(&mut rgba)
        .map_err(|e| format!("png: {e}"))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("a PNG that is not 8-bit RGBA".into());
    }
    rgba.truncate(info.buffer_size());
    let (width, height) = (info.width, info.height);
    let size = image.size();
    // The node is `size` across; the scene's image space is pixels.
    let fit = Affine::new([
        f64::from(size.width()) / f64::from(width),
        0.0,
        0.0,
        f64::from(size.height()) / f64::from(height),
        0.0,
        0.0,
    ]);
    let sampling = match image.rendering_mode() {
        usvg::ImageRendering::OptimizeSpeed
        | usvg::ImageRendering::CrispEdges
        | usvg::ImageRendering::Pixelated => Sampling::Nearest,
        _ => Sampling::Bilinear,
    };
    let handle = ImageRef::new(cx.images.len() as u32);
    cx.images.push(DecodedImage {
        width,
        height,
        rgba,
    });
    sb.draw_image(handle, fit.then(space), sampling, 1.0)
        .map_err(|e| format!("image: {e}"))
}
