//! The TV.2 round trip, shared by the scene tests and the CPU golden corpus
//! (included there with `#[path]`).
//!
//! [`rebuild`] reads every `DrawItem` of a resolved scene and encodes it
//! again through `SceneBuilder`; [`canonical`] renders a resolved scene's
//! items as text with every handle replaced by what it names, so two scenes
//! compare equal when they would write the same output, whatever their
//! handle numbering.
#![allow(dead_code)]

use std::fmt::Write as _;

use otf_2d_engine_geom::{Affine, PathBuilder, Rect};
use otf_2d_engine_scene::{
    ClipElement, ClipView, ColorStop, ContentTag, DrawItem, DrawOptions, GlyphOptions, Paint,
    PaintColor, ResolveParams, ResolvedScene, Resolver, Scene, SceneBuilder, StopsRef, TextRun,
};

/// Resolve parameters that keep everything: identity transform, a target far
/// past any test scene, no culling.
pub fn keep_everything() -> ResolveParams {
    ResolveParams::new(Rect::new(-1.0e6, -1.0e6, 1.0e6, 1.0e6)).without_culling()
}

/// Encodes `resolved` again from its items alone.
pub fn rebuild(resolved: &ResolvedScene<'_>) -> Scene {
    let mut scene = Scene::with_unit(resolved.unit());
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for item in resolved.items() {
            rebuild_item(resolved, &mut sb, item);
        }
        sb.finish().expect("the items nest");
    }
    scene
}

fn rebuild_item(resolved: &ResolvedScene<'_>, sb: &mut SceneBuilder<'_>, item: DrawItem<'_>) {
    let options = |overprint| match overprint {
        Some(mode) => DrawOptions::overprint(mode),
        None => DrawOptions::default(),
    };
    match item {
        DrawItem::Fill {
            rule,
            path,
            transform,
            paint,
            overprint,
            ..
        } => {
            let paint = repaint(resolved, sb, paint);
            sb.fill_with(
                rule,
                transform,
                &paint,
                &path.to_path(),
                &options(overprint),
            )
            .expect("fill");
        }
        DrawItem::Stroke {
            style,
            path,
            transform,
            paint,
            overprint,
            ..
        } => {
            let paint = repaint(resolved, sb, paint);
            sb.stroke_with(
                &style.to_style(),
                transform,
                &paint,
                &path.to_path(),
                &options(overprint),
            )
            .expect("stroke");
        }
        DrawItem::Glyphs {
            run,
            transform,
            paint,
            overprint,
            ..
        } => {
            let paint = repaint(resolved, sb, paint);
            let glyphs: Vec<_> = run.glyphs().collect();
            let mut glyph_options = run.options();
            glyph_options.variations = if run.variations().is_empty() {
                GlyphOptions::default().variations
            } else {
                sb.intern_variations(run.variations()).expect("variations")
            };
            // The face the source scene records, carried over (D-97).
            let identity = resolved
                .scene()
                .font_identity(run.font())
                .expect("a recorded font");
            sb.add_font(run.font(), identity)
                .expect("one face per font");
            let stroke = run
                .stroke()
                .map(|(style, paint)| (style.to_style(), repaint(resolved, sb, paint)));
            sb.draw_text_run(&TextRun {
                transform,
                options: glyph_options,
                text: run.text(),
                letter_spacing: run.letter_spacing(),
                draw: options(overprint),
                mode: run.mode(),
                stroke: stroke.as_ref().map(|(style, paint)| (style, paint)),
                ..TextRun::new(run.font(), run.size(), &paint, &glyphs)
            })
            .expect("glyphs");
        }
        DrawItem::Image {
            image,
            transform,
            sampling,
            alpha,
            ..
        } => sb
            .draw_image(image, transform, sampling, alpha)
            .expect("image"),
        DrawItem::BeginLayer {
            mask: Some(kind), ..
        } => sb.push_mask(kind).expect("mask"),
        DrawItem::BeginLayer {
            blend,
            alpha,
            isolated,
            knockout,
            clip,
            shadows,
            ..
        } => {
            let (transform, path) = match clip.own() {
                // The builder finds the runs again, being the same ones.
                Some(ClipElement::Text(_)) => {
                    sb.push_text_clip().expect("text clip");
                    return;
                }
                None => (Affine::IDENTITY, None),
                Some(ClipElement::Rect(rect)) => (
                    Affine::IDENTITY,
                    Some(PathBuilder::new().rect(rect).build()),
                ),
                Some(ClipElement::Path { path, transform }) => (transform, Some(path.to_path())),
            };
            let options = otf_2d_engine_scene::LayerOptions {
                blend,
                alpha,
                isolated,
                knockout,
            };
            if shadows.is_empty() {
                sb.push_layer_with(&options, transform, path.as_ref())
                    .expect("layer");
                return;
            }
            // A layer has one transform, and here its shadows need it: the
            // clip is moved into its space.
            let shadowed = shadows.transform();
            let path = match (path, shadowed.inverse()) {
                (Some(path), Some(back)) if transform != shadowed => {
                    Some(path.transformed(transform.then(back)))
                }
                (path, _) => path,
            };
            let list: Vec<_> = shadows.iter().collect();
            sb.push_layer_with_shadows(&options, &list, shadowed, path.as_ref())
                .expect("layer");
        }
        DrawItem::EndLayer { .. } => sb.pop_layer().expect("pop layer"),
        DrawItem::BeginTag {
            role,
            id,
            alt,
            lang,
        } => sb
            .push_tag(&ContentTag {
                role,
                id,
                alt,
                lang,
            })
            .expect("tag"),
        DrawItem::EndTag => sb.pop_tag().expect("pop tag"),
        other => panic!("an item this round trip does not know: {other:?}"),
    }
}

