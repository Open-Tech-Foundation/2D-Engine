//! The T1.4 fuzz target: random sequences of builder calls.
//!
//! The property is I-8 stated operationally — whatever a consumer does, every
//! call returns `Ok` or a typed [`EncodeError`], nothing panics, and the scene
//! left behind is structurally valid: balanced layers, balanced nodes, every
//! handle in range.
//!
//! Proptest rather than `cargo-fuzz`: coverage-guided fuzzing needs a nightly
//! toolchain, and the input here is a *sequence of typed calls* rather than a
//! byte string, which is what proptest generates natively. `from_bytes` is
//! where byte-level fuzzing belongs, and `decode_robustness.rs` covers it.

use otf_2d_engine_color::{BlendMode, Color};
use otf_2d_engine_color::{Cmyk, ProcessColor};
use otf_2d_engine_geom::{Affine, CornerRadii, Path, PathBuilder, Point, Rect, RectRadii, Vec2};
use otf_2d_engine_scene::{
    BlendSpace, BoxShadow, ColorStop, ContentTag, Dash, DrawKind, DrawOptions, DropShadow,
    EncodeError, Extend, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, ImageRef, Join,
    LayerOptions, MaskKind, NO_REF, NodeId, OverprintMode, Paint, PaintColor, PatternRef,
    ResolveParams, Resolver, Sampling, Scene, SceneBuilder, ShadowRef, SourceText, SpotRef,
    StopsRef, StrokeStyle, TextRenderMode, TextRun, Tiling, VariationsRef,
};
use otf_2d_engine_testing::reach::Reach;
use proptest::prelude::*;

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

/// One builder call. Handles are generated as raw indices, including ones that
/// name nothing, because a consumer can hold a handle from a scene that has
/// since been reset.
#[derive(Debug, Clone)]
enum Op {
    Fill {
        even_odd: bool,
        transform: [f64; 6],
        paint: PaintSpec,
        path: PathSpec,
        /// 0 none, 1 standard, 2 nonzero.
        overprint: u8,
    },
    /// Interns one of a few spot names, so later spot paints can name it.
    Spot(u8),
    /// D-100: declare sRGB (`true`) or linear light.
    Space(bool),
    /// Adds one of three font handles as one of two faces: sometimes new,
    /// sometimes the same again, sometimes a conflict (D-97).
    Font {
        font: u8,
        face: u8,
    },
    Stroke {
        style: StrokeSpec,
        transform: [f64; 6],
        paint: PaintSpec,
        path: PathSpec,
    },
    Glyphs {
        size: f32,
        glyphs: Vec<(u32, f32, f32)>,
        variations: u32,
        /// Source text and cluster offsets, often deliberately wrong: offsets
        /// past the end, inside a multi-byte character, the wrong count.
        text: Option<(String, Vec<u32>)>,
        /// Sometimes not finite.
        letter_spacing: Option<f32>,
        /// A text render mode (D-106), and a stroke that may not go with it.
        mode: u32,
        stroke: Option<(StrokeSpec, PaintSpec)>,
    },
    Image {
        alpha: f32,
        transform: [f64; 6],
    },
    PushLayer {
        blend: BlendMode,
        /// Isolated, knockout (D-104).
        group: (bool, bool),
        shadows: Shadows,
        alpha: f32,
        transform: [f64; 6],
        clip: Option<PathSpec>,
    },
    PopLayer,
    /// A layer clipped to the text before it (D-106).
    PushTextClip,
    /// A mask for the innermost layer (D-109); the flag is its kind.
    PushMask(bool),
    /// A box shadow (D-99): a box, radii, an offset, a blur and a spread,
    /// any of them invalid.
    Shadow {
        rect: [f64; 4],
        /// Across each corner, and how many times that down (D-119).
        radii: ([f64; 4], f64),
        offset: [f64; 2],
        blur: f64,
        spread: f64,
        inset: bool,
        transform: [f64; 6],
        color: [u8; 4],
    },
    /// Each field picked from a few strings, empty ones included, or absent.
    PushTag([Option<u8>; 4]),
    PopTag,
    InternStops(Vec<(f32, [u8; 4])>),
    InternVariations(Vec<f32>),
    Node(Vec<Op>),
    /// Begins a pattern (D-105): a box and steps, sometimes invalid.
    PushPattern {
        rect: [f64; 4],
        step: [f64; 2],
        uncolored: bool,
    },
    PopPattern,
}

