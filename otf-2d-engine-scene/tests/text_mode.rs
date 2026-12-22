//! Text render modes and text clips in the scene (D-106): what the builder
//! accepts, which runs a clip is made of, and what the decoder refuses.

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Rect, Vec2};
use otf_2d_engine_scene::{
    ClipElement, ContentTag, DrawItem, EncodeError, FillRule, FontIdentity, FontRef, Glyph,
    MAX_LAYER_DEPTH, Paint, ResolveParams, Resolver, Scene, SceneBuilder, StrokeStyle,
    TextRenderMode, TextRun, Tiling,
};

const FONT: FontRef = FontRef::new(0);

fn ink() -> Paint {
    Paint::hex(0x336699ff)
}

fn build(content: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.add_font(FONT, FontIdentity::new(1, 0)).unwrap();
    content(&mut sb);
    sb.finish().unwrap();
    scene
}

/// A run of one glyph, whose ID names it in the tests below.
fn text(sb: &mut SceneBuilder<'_>, id: u32, mode: TextRenderMode) -> Result<(), EncodeError> {
    let (paint, style) = (ink(), StrokeStyle::new(1.0));
    sb.draw_text_run(&TextRun {
        transform: Affine::translate(Vec2::new(f64::from(id), 0.0)),
        mode,
        stroke: mode.strokes().then_some((&style, &paint)),
        ..TextRun::new(FONT, 10.0, &paint, &[Glyph::new(id, 0.0, 0.0)])
    })
}

fn square() -> Path {
    PathBuilder::new()
        .rect(Rect::new(0.0, 0.0, 4.0, 4.0))
        .build()
}

fn fill(sb: &mut SceneBuilder<'_>) {
    sb.fill(FillRule::NonZero, Affine::IDENTITY, &ink(), &square())
        .unwrap();
}

/// The glyph of each run in effect as a clip, for each fill in the scene.
fn clips(scene: &Scene) -> Vec<Vec<u32>> {
    let mut resolver = Resolver::new();
    let params = ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0));
    let resolved = resolver.resolve(scene, &params);
    let runs = |clip: ClipElement<'_>| match clip {
        ClipElement::Text(text) => text
            .runs()
            .map(|(run, transform)| {
                let id = run.glyphs().next().unwrap().id;
                assert_eq!(transform.translation().x, f64::from(id));
                id
            })
            .collect(),
        other => panic!("{other:?}"),
    };
    resolved
        .items()
        .filter_map(|item| match item {
            DrawItem::Fill { clip, .. } => {
                Some(clip.iter().flat_map(|e| -> Vec<u32> { runs(e) }).collect())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn modes_are_pdfs() {
    use TextRenderMode as Mode;
    let table = [
        (Mode::Fill, true, false, false),
        (Mode::Stroke, false, true, false),
        (Mode::FillStroke, true, true, false),
        (Mode::Invisible, false, false, false),
        (Mode::FillClip, true, false, true),
        (Mode::StrokeClip, false, true, true),
        (Mode::FillStrokeClip, true, true, true),
        (Mode::Clip, false, false, true),
    ];
    for (number, (mode, fills, strokes, clips)) in table.into_iter().enumerate() {
        assert_eq!(mode as usize, number);
        assert_eq!(Mode::from_u32(number as u32), Some(mode));
        assert_eq!(
            (mode.fills(), mode.strokes(), mode.clips()),
            (fills, strokes, clips),
            "{mode:?}"
        );
    }
    assert_eq!(Mode::from_u32(8), None);
    assert_eq!(Mode::default(), Mode::Fill);
}

#[test]
fn a_run_reads_back_with_its_mode_and_stroke() {
    let scene = build(|sb| {
        for (id, mode) in TextRenderMode::ALL.into_iter().enumerate() {
            text(sb, id as u32, mode).unwrap();
        }
    });
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(&scene, &ResolveParams::new(Rect::new(0.0, 0.0, 9.0, 9.0)));
    let mut modes = Vec::new();
    for item in resolved.items() {
        let DrawItem::Glyphs { run, .. } = item else {
            panic!("{item:?}");
        };
        let stroke = run.stroke();
        assert_eq!(stroke.is_some(), run.mode().strokes());
        if let Some((style, paint)) = stroke {
            assert_eq!((style.width(), paint), (1.0, ink()));
        }
        modes.push(run.mode());
    }
    // The ones that draw nothing are there too.
    assert_eq!(modes, TextRenderMode::ALL);
}

#[test]
fn a_stroke_goes_with_a_mode_that_strokes() {
    let scene = build(|sb| {
        let before = sb.scene().tags().len();
        let (paint, style) = (ink(), StrokeStyle::new(1.0));
        let glyphs = [Glyph::new(1, 0.0, 0.0)];
        let base = TextRun::new(FONT, 10.0, &paint, &glyphs);
        for mode in TextRenderMode::ALL {
            let stroke = (!mode.strokes()).then_some((&style, &paint));
            let run = TextRun {
                mode,
                stroke,
                ..base
            };
            assert_eq!(sb.draw_text_run(&run), Err(EncodeError::InvalidTextStroke));
        }
        let stroked = |style, paint| TextRun {
            mode: TextRenderMode::Stroke,
            stroke: Some((style, paint)),
            ..base
        };
        let bad = StrokeStyle::new(f32::NAN);
        assert_eq!(
            sb.draw_text_run(&stroked(&bad, &paint)),
            Err(EncodeError::NonFiniteCoordinate)
        );
        let missing = Paint::Pattern {
            pattern: otf_2d_engine_scene::PatternRef::new(4),
            transform: otf_2d_engine_scene::TransformRef::NONE,
            color: None,
        };
        assert_eq!(
            sb.draw_text_run(&stroked(&style, &missing)),
            Err(EncodeError::InvalidPattern)
        );
        assert_eq!(sb.scene().tags().len(), before, "a refusal encoded a draw");
    });
    assert!(scene.glyph_runs().is_empty());
}

#[test]
fn a_text_clip_is_the_runs_of_its_own_layer_since_the_last() {
    let layer = |sb: &mut SceneBuilder<'_>| {
        sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
            .unwrap()
    };
    let scene = build(|sb| {
        assert_eq!(sb.push_text_clip(), Err(EncodeError::NoTextClip));
        text(sb, 1, TextRenderMode::Clip).unwrap();
        // One in a layer already closed, one that does not clip.
        layer(sb);
        text(sb, 2, TextRenderMode::Clip).unwrap();
        sb.pop_layer().unwrap();
        text(sb, 3, TextRenderMode::Fill).unwrap();
        // A pattern's content is not here either.
        sb.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 9.0, 9.0)))
            .unwrap();
        text(sb, 4, TextRenderMode::Clip).unwrap();
        sb.push_text_clip().unwrap();
        sb.pop_layer().unwrap();
        sb.pop_pattern().unwrap();
        // Tags make no difference.
        sb.push_tag(&ContentTag::role("P")).unwrap();
        text(sb, 5, TextRenderMode::StrokeClip).unwrap();
        sb.pop_tag().unwrap();
        sb.push_text_clip().unwrap();
        fill(sb);
        // Nested, it narrows; the outer runs are spent.
        assert_eq!(sb.push_text_clip(), Err(EncodeError::NoTextClip));
        text(sb, 6, TextRenderMode::FillClip).unwrap();
        sb.push_text_clip().unwrap();
        fill(sb);
        sb.pop_layer().unwrap();
        sb.pop_layer().unwrap();
        assert_eq!(sb.push_text_clip(), Err(EncodeError::NoTextClip));
        text(sb, 7, TextRenderMode::Clip).unwrap();
        // A run of the enclosing layer waits for its own.
        layer(sb);
        assert_eq!(sb.push_text_clip(), Err(EncodeError::NoTextClip));
        sb.pop_layer().unwrap();
        sb.push_text_clip().unwrap();
        fill(sb);
        sb.pop_layer().unwrap();
    });
    assert_eq!(clips(&scene), [vec![1, 5], vec![1, 5, 6], vec![7]]);
}