/// A paint whose handles name things in the scene being built.
fn repaint(resolved: &ResolvedScene<'_>, sb: &mut SceneBuilder<'_>, paint: Paint) -> Paint {
    let restops = |sb: &mut SceneBuilder<'_>, stops: StopsRef| {
        let stops: Vec<ColorStop> = resolved
            .stops(stops)
            .map(|stop| ColorStop {
                offset: stop.offset,
                color: recolor(resolved, sb, stop.color),
            })
            .collect();
        sb.intern_stops(&stops).expect("stops")
    };
    match paint {
        Paint::Solid(color) => Paint::Solid(recolor(resolved, sb, color)),
        Paint::LinearGradient {
            start,
            end,
            stops,
            extend,
        } => Paint::LinearGradient {
            start,
            end,
            stops: restops(sb, stops),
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
            stops: restops(sb, stops),
            extend,
        },
        Paint::ConicGradient {
            center,
            start_angle,
            turns,
            stops,
            extend,
        } => Paint::ConicGradient {
            center,
            start_angle,
            turns,
            stops: restops(sb, stops),
            extend,
        },
        Paint::Image {
            image,
            sampling,
            transform,
        } => Paint::Image {
            image,
            sampling,
            transform: sb
                .intern_transform(resolved.transform(transform))
                .expect("transform"),
        },
        Paint::Pattern {
            pattern,
            transform,
            color,
        } => {
            let scene = resolved.scene();
            let tiling = scene.pattern(pattern).expect("a pattern");
            let mut resolver = Resolver::new();
            let content = resolver.resolve_pattern(scene, pattern, &keep_everything());
            sb.push_pattern(&tiling).expect("pattern");
            for item in content.items() {
                rebuild_item(&content, sb, item);
            }
            Paint::Pattern {
                pattern: sb.pop_pattern().expect("the content nests"),
                transform: sb
                    .intern_transform(resolved.transform(transform))
                    .expect("transform"),
                color: color.map(|color| recolor(resolved, sb, color)),
            }
        }
    }
}

fn recolor(
    resolved: &ResolvedScene<'_>,
    sb: &mut SceneBuilder<'_>,
    color: PaintColor,
) -> PaintColor {
    match color {
        PaintColor::Spot {
            spot,
            tint,
            alternate,
        } => PaintColor::Spot {
            spot: sb
                .spot(resolved.spot_name(spot).expect("spot name"))
                .expect("spot"),
            tint,
            alternate,
        },
        process => process,
    }
}

/// The items of `resolved` as text, handles replaced by what they name.
pub fn canonical(resolved: &ResolvedScene<'_>) -> Vec<String> {
    resolved
        .items()
        .map(|item| {
            let mut out = String::new();
            match item {
                DrawItem::Fill {
                    rule,
                    path,
                    transform,
                    paint,
                    clip,
                    overprint,
                } => {
                    let elements: Vec<_> = path.elements().collect();
                    write!(
                        out,
                        "fill {rule:?} {:?} {elements:?} {transform:?} {} {} {overprint:?}",
                        path.shape(),
                        paint_text(resolved, paint),
                        clip_text(clip)
                    )
                }
                DrawItem::Stroke {
                    style,
                    path,
                    transform,
                    paint,
                    clip,
                    overprint,
                } => {
                    let elements: Vec<_> = path.elements().collect();
                    write!(
                        out,
                        "stroke {:?} {elements:?} {transform:?} {} {} {overprint:?}",
                        style.to_style(),
                        paint_text(resolved, paint),
                        clip_text(clip)
                    )
                }
                DrawItem::Glyphs {
                    run,
                    transform,
                    paint,
                    clip,
                    overprint,
                } => {
                    let glyphs: Vec<_> = run.glyphs().collect();
                    let options = run.options();
                    write!(
                        out,
                        "glyphs {:?} {} {glyphs:?} {} {} {:?} {:?} {transform:?} {} {} {overprint:?} {:?} {:?}",
                        run.font(),
                        run.size(),
                        options.synthetic_bold,
                        options.synthetic_skew,
                        run.variations(),
                        run.text(),
                        paint_text(resolved, paint),
                        clip_text(clip),
                        run.mode(),
                        run.stroke().map(|(style, paint)| (
                            style.to_style(),
                            paint_text(resolved, paint)
                        ))
                    )
                }
                DrawItem::Image {
                    image,
                    transform,
                    sampling,
                    alpha,
                    clip,
                } => write!(
                    out,
                    "image {image:?} {transform:?} {sampling:?} {alpha} {}",
                    clip_text(clip)
                ),
                DrawItem::BeginLayer {
                    layer,
                    blend,
                    alpha,
                    mixes,
                    isolated,
                    knockout,
                    masked,
                    mask,
                    clip,
                    bounds,
                    shadows,
                } => write!(
                    out,
                    "[ {layer} {blend:?} {alpha} {mixes} {isolated} {knockout} {masked} {mask:?} {} {bounds:?} {:?}",
                    clip_text(clip),
                    shadows
                        .iter()
                        .map(|shadow| (
                            shadow.on_device(shadows.transform()),
                            paint_text(resolved, Paint::Solid(shadow.color)),
                        ))
                        .collect::<Vec<_>>()
                ),
                DrawItem::EndLayer { layer } => write!(out, "] {layer}"),
                DrawItem::BeginTag {
                    role,
                    id,
                    alt,
                    lang,
                } => write!(out, "+tag {role:?} {id:?} {alt:?} {lang:?}"),
                DrawItem::EndTag => write!(out, "-tag"),
                other => write!(out, "{other:?}"),
            }
            .expect("formatting a string");
            out
        })
        .collect()
}