#[derive(Debug, Clone)]
enum PaintSpec {
    Solid([u8; 4]),
    /// Components drawn from the whole `f32` range: mostly invalid.
    Cmyk([f32; 5]),
    /// A spot handle that may or may not have been interned, at any tint.
    Spot {
        spot: u32,
        tint: f32,
    },
    Linear {
        start: (f64, f64),
        end: (f64, f64),
        stops: u32,
    },
    Radial {
        center: (f64, f64),
        radius: f64,
        focal: Option<(f64, f64)>,
        stops: u32,
    },
    Image,
    /// A pattern handle that may name nothing, coloured or not (D-105).
    Pattern {
        pattern: u32,
        color: Option<[u8; 4]>,
    },
}

#[derive(Debug, Clone)]
struct StrokeSpec {
    width: f32,
    miter: Option<f32>,
    dash: Option<(Vec<f32>, f32)>,
}

#[derive(Debug, Clone)]
struct PathSpec {
    points: Vec<(f64, f64)>,
    close: bool,
}

fn build_path(spec: &PathSpec) -> Path {
    let mut b = PathBuilder::new();
    let mut iter = spec.points.iter();
    if let Some(&(x, y)) = iter.next() {
        b.move_to(Point::new(x, y));
    }
    for &(x, y) in iter {
        b.line_to(Point::new(x, y));
    }
    if spec.close {
        b.close();
    }
    b.build()
}

fn color(rgba: [u8; 4]) -> Color {
    Color::from_srgb8(rgba[0], rgba[1], rgba[2], rgba[3])
}

fn paint(spec: &PaintSpec) -> Paint {
    match spec {
        PaintSpec::Solid(rgba) => Paint::Solid(color(*rgba).into()),
        PaintSpec::Cmyk([c, m, y, k, a]) => Paint::solid(Cmyk::new(*c, *m, *y, *k).with_alpha(*a)),
        PaintSpec::Spot { spot, tint } => Paint::Solid(PaintColor::Spot {
            spot: SpotRef::new(*spot),
            tint: *tint,
            alternate: ProcessColor::Cmyk(Cmyk::new(0.0, 0.5, 1.0, 0.0)),
        }),
        PaintSpec::Linear { start, end, stops } => Paint::LinearGradient {
            start: Point::new(start.0, start.1),
            end: Point::new(end.0, end.1),
            stops: StopsRef::new(*stops),
            extend: Extend::Pad,
        },
        PaintSpec::Radial {
            center,
            radius,
            focal,
            stops,
        } => Paint::RadialGradient {
            center: Point::new(center.0, center.1),
            radius: *radius,
            focal: focal.map(|(x, y)| Point::new(x, y)),
            stops: StopsRef::new(*stops),
            extend: Extend::Reflect,
        },
        PaintSpec::Image => Paint::Image {
            image: ImageRef::new(0),
            sampling: Sampling::Bilinear,
            transform: otf_2d_engine_scene::TransformRef::NONE,
        },
        PaintSpec::Pattern { pattern, color: c } => Paint::Pattern {
            pattern: PatternRef::new(*pattern),
            transform: otf_2d_engine_scene::TransformRef::NONE,
            color: c.map(|c| color(c).into()),
        },
    }
}