#[test]
fn a_text_clip_counts_against_the_layer_depth() {
    build(|sb| {
        for _ in 1..MAX_LAYER_DEPTH {
            sb.push_layer(BlendMode::SrcOver, 1.0, Affine::IDENTITY, None)
                .unwrap();
        }
        text(sb, 1, TextRenderMode::Clip).unwrap();
        sb.push_text_clip().unwrap();
        text(sb, 1, TextRenderMode::Clip).unwrap();
        assert_eq!(
            sb.push_text_clip(),
            Err(EncodeError::LayerDepthExceeded {
                max: MAX_LAYER_DEPTH
            })
        );
        for _ in 0..MAX_LAYER_DEPTH {
            sb.pop_layer().unwrap();
        }
    });
}

/// Invisible text does not make a layer any larger.
#[test]
fn text_that_draws_nothing_has_no_extent() {
    let extent = |mode| {
        let scene = build(|sb| {
            sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
                .unwrap();
            fill(sb);
            text(sb, 1, mode).unwrap();
            sb.pop_layer().unwrap();
        });
        let mut resolver = Resolver::new();
        let page = Rect::new(0.0, 0.0, 64.0, 64.0);
        resolver.resolve(&scene, &ResolveParams::new(page)).layers()[0].bounds
    };
    let square = Rect::new(0.0, 0.0, 4.0, 4.0);
    assert_eq!(extent(TextRenderMode::Invisible), square);
    assert_eq!(extent(TextRenderMode::Clip), square);
    assert_ne!(extent(TextRenderMode::Fill), square);
}

/// Every byte changed: refused, or still sound and resolved without a panic.
#[test]
fn damaged_modes_and_clips_are_refused_or_harmless() {
    let scene = build(|sb| {
        text(sb, 1, TextRenderMode::FillStrokeClip).unwrap();
        text(sb, 2, TextRenderMode::Clip).unwrap();
        sb.push_text_clip().unwrap();
        fill(sb);
        sb.pop_layer().unwrap();
    });
    let bytes = scene.to_bytes();
    assert_eq!(Scene::from_bytes(&bytes).unwrap().clip_runs().len(), 2);
    let mut refused = 0;
    for at in 0..bytes.len() {
        for change in [1, 2, 0x80, 0xff] {
            let mut damaged = bytes.clone();
            damaged[at] ^= change;
            let Ok(scene) = Scene::from_bytes(&damaged) else {
                refused += 1;
                continue;
            };
            for run in scene.glyph_runs() {
                let mode = TextRenderMode::from_u32(run.mode).expect("a known mode");
                assert_eq!(
                    mode.strokes(),
                    (run.stroke as usize) < scene.strokes().len()
                );
            }
            let mut resolver = Resolver::new();
            let resolved =
                resolver.resolve(&scene, &ResolveParams::new(Rect::new(0.0, 0.0, 64.0, 64.0)));
            for item in resolved.items() {
                if let DrawItem::Fill { clip, .. } = item {
                    clip.iter().count();
                }
            }
        }
    }
    assert!(refused > bytes.len(), "{refused} of {}", bytes.len() * 4);
}
