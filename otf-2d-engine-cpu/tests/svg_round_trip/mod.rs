//! The SVG writer's round trip over the golden corpus.
//!
//! A golden scene is written to SVG with `otf-2d-engine-svg`, the SVG is
//! read back through `usvg` and built into a scene again
//! ([`crate::usvg_scene`]), and both scenes are rendered here. The two
//! renders must agree within the parity tolerance below. Along the way the
//! SVG must be well-formed XML, hold only the elements and links the writer
//! promises, and come out byte-identical when written twice.
//!
//! # The parity tolerance
//!
//! The renders differ where the SVG is more exact than the raster path, not
//! where it is wrong: the renderer snaps glyph origins to a quarter pixel
//! across and a whole pixel down (D-93) and its synthetic bold to a step,
//! where the SVG keeps the outlines where they are; the SVG's numbers carry
//! four decimals; and an image or gradient stop passes through 8-bit
//! straight alpha once more. So each pixel of one render must lie within
//! the range of the other render's pixel and its eight neighbours, widened
//! by [`CODES`] — a shift of under a pixel passes, a missing or misplaced
//! shape, a wrong colour or a wrong opacity does not. The check runs both
//! ways, so a hairline that one render lacks fails too.
#![allow(dead_code)]

use otf_2d_engine_cpu::otf_fonts_core::Font;
use otf_2d_engine_cpu::{CpuRenderer, ImageSource, ImageView, PixelFormat, Pixmap, RenderParams};
use otf_2d_engine_geom::Size;
use otf_2d_engine_raster::{FineTables, encode_color};
use otf_2d_engine_scene::{Scene, SceneBuilder, SceneUnit};
use otf_2d_engine_svg::{EncodedImage, SvgOptions, render_svg};
use resvg::usvg;

use crate::usvg_scene::{Accept, convert_with};

/// How far, in 8-bit codes, a pixel may fall outside the other render's
/// 3×3 neighbourhood.
pub const CODES: u8 = 4;

/// How far an isolated outlier may go.
pub const OUTLIER_CODES: u8 = 16;

/// At most one pixel in this many may be an outlier...
pub const OUTLIER_SHARE: usize = 10_000;

/// ...and this many are always allowed.
pub const MIN_OUTLIERS: usize = 4;

/// What a scene borrows to be drawn: fonts, decoded images for the
/// renderer, and the same images as files for the SVG.
#[derive(Default, Clone)]
pub struct Lent<'a> {
    pub fonts: Option<&'a Vec<Font>>,
    pub images: Option<&'a dyn ImageSource>,
    pub files: Vec<EncodedImage<'a>>,
    /// What the SVG render is held to, when not the scene's own render:
    /// [`outlined`] for text.
    pub reference: Option<&'a Scene>,
    /// Write tags that carry a structure role without it.
    pub omit_tag_roles: bool,
}

/// `build` into a scene in pixels, the unit the SVG is written in.
pub fn pixel_scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    {
        let mut sb = SceneBuilder::new(&mut scene);
        build(&mut sb);
        sb.finish().expect("balanced");
    }
    scene
}

/// Writes `scene` as SVG with what `lent` lends.
pub fn write(scene: &Scene, width: u32, height: u32, lent: &Lent<'_>) -> Result<String, String> {
    let mut options = SvgOptions::new();
    if let Some(fonts) = lent.fonts {
        options = options.with_fonts(fonts);
    }
    if !lent.files.is_empty() {
        options = options.with_images(&lent.files);
    }
    if lent.omit_tag_roles {
        options = options.omitting_tag_roles();
    }
    render_svg(
        scene,
        Size::new(f64::from(width), f64::from(height)),
        &options,
    )
    .map_err(|e| format!("write: {e}"))
}