fn stroke(spec: &StrokeSpec) -> StrokeStyle {
    let mut style = StrokeStyle::new(spec.width);
    style.join = match spec.miter {
        Some(limit) => Join::Miter { limit },
        None => Join::Round,
    };
    if let Some((pattern, offset)) = &spec.dash {
        style = style.with_dash(Dash::new(pattern, *offset));
    }
    style
}

/// Runs one op. Every outcome must be `Ok` or a typed error — the `Result` is
/// deliberately discarded after being observed, since which one it is depends
/// on the generated input.
fn run(sb: &mut SceneBuilder<'_>, op: &Op) {
    let outcome: Result<(), EncodeError> = match op {
        Op::Space(srgb) => {
            let space = if *srgb {
                BlendSpace::Srgb
            } else {
                BlendSpace::LinearLight
            };
            let allowed = sb.scene().is_empty() || sb.scene().blend_space() == space;
            let result = sb.set_blend_space(space);
            assert_eq!(result.is_ok(), allowed, "set_blend_space({space:?})");
            if result.is_ok() {
                assert_eq!(sb.scene().blend_space(), space);
            }
            result
        }
        Op::Spot(name) => sb
            .spot(["Gold", "PANTONE 185 C", "Varnish", ""][*name as usize % 4])
            .map(|_| ()),
        Op::Font { font, face } => sb.add_font(
            FontRef::new(u32::from(*font % 3)),
            FontIdentity::new(u64::from(*face % 2), 0),
        ),
        Op::Fill {
            even_odd,
            transform,
            paint: p,
            path,
            overprint,
        } => {
            let rule = if *even_odd {
                FillRule::EvenOdd
            } else {
                FillRule::NonZero
            };
            let options = match overprint % 3 {
                0 => DrawOptions::default(),
                1 => DrawOptions::overprint(OverprintMode::Standard),
                _ => DrawOptions::overprint(OverprintMode::Nonzero),
            };
            sb.fill_with(
                rule,
                Affine::new(*transform),
                &paint(p),
                &build_path(path),
                &options,
            )
        }
        Op::Stroke {
            style,
            transform,
            paint: p,
            path,
        } => sb.stroke(
            &stroke(style),
            Affine::new(*transform),
            &paint(p),
            &build_path(path),
        ),
        Op::Glyphs {
            size,
            glyphs,
            variations,
            text,
            letter_spacing,
            mode,
            stroke: outline,
        } => {
            let mode = TextRenderMode::from_u32(*mode).expect("a mode");
            let outline = outline.as_ref().map(|(s, p)| (stroke(s), paint(p)));
            let glyphs: Vec<Glyph> = glyphs
                .iter()
                .map(|&(id, x, y)| Glyph::new(id, x, y))
                .collect();
            sb.draw_text_run(&TextRun {
                options: GlyphOptions {
                    variations: VariationsRef::new(*variations),
                    ..GlyphOptions::default()
                },
                text: text
                    .as_ref()
                    .map(|(text, clusters)| SourceText::with_clusters(text, clusters)),
                letter_spacing: *letter_spacing,
                mode,
                stroke: outline.as_ref().map(|(style, paint)| (style, paint)),
                ..TextRun::new(FontRef::new(0), *size, &Paint::hex(0xffffffff), &glyphs)
            })
        }
        Op::Image { alpha, transform } => sb.draw_image(
            ImageRef::new(0),
            Affine::new(*transform),
            Sampling::Nearest,
            *alpha,
        ),
        Op::PushLayer {
            blend,
            group,
            shadows,
            alpha,
            transform,
            clip,
        } => {
            let clip = clip.as_ref().map(build_path);
            sb.push_layer_with_shadows(
                &LayerOptions {
                    blend: *blend,
                    alpha: *alpha,
                    isolated: group.0,
                    knockout: group.1,
                },
                &build_shadows(shadows),
                Affine::new(*transform),
                clip.as_ref(),
            )
        }
        Op::PopLayer => sb.pop_layer(),
        Op::PushMask(light) => sb.push_mask(mask_kind(*light)),
        Op::PushTextClip => {
            let runs = sb.scene().clip_runs().len();
            let result = sb.push_text_clip();
            assert_eq!(result.is_ok(), sb.scene().clip_runs().len() > runs);
            result
        }
        Op::Shadow {
            rect,
            radii,
            offset,
            blur,
            spread,
            inset,
            transform,
            color,
        } => {
            let [x0, y0, x1, y1] = *rect;
            let ([tl, tr, br, bl], down) = *radii;
            let radii = CornerRadii::from(RectRadii::new(tl, tr, br, bl))
                .map(|r| Vec2::new(r.x, r.y * down));
            let shadow = BoxShadow {
                offset: Vec2::new(offset[0], offset[1]),
                blur: *blur,
                spread: *spread,
                inset: *inset,
                ..BoxShadow::new(Rect::new(x0, y0, x1, y1), radii)
            };
            let [r, g, b, a] = *color;
            let result = sb.box_shadow(
                &shadow,
                Affine::new(*transform),
                Color::from_srgb8(r, g, b, a).into(),
            );
            // Refused exactly when the shadow, or its transform, is invalid,
            // or when the layer already has its mask, which comes last.
            let transform_ok = transform.iter().all(|v| v.is_finite());
            if result != Err(EncodeError::AfterMask) {
                assert_eq!(
                    result.is_ok(),
                    shadow.is_valid() && transform_ok,
                    "{shadow:?}"
                );
            }
            result
        }
        Op::PushTag(fields) => {
            let pick = |f: Option<u8>| f.map(|i| ["", "P", "ஒரு", "figure-1"][i as usize % 4]);
            sb.push_tag(&ContentTag {
                role: pick(fields[0]),
                id: pick(fields[1]),
                alt: pick(fields[2]),
                lang: pick(fields[3]),
            })
        }
        Op::PopTag => sb.pop_tag(),
        Op::PushPattern {
            rect: [x, y, width, height],
            step: [x_step, y_step],
            uncolored,
        } => sb.push_pattern(&Tiling {
            rect: Rect::new(*x, *y, x + width, y + height),
            x_step: *x_step,
            y_step: *y_step,
            uncolored: *uncolored,
        }),
        Op::PopPattern => sb.pop_pattern().map(|pattern| {
            assert!(sb.scene().pattern(pattern).is_some_and(|t| t.is_valid()));
        }),
        Op::InternStops(stops) => {
            let stops: Vec<ColorStop> = stops
                .iter()
                .map(|&(offset, rgba)| ColorStop::new(offset, color(rgba)))
                .collect();
            sb.intern_stops(&stops).map(|_| ())
        }
        Op::InternVariations(coords) => sb.intern_variations(coords).map(|_| ()),
        Op::Node(inner) => {
            let mut scope = sb.push_node(NodeId(inner.len() as u64));
            for op in inner {
                run(&mut scope, op);
            }
            Ok(())
        }
    };
    let _ = outcome;
}