fn paint_text(resolved: &ResolvedScene<'_>, paint: Paint) -> String {
    let color = |color: PaintColor| match color {
        PaintColor::Spot {
            spot,
            tint,
            alternate,
        } => format!(
            "spot({:?}, {tint}, {alternate:?})",
            resolved.spot_name(spot)
        ),
        process => format!("{process:?}"),
    };
    let stops = |stops: StopsRef| {
        resolved
            .stops(stops)
            .map(|stop| format!("{}:{}", stop.offset, color(stop.color)))
            .collect::<Vec<_>>()
            .join(",")
    };
    match paint {
        Paint::Solid(c) => color(c),
        Paint::LinearGradient {
            start,
            end,
            stops: s,
            extend,
        } => format!("linear({start:?},{end:?},{extend:?},[{}])", stops(s)),
        Paint::RadialGradient {
            center,
            radius,
            focal,
            stops: s,
            extend,
        } => format!(
            "radial({center:?},{radius},{focal:?},{extend:?},[{}])",
            stops(s)
        ),
        Paint::ConicGradient {
            center,
            start_angle,
            turns,
            stops: s,
            extend,
        } => format!(
            "conic({center:?},{start_angle},{turns:?},{extend:?},[{}])",
            stops(s)
        ),
        // By what the transform is, not which handle names it.
        Paint::Image {
            image,
            sampling,
            transform,
        } => format!(
            "image({image:?},{sampling:?},{:?})",
            resolved.transform(transform)
        ),
        Paint::Pattern {
            pattern,
            transform,
            color: c,
        } => {
            let scene = resolved.scene();
            let mut resolver = Resolver::new();
            let content = resolver.resolve_pattern(scene, pattern, &keep_everything());
            format!(
                "pattern({:?},{:?},{:?},{:?})",
                scene.pattern(pattern),
                resolved.transform(transform),
                c.map(color),
                canonical(&content)
            )
        }
    }
}

fn clip_text(clip: ClipView<'_>) -> String {
    let parts: Vec<String> = clip
        .iter()
        .map(|element| match element {
            ClipElement::Rect(rect) => format!("rect{rect:?}"),
            ClipElement::Path { path, transform } => {
                let elements: Vec<_> = path.elements().collect();
                format!("path{elements:?}@{transform:?}")
            }
            ClipElement::Text(text) => {
                let runs: Vec<_> = text
                    .runs()
                    .map(|(run, transform)| {
                        let glyphs: Vec<_> = run.glyphs().collect();
                        format!("{:?}{glyphs:?}{:?}@{transform:?}", run.font(), run.mode())
                    })
                    .collect();
                format!("text{runs:?}")
            }
        })
        .collect();
    format!("clip[{}]", parts.join(";"))
}

/// Resolves `scene`, rebuilds it from its items, resolves the rebuild, and
/// asserts the two read the same. Returns the item count.
pub fn assert_round_trip(scene: &Scene) -> usize {
    let mut first = Resolver::new();
    let original = first.resolve(scene, &keep_everything());
    let rebuilt = rebuild(&original);
    let mut second = Resolver::new();
    let again = second.resolve(&rebuilt, &keep_everything());
    let (a, b) = (canonical(&original), canonical(&again));
    for (index, (x, y)) in a.iter().zip(&b).enumerate() {
        assert_eq!(x, y, "item {index} differs after the round trip");
    }
    assert_eq!(a.len(), b.len(), "item count differs after the round trip");
    assert_eq!(original.layers().len(), again.layers().len());
    assert_eq!(original.masks().len(), again.masks().len());
    a.len()
}