/// The round trip for one scene. `Ok` with the largest excess over the
/// neighbourhood seen (within [`CODES`]), or what failed.
pub fn round_trip(scene: &Scene, width: u32, height: u32, lent: &Lent<'_>) -> Result<u8, String> {
    let svg = write(scene, width, height, lent)?;
    if write(scene, width, height, lent)? != svg {
        return Err("two writes of one scene differ".into());
    }
    check_document(&svg)?;

    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| format!("usvg: {e}"))?;
    let converted = convert_with(
        &tree,
        Accept {
            images: true,
            space: scene.blend_space(),
        },
        SceneUnit::Pixel,
    )?;
    let tables = FineTables::new();
    let decoded: Vec<Vec<u8>> = converted
        .images
        .iter()
        .map(|image| {
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| {
                    encode_color(
                        otf_2d_engine_color::Color::from_srgb8(p[0], p[1], p[2], p[3]),
                        PixelFormat::Rgba8Premul,
                        &tables,
                    )
                })
                .collect()
        })
        .collect();
    let views: Vec<ImageView<'_>> = converted
        .images
        .iter()
        .zip(&decoded)
        .map(|(image, bytes)| {
            ImageView::new(bytes, image.width, image.height, PixelFormat::Rgba8Premul)
        })
        .collect();

    let expected = match lent.reference {
        Some(reference) => render(reference, width, height, None, lent.images)?,
        None => render(scene, width, height, lent.fonts, lent.images)?,
    };
    let actual = render(&converted.scene, width, height, None, Some(&views))?;
    let one = parity(&expected, &actual, width, height).map_err(|e| format!("SVG render: {e}"))?;
    let two =
        parity(&actual, &expected, width, height).map_err(|e| format!("scene render: {e}"))?;
    Ok(one.max(two))
}

/// `svg` drawn by resvg itself, over the same opaque white: what an SVG
/// viewer shows, as RGBA8.
pub fn viewer(svg: &str, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| format!("usvg: {e}"))?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or("size")?;
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap.take())
}

/// Renders onto the opaque white every golden case uses; RGBA8.
pub fn render(
    scene: &Scene,
    width: u32,
    height: u32,
    fonts: Option<&Vec<Font>>,
    images: Option<&dyn ImageSource>,
) -> Result<Vec<u8>, String> {
    let mut pixmap = Pixmap::new(width, height, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(width, height);
    params.base_color = otf_2d_engine_color::Color::from_srgb8(255, 255, 255, 255);
    params.fonts = fonts.map(|f| f as _);
    params.images = images;
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .map_err(|e| format!("render: {e}"))?;
    Ok(pixmap.into_data())
}

/// Every pixel of `a` within `b`'s 3×3 neighbourhood, widened by
/// [`CODES`], bar the outliers the module allows. The largest excess seen,
/// or where it failed.
pub fn parity(a: &[u8], b: &[u8], width: u32, height: u32) -> Result<u8, String> {
    let (w, h) = (width as i64, height as i64);
    let allowed = (width as usize * height as usize / OUTLIER_SHARE).max(MIN_OUTLIERS);
    let mut worst = 0u8;
    let mut outliers = 0usize;
    for y in 0..h {
        for x in 0..w {
            let mut pixel = 0u8;
            for channel in 0..4 {
                let value = a[((y * w + x) * 4 + channel) as usize];
                let (mut low, mut high) = (u8::MAX, u8::MIN);
                for ny in (y - 1).max(0)..=(y + 1).min(h - 1) {
                    for nx in (x - 1).max(0)..=(x + 1).min(w - 1) {
                        let v = b[((ny * w + nx) * 4 + channel) as usize];
                        low = low.min(v);
                        high = high.max(v);
                    }
                }
                let excess = low.saturating_sub(value).max(value.saturating_sub(high));
                if excess > OUTLIER_CODES {
                    return Err(format!(
                        "pixel ({x}, {y}) channel {channel} is {value}, its neighbourhood \
                         {low}..={high}"
                    ));
                }
                pixel = pixel.max(excess);
            }
            if pixel > CODES {
                outliers += 1;
                if outliers > allowed {
                    return Err(format!(
                        "more than {allowed} pixels beyond {CODES} codes, the last at ({x}, {y})"
                    ));
                }
            }
            worst = worst.max(pixel);
        }
    }
    Ok(worst)
}

/// The elements the writer may produce.
const ELEMENTS: &[&str] = &[
    "svg",
    "defs",
    "g",
    "path",
    "rect",
    "image",
    "clipPath",
    "mask",
    "linearGradient",
    "radialGradient",
    "stop",
    "pattern",
    "title",
    "filter",
    "feGaussianBlur",
    "feOffset",
    "feFlood",
    "feComposite",
    "feMerge",
    "feMergeNode",
];

/// The document is well-formed, uses only [`ELEMENTS`], has no event
/// attributes, and links only to its own IDs and to `data:` images.
pub fn check_document(svg: &str) -> Result<(), String> {
    let doc = roxmltree::Document::parse(svg).map_err(|e| format!("not well-formed: {e}"))?;
    let ids: std::collections::HashSet<&str> = doc
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    for node in doc.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        if node.tag_name().namespace() != Some("http://www.w3.org/2000/svg")
            || !ELEMENTS.contains(&name)
        {
            return Err(format!("unexpected element {name}"));
        }
        for attribute in node.attributes() {
            let (key, value) = (attribute.name(), attribute.value());
            if key.starts_with("on") {
                return Err(format!("event attribute {key}"));
            }
            if key == "href" {
                let data = value.starts_with("data:image/png;base64,")
                    || value.starts_with("data:image/jpeg;base64,");
                if !data && !value.strip_prefix('#').is_some_and(|id| ids.contains(id)) {
                    return Err(format!("link {value:?}"));
                }
            }
            if let Some(start) = value.find("url(") {
                let target = &value[start + 4..];
                let id = target
                    .strip_prefix('#')
                    .and_then(|t| t.strip_suffix(')'))
                    .ok_or_else(|| format!("reference {value:?}"))?;
                if !ids.contains(id) {
                    return Err(format!("reference to a missing {id:?}"));
                }
            }
        }
    }
    Ok(())
}