/// `any::<f64>()` already yields NaN, both infinities and subnormals, so the
/// only thing to add is a bias towards coordinates that actually encode —
/// otherwise almost every generated draw is rejected and the interesting paths
/// through the encoder go untested.
fn arb_f64() -> impl Strategy<Value = f64> {
    prop_oneof![3 => -1e4f64..1e4f64, 1 => any::<f64>()]
}

fn arb_f32() -> impl Strategy<Value = f32> {
    prop_oneof![3 => -1e3f32..1e3f32, 1 => any::<f32>()]
}

fn arb_path() -> impl Strategy<Value = PathSpec> {
    (
        prop::collection::vec((arb_f64(), arb_f64()), 0..8),
        any::<bool>(),
    )
        .prop_map(|(points, close)| PathSpec { points, close })
}

fn arb_paint() -> impl Strategy<Value = PaintSpec> {
    prop_oneof![
        any::<[u8; 4]>().prop_map(PaintSpec::Solid),
        prop_oneof![
            prop::array::uniform5(0.0f32..=1.0),
            prop::array::uniform5(arb_f32())
        ]
        .prop_map(PaintSpec::Cmyk),
        (0u32..4, prop_oneof![0.0f32..=1.0, arb_f32()])
            .prop_map(|(spot, tint)| PaintSpec::Spot { spot, tint }),
        ((arb_f64(), arb_f64()), (arb_f64(), arb_f64()), 0u32..4)
            .prop_map(|(start, end, stops)| PaintSpec::Linear { start, end, stops }),
        (
            (arb_f64(), arb_f64()),
            arb_f64(),
            prop::option::of((arb_f64(), arb_f64())),
            0u32..4
        )
            .prop_map(|(center, radius, focal, stops)| PaintSpec::Radial {
                center,
                radius,
                focal,
                stops
            }),
        Just(PaintSpec::Image),
        (0u32..4, prop::option::of(any::<[u8; 4]>()))
            .prop_map(|(pattern, color)| PaintSpec::Pattern { pattern, color }),
    ]
}

fn arb_stroke() -> impl Strategy<Value = StrokeSpec> {
    (
        arb_f32(),
        prop::option::of(arb_f32()),
        prop::option::of((prop::collection::vec(arb_f32(), 0..4), arb_f32())),
    )
        .prop_map(|(width, miter, dash)| StrokeSpec { width, miter, dash })
}

/// Any blend mode, source-over half the time (D-103).
fn blend() -> impl Strategy<Value = BlendMode> {
    prop_oneof![
        Just(BlendMode::SrcOver),
        (0..BlendMode::ALL.len()).prop_map(|i| BlendMode::ALL[i]),
    ]
}

fn arb_op() -> impl Strategy<Value = Op> {
    let leaf = prop_oneof![
        (
            any::<bool>(),
            arb_affine(),
            arb_paint(),
            arb_path(),
            any::<u8>()
        )
            .prop_map(|(even_odd, transform, paint, path, overprint)| Op::Fill {
                even_odd,
                transform,
                paint,
                path,
                overprint,
            }),
        any::<u8>().prop_map(Op::Spot),
        any::<bool>().prop_map(Op::Space),
        (any::<u8>(), any::<u8>()).prop_map(|(font, face)| Op::Font { font, face }),
        (arb_stroke(), arb_affine(), arb_paint(), arb_path()).prop_map(
            |(style, transform, paint, path)| Op::Stroke {
                style,
                transform,
                paint,
                path
            }
        ),
        (
            arb_f32(),
            prop::collection::vec((any::<u32>(), arb_f32(), arb_f32()), 0..6),
            0u32..4,
            // Multi-byte scripts on purpose: Tamil, Devanagari and Arabic are
            // where a cluster offset can land inside a character.
            prop::option::of((
                "[a-zதமிழ்हिंदीعربي]{0,8}",
                prop::collection::vec(0u32..24, 0..6)
            )),
            prop_oneof![
                Just(None),
                (-4.0f32..4.0).prop_map(Some),
                arb_f32().prop_map(Some)
            ],
            0u32..8,
            prop::option::of((arb_stroke(), arb_paint()))
        )
            .prop_map(
                |(size, glyphs, variations, text, letter_spacing, mode, stroke)| Op::Glyphs {
                    size,
                    glyphs,
                    variations,
                    text,
                    letter_spacing,
                    mode,
                    stroke
                }
            ),
        // Short, sound runs, so that clips have something to clip to.
        (0u32..8, 0.5f32..4.0).prop_map(|(mode, width)| Op::Glyphs {
            size: 12.0,
            glyphs: vec![(1, 0.0, 0.0)],
            variations: 0,
            text: None,
            letter_spacing: Some(width),
            mode,
            stroke: TextRenderMode::from_u32(mode)
                .is_some_and(TextRenderMode::strokes)
                .then(|| {
                    let style = StrokeSpec {
                        width,
                        miter: None,
                        dash: None,
                    };
                    (style, PaintSpec::Solid([1, 2, 3, 255]))
                }),
        }),
        Just(Op::PushTextClip),
        any::<bool>().prop_map(Op::PushMask),
        (arb_f32(), arb_affine()).prop_map(|(alpha, transform)| Op::Image { alpha, transform }),
        (
            blend(),
            (
                any::<(bool, bool)>(),
                prop::collection::vec((arb_f64(), arb_f64(), arb_f64(), any::<[u8; 4]>()), 0..3)
            ),
            arb_f32(),
            arb_affine(),
            prop::option::of(arb_path())
        )
            .prop_map(
                |(blend, (group, shadows), alpha, transform, clip)| Op::PushLayer {
                    shadows,
                    blend,
                    group,
                    alpha,
                    transform,
                    clip
                }
            ),
        Just(Op::PopLayer),
        (
            (
                prop::array::uniform4(arb_f64()),
                (
                    prop::array::uniform4(arb_f64()),
                    prop_oneof![3 => Just(1.0), 1 => arb_f64()]
                )
            ),
            (prop::array::uniform2(arb_f64()), arb_f64(), arb_f64()),
            (any::<bool>(), arb_affine(), any::<[u8; 4]>()),
        )
            .prop_map(
                |((rect, radii), (offset, blur, spread), (inset, transform, color))| Op::Shadow {
                    rect,
                    radii,
                    offset,
                    blur,
                    spread,
                    inset,
                    transform,
                    color,
                }
            ),
        prop::array::uniform4(prop::option::of(any::<u8>())).prop_map(Op::PushTag),
        Just(Op::PopTag),
        (
            prop::array::uniform4(prop_oneof![9 => 1.0..30.0f64, 1 => any::<f64>()]),
            prop::array::uniform2(prop_oneof![9 => 4.0..30.0f64, 1 => any::<f64>()]),
            any::<bool>()
        )
            .prop_map(|(rect, step, uncolored)| Op::PushPattern {
                rect,
                step,
                uncolored
            }),
        Just(Op::PopPattern),
        prop::collection::vec((arb_f32(), any::<[u8; 4]>()), 0..4).prop_map(Op::InternStops),
        prop::collection::vec(arb_f32(), 0..4).prop_map(Op::InternVariations),
    ];
    leaf.prop_recursive(2, 12, 4, |inner| {
        prop::collection::vec(inner, 0..4).prop_map(Op::Node)
    })
}