/// Straight 8-bit RGBA as a PNG file.
pub fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(rgba).expect("png data");
    }
    bytes
}

/// `scene` with every glyph run drawn as its exact outlines, filled
/// non-zero and widened by a round-joined stroke for synthetic bold: the
/// run as its font defines it, without the glyph path's snapping to its
/// cache grid (D-93). Solid and gradient paints only, which is all the
/// text goldens use.
pub fn outlined(scene: &Scene, fonts: &[Font]) -> Scene {
    use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
    use otf_2d_engine_scene::{
        Cap, ClipElement, ColorStop, DrawItem, FillRule, Join, Paint, PaintColor, ResolveParams,
        Resolver, StrokeStyle,
    };

    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(-1e6, -1e6, 1e6, 1e6)).without_culling();
    let resolved = resolver.resolve(scene, &params);
    let process = |color: PaintColor| PaintColor::Process(color.process());
    let repaint = |sb: &mut SceneBuilder<'_>, paint: Paint| match paint {
        Paint::Solid(color) => Paint::Solid(process(color)),
        Paint::LinearGradient {
            start,
            end,
            stops,
            extend,
        } => Paint::LinearGradient {
            start,
            end,
            stops: sb
                .intern_stops(
                    &resolved
                        .stops(stops)
                        .map(|s| ColorStop {
                            offset: s.offset,
                            color: process(s.color),
                        })
                        .collect::<Vec<_>>(),
                )
                .expect("stops"),
            extend,
        },
        Paint::RadialGradient {
            center,
            radius,
            focal,
            stops,
            extend,
        } => Paint::RadialGradient {
            center,
            radius,
            focal,
            stops: sb
                .intern_stops(
                    &resolved
                        .stops(stops)
                        .map(|s| ColorStop {
                            offset: s.offset,
                            color: process(s.color),
                        })
                        .collect::<Vec<_>>(),
                )
                .expect("stops"),
            extend,
        },
        other => panic!("outlined: paint {other:?}"),
    };
    let mut out = Scene::with_unit(scene.unit());
    {
        let mut sb = SceneBuilder::new(&mut out);
        for item in resolved.items() {
            match item {
                DrawItem::Fill {
                    rule,
                    path,
                    transform,
                    paint,
                    ..
                } => {
                    let paint = repaint(&mut sb, paint);
                    sb.fill(rule, transform, &paint, &path.to_path())
                        .expect("fill");
                }
                DrawItem::Stroke {
                    style,
                    path,
                    transform,
                    paint,
                    ..
                } => {
                    let paint = repaint(&mut sb, paint);
                    sb.stroke(&style.to_style(), transform, &paint, &path.to_path())
                        .expect("stroke");
                }
                DrawItem::Glyphs {
                    run,
                    transform,
                    paint,
                    ..
                } => {
                    let mode = run.mode();
                    if !mode.fills() && !mode.strokes() {
                        continue;
                    }
                    let mut builder = PathBuilder::new();
                    outline_run(&run, fonts, Affine::IDENTITY, &mut builder);
                    let path = builder.build();
                    let paint = repaint(&mut sb, paint);
                    if mode.fills() {
                        sb.fill(FillRule::NonZero, transform, &paint, &path)
                            .expect("glyphs");
                    }
                    if let Some((style, paint)) = run.stroke() {
                        let paint = repaint(&mut sb, paint);
                        sb.stroke(&style.to_style(), transform, &paint, &path)
                            .expect("text stroke");
                    }
                    let bold = run.options().synthetic_bold;
                    if bold > 0.0 {
                        let style = StrokeStyle {
                            width: bold.min(1.0) * run.size(),
                            join: Join::Round,
                            start_cap: Cap::Butt,
                            end_cap: Cap::Butt,
                            dash: None,
                        };
                        sb.stroke(&style, transform, &paint, &path).expect("bold");
                    }
                }
                DrawItem::BeginLayer {
                    blend,
                    alpha,
                    isolated,
                    knockout,
                    clip,
                    ..
                } => {
                    let (transform, path) = match clip.own() {
                        None => (Affine::IDENTITY, None),
                        Some(ClipElement::Rect(rect)) => (
                            Affine::IDENTITY,
                            Some(PathBuilder::new().rect(rect).build()),
                        ),
                        Some(ClipElement::Path { path, transform }) => {
                            (transform, Some(path.to_path()))
                        }
                        Some(ClipElement::Text(text)) => {
                            let mut builder = PathBuilder::new();
                            for (run, transform) in text.runs() {
                                outline_run(&run, fonts, transform, &mut builder);
                            }
                            (Affine::IDENTITY, Some(builder.build()))
                        }
                    };
                    let options = otf_2d_engine_scene::LayerOptions {
                        blend,
                        alpha,
                        isolated,
                        knockout,
                    };
                    sb.push_layer_with(&options, transform, path.as_ref())
                        .expect("layer");
                }
                DrawItem::EndLayer { .. } => sb.pop_layer().expect("pop"),
                DrawItem::BeginTag { .. } | DrawItem::EndTag => {}
                other => panic!("outlined: item {other:?}"),
            }
        }
        sb.finish().expect("balanced");
    }
    out
}

/// Appends the outlines of `run`'s glyphs, placed and then mapped by `after`.
fn outline_run(
    run: &otf_2d_engine_scene::GlyphRunView<'_>,
    fonts: &[Font],
    after: otf_2d_engine_geom::Affine,
    builder: &mut otf_2d_engine_geom::PathBuilder,
) {
    use otf_2d_engine_geom::Affine;
    use otf_2d_engine_raster::GlyphOutlines;
    let font = &fonts[run.font().get().expect("font")];
    let outlines = GlyphOutlines::new(font, run.variations()).expect("outlines");
    let scale = f64::from(run.size()) / f64::from(outlines.units_per_em());
    let skew = f64::from(run.options().synthetic_skew);
    for glyph in run.glyphs() {
        let place = Affine::new([
            scale,
            0.0,
            scale * skew,
            -scale,
            f64::from(glyph.x),
            f64::from(glyph.y),
        ]);
        outlines
            .outline(glyph.id, place.then(after), builder)
            .expect("outline");
    }
}