fn arb_affine() -> impl Strategy<Value = [f64; 6]> {
    prop::array::uniform6(arb_f64())
}

/// Everything a scene promises stage 2, checked structurally.
/// The font glyph runs name, so they reach the encoder.
fn add_font(sb: &mut SceneBuilder<'_>) {
    sb.add_font(FontRef::new(0), FontIdentity::new(0, 0))
        .expect("a font");
}

fn mask_kind(light: bool) -> MaskKind {
    if light {
        MaskKind::Luminosity
    } else {
        MaskKind::Alpha
    }
}

/// What the builder targets are to reach: the scene took something to draw.
fn draws(scene: &Scene) -> bool {
    scene.tags().iter().any(|tag| {
        matches!(
            DrawKind::from_u8(tag.kind),
            Some(
                DrawKind::Fill
                    | DrawKind::Stroke
                    | DrawKind::Glyphs
                    | DrawKind::Image
                    | DrawKind::Shadow
            )
        )
    })
}

fn assert_sound(scene: &Scene) {
    // `from_bytes` runs the full handle validation, so a round trip is the
    // strongest structural check available without stage 2 existing yet.
    let decoded = Scene::from_bytes(&scene.to_bytes()).expect("a built scene must validate");
    assert_eq!(decoded.blend_space(), scene.blend_space());
    assert_eq!(decoded.content_hash(), scene.content_hash());
    for layer in scene.layers() {
        assert_ne!(layer.pop_tag, NO_REF, "a layer was left open");
    }
    // Layers, content tags and patterns nest strictly, each closing its own opening.
    let mut open: Vec<(u8, u32)> = Vec::new();
    for tag in scene.tags() {
        match DrawKind::from_u8(tag.kind) {
            Some(DrawKind::PushLayer | DrawKind::BeginTag | DrawKind::BeginPattern) => {
                open.push((tag.kind, tag.payload))
            }
            Some(DrawKind::PopLayer) => {
                assert_eq!(open.pop(), Some((DrawKind::PushLayer.to_u8(), tag.payload)))
            }
            Some(DrawKind::EndPattern) => assert_eq!(
                open.pop(),
                Some((DrawKind::BeginPattern.to_u8(), tag.payload))
            ),
            Some(DrawKind::EndTag) => {
                assert_eq!(open.pop(), Some((DrawKind::BeginTag.to_u8(), tag.payload)))
            }
            _ => {}
        }
    }
    assert!(open.is_empty(), "something was left open: {open:?}");
    for index in 0..scene.content_tags().len() {
        assert!(
            scene
                .content_tag(index as u32)
                .is_some_and(|t| t.is_named())
        );
    }
    for index in 0..scene.shadows().len() {
        assert!(
            scene
                .shadow(ShadowRef::new(index as u32))
                .is_some_and(|s| s.is_valid())
        );
    }
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(otf_2d_engine_geom::Rect::new(0.0, 0.0, 64.0, 64.0));
    for index in 0..scene.patterns().len() {
        let resolved = resolver.resolve_pattern(scene, PatternRef::new(index as u32), &params);
        assert_eq!(resolved.stats().repaired_tags, 0);
        assert_eq!(resolved.stats().unclosed_layers, 0);
    }
    let resolved = resolver.resolve(scene, &params);
    assert_eq!(resolved.stats().repaired_tags, 0);
    assert_eq!(resolved.stats().unclosed_layers, 0);
    for node in scene.node_descs() {
        assert!(node.tag_offset as usize + node.tag_len as usize <= scene.tags().len());
        assert!(node.parent == NO_REF || (node.parent as usize) < scene.node_descs().len());
    }
}

/// A random call sequence never panics and always leaves a sound scene.
#[test]
fn random_call_sequences_are_sound() {
    let reach = Reach::new("random_call_sequences_are_sound");
    proptest!(ProptestConfig { cases: 192, ..ProptestConfig::default() }, |(ops in prop::collection::vec(arb_op(), 0..24))| {
        let mut scene = Scene::new();
        {
            let mut sb = SceneBuilder::new(&mut scene);
            add_font(&mut sb);
            for op in &ops {
                run(&mut sb, op);
            }
            let _ = sb.finish();
        }
        reach.input(draws(&scene));
        assert_sound(&scene);
    });
    reach.check();
}

/// The same, across frame boundaries: `reset` must not leave the builder
/// holding indices into buffers that no longer have them.
#[test]
fn call_sequences_survive_reset() {
    let reach = Reach::new("call_sequences_survive_reset");
    proptest!(ProptestConfig { cases: 192, ..ProptestConfig::default() }, |(
        frames in prop::collection::vec(prop::collection::vec(arb_op(), 0..12), 1..4),
    )| {
        let mut scene = Scene::new();
        let mut drew = false;
        for ops in &frames {
            scene.reset();
            {
                let mut sb = SceneBuilder::new(&mut scene);
                add_font(&mut sb);
                for op in ops {
                    run(&mut sb, op);
                }
                let _ = sb.finish();
            }
            drew |= draws(&scene);
            assert_sound(&scene);
        }
        reach.input(drew);
    });
    reach.check();
}
