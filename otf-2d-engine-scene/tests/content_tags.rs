//! Content tags (TV.8, D-65, D-66): carried for vector writers, nesting
//! strictly with layers, never drawn.

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_geom::{Affine, Path, PathBuilder, Rect};
use otf_2d_engine_scene::{
    ContentTag, DrawKind, EncodeError, FillRule, MAX_TAG_DEPTH, NO_REF, Paint, PathRef,
    ResolveParams, ResolvedTag, Resolver, Scene, SceneBuilder, SceneDecodeError,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

fn square(x: f64) -> Path {
    PathBuilder::new()
        .rect(Rect::new(x, 0.0, x + 10.0, 10.0))
        .build()
}

fn fill(sb: &mut SceneBuilder<'_>, x: f64) {
    sb.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x112233ff),
        &square(x),
    )
    .unwrap();
}

fn layer(sb: &mut SceneBuilder<'_>) {
    sb.push_layer(BlendMode::SrcOver, 0.5, Affine::IDENTITY, None)
        .unwrap();
}

/// The draw stream's tag markers, as `+role/id` and `-`.
fn markers(scene: &Scene) -> Vec<String> {
    scene
        .tags()
        .iter()
        .filter_map(|tag| match DrawKind::from_u8(tag.kind)? {
            DrawKind::BeginTag => {
                let t = scene.content_tag(tag.payload)?;
                Some(format!("+{}/{}", t.role.unwrap_or(""), t.id.unwrap_or("")))
            }
            DrawKind::EndTag => Some("-".into()),
            DrawKind::PushLayer => Some("[".into()),
            DrawKind::PopLayer => Some("]".into()),
            _ => Some("d".into()),
        })
        .collect()
}

fn resolve(scene: &Scene, f: impl FnOnce(&otf_2d_engine_scene::ResolvedScene<'_>)) {
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        scene,
        &ResolveParams::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
    );
    f(&resolved);
}

#[test]
fn tags_read_back_nested_as_pushed() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.push_tag(&ContentTag::role("Document")).unwrap();
        fill(&mut sb, 0.0);
        sb.push_tag(&ContentTag::role("P").with_id("intro"))
            .unwrap();
        layer(&mut sb);
        sb.push_tag(&ContentTag::id("inner")).unwrap();
        fill(&mut sb, 20.0);
        sb.pop_tag().unwrap();
        sb.pop_layer().unwrap();
        sb.pop_tag().unwrap();
        sb.pop_tag().unwrap();
        sb.finish().unwrap();
    }
    assert_eq!(
        markers(&scene),
        [
            "+Document/",
            "d",
            "+P/intro",
            "[",
            "+/inner",
            "d",
            "-",
            "]",
            "-",
            "-"
        ]
    );
    // Each closing names its own opening.
    let begins: Vec<u32> = scene
        .tags()
        .iter()
        .filter(|t| t.kind == DrawKind::BeginTag.to_u8())
        .map(|t| t.payload)
        .collect();
    let ends: Vec<u32> = scene
        .tags()
        .iter()
        .filter(|t| t.kind == DrawKind::EndTag.to_u8())
        .map(|t| t.payload)
        .collect();
    assert_eq!(begins, [0, 1, 2]);
    assert_eq!(ends, [2, 1, 0]);

    // Stage 2 places them between the draws, without being draws.
    resolve(&scene, |resolved| {
        let draws = resolved.draws().len() as u32;
        assert_eq!(draws, 4, "two fills and a layer's two boundaries");
        let tags: Vec<(u32, u32, bool)> = resolved
            .tags()
            .iter()
            .map(|t| (t.at, t.tag, t.begin))
            .collect();
        assert_eq!(
            tags,
            [
                (0, 0, true),
                (1, 1, true),
                (2, 2, true),
                (3, 2, false),
                (4, 1, false),
                (4, 0, false)
            ]
        );
        assert_eq!(resolved.stats().repaired_tags, 0);
    });

    // And all of it survives the byte format.
    let decoded = Scene::from_bytes(&scene.to_bytes()).unwrap();
    assert_eq!(decoded, scene);
    assert_eq!(markers(&decoded), markers(&scene));
}

#[test]
fn alt_and_lang_read_back_unchanged() {
    let tags = [
        ContentTag::role("Figure")
            .with_alt("ஒரு வரைபடம்")
            .with_lang("ta-IN"),
        // An empty alt is how tagged PDF marks a figure decorative.
        ContentTag::role("Figure").with_alt(""),
        ContentTag::id("chart-1").with_lang("ar"),
        ContentTag {
            role: Some("Span"),
            id: Some("x"),
            alt: Some("नमस्ते"),
            lang: Some("hi"),
        },
        // An empty role is carried as given when an ID names the tag.
        ContentTag {
            role: Some(""),
            id: Some("only-id"),
            alt: None,
            lang: None,
        },
    ];
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for tag in &tags {
            sb.push_tag(tag).unwrap();
            sb.pop_tag().unwrap();
        }
    }
    let scene = Scene::from_bytes(&scene.to_bytes()).unwrap();
    for (index, tag) in tags.iter().enumerate() {
        assert_eq!(scene.content_tag(index as u32).as_ref(), Some(tag));
    }
    assert_eq!(scene.content_tag(tags.len() as u32), None);
}

#[test]
fn a_tag_must_have_a_role_or_an_id() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    let empty = [
        ContentTag::default(),
        ContentTag::default().with_alt("a picture"),
        ContentTag::default().with_lang("ta-IN"),
        ContentTag::default()
            .with_alt("a picture")
            .with_lang("ta-IN"),
        ContentTag::role(""),
        ContentTag::id(""),
        ContentTag::role("").with_id(""),
    ];
    for tag in &empty {
        assert_eq!(sb.push_tag(tag), Err(EncodeError::EmptyTag), "{tag:?}");
    }
    assert_eq!(sb.tag_depth(), 0);
    drop(sb);
    assert!(scene.tags().is_empty() && scene.content_tags().is_empty());
}

#[test]
fn unbalanced_and_crossing_tags_are_refused_and_leave_nothing_behind() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    // A stray pop.
    assert_eq!(sb.pop_tag(), Err(EncodeError::UnbalancedTag));

    // A layer opened inside a tag cannot outlive it...
    sb.push_tag(&ContentTag::role("Sect")).unwrap();
    layer(&mut sb);
    assert_eq!(sb.pop_tag(), Err(EncodeError::UnbalancedTag));
    // ...and a tag opened inside a layer cannot outlive the layer.
    sb.push_tag(&ContentTag::role("P")).unwrap();
    assert_eq!(sb.pop_layer(), Err(EncodeError::UnbalancedTag));
    // A layer pop with no layer at all is still the layer error.
    let mut other = Scene::new();
    let mut lone = SceneBuilder::new(&mut other);
    lone.push_tag(&ContentTag::role("P")).unwrap();
    assert_eq!(lone.pop_layer(), Err(EncodeError::UnbalancedLayer));
    drop(lone);

    // The refusals changed nothing: unwinding in order still works.
    assert_eq!((sb.depth(), sb.tag_depth()), (1, 2));
    sb.pop_tag().unwrap();
    sb.pop_layer().unwrap();
    sb.pop_tag().unwrap();
    assert_eq!(sb.pop_tag(), Err(EncodeError::UnbalancedTag));
    sb.finish().unwrap();
    assert_eq!(markers(&scene), ["+Sect/", "[", "+P/", "-", "]", "-"]);
}

#[test]
fn dropping_the_builder_closes_open_tags_innermost_first() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.push_tag(&ContentTag::role("Document")).unwrap();
        layer(&mut sb);
        sb.push_tag(&ContentTag::role("P")).unwrap();
        layer(&mut sb);
        fill(&mut sb, 0.0);
    }
    assert_eq!(
        markers(&scene),
        ["+Document/", "[", "+P/", "[", "d", "]", "-", "]", "-"]
    );
    resolve(&scene, |resolved| {
        assert_eq!(resolved.stats().repaired_tags, 0)
    });
}

#[test]
fn finish_reports_open_tags() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    sb.push_tag(&ContentTag::role("P")).unwrap();
    assert_eq!(sb.finish(), Err(EncodeError::UnbalancedTag));
    assert_eq!(markers(&scene), ["+P/", "-"]);

    // With a layer open too, the layer is what is reported.
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    layer(&mut sb);
    sb.push_tag(&ContentTag::role("P")).unwrap();
    assert_eq!(sb.finish(), Err(EncodeError::UnbalancedLayer));
    assert_eq!(markers(&scene), ["[", "+P/", "-", "]"]);
}

#[test]
fn tag_nesting_is_bounded() {
    let mut scene = Scene::new();
    let mut sb = SceneBuilder::new(&mut scene);
    for _ in 0..MAX_TAG_DEPTH {
        sb.push_tag(&ContentTag::role("Div")).unwrap();
    }
    assert_eq!(
        sb.push_tag(&ContentTag::role("Div")),
        Err(EncodeError::TagDepthExceeded { max: MAX_TAG_DEPTH })
    );
    assert_eq!(sb.tag_depth(), MAX_TAG_DEPTH as usize);
}

#[test]
fn tags_survive_culling_and_change_the_content_hash() {
    let build = |tagged: bool| {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        if tagged {
            sb.push_tag(&ContentTag::role("Figure")).unwrap();
        }
        // Far outside the visible region: culled.
        fill(&mut sb, 5000.0);
        if tagged {
            sb.pop_tag().unwrap();
        }
        drop(sb);
        scene
    };
    let tagged = build(true);
    assert_ne!(tagged.content_hash(), build(false).content_hash());
    resolve(&tagged, |resolved| {
        assert_eq!(resolved.stats().culled, 1);
        assert!(resolved.draws().is_empty());
        let tags: Vec<_> = resolved.tags().iter().map(|t| (t.at, t.begin)).collect();
        assert_eq!(tags, [(0, true), (0, false)]);
    });
}

#[test]
fn stage_2_repairs_tags_a_hand_built_scene_leaves_unbalanced() {
    let mut scene = Scene::new();
    let transform = scene.encode_transform(Affine::IDENTITY);
    scene.encode_end_tag(7); // stray: names nothing open
    let outer = scene.encode_begin_tag(&ContentTag::role("Sect"));
    let layer = scene.encode_push_layer(BlendMode::SrcOver, 1.0, transform, PathRef::NONE);
    let inner = scene.encode_begin_tag(&ContentTag::role("P"));
    scene.encode_end_tag(outer); // crosses the layer: dropped
    scene.encode_pop_layer(layer); // closes `inner` first
    // `outer` is left open: closed at the end.

    resolve(&scene, |resolved| {
        let tags: Vec<ResolvedTag> = resolved.tags().to_vec();
        let shape: Vec<(u32, bool)> = tags.iter().map(|t| (t.tag, t.begin)).collect();
        assert_eq!(
            shape,
            [(outer, true), (inner, true), (inner, false), (outer, false)]
        );
        // `inner` closes before the layer's end.
        assert_eq!(tags[2].at, 1, "between BeginLayer and EndLayer");
        assert_eq!(resolved.stats().repaired_tags, 4);
    });
}

#[test]
fn decoding_rejects_tags_the_builder_would_not_write() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.push_tag(&ContentTag::role("QQ").with_alt("zz")).unwrap();
        sb.pop_tag().unwrap();
    }
    let bytes = scene.to_bytes();
    let text_at = bytes.windows(4).position(|w| w == b"QQzz").expect("text");

    // Non-UTF-8 in a tag string.
    let mut utf8 = bytes.clone();
    utf8[text_at + 2] = 0xff;
    assert_eq!(
        Scene::from_bytes(&utf8),
        Err(SceneDecodeError::InvalidValue {
            buffer: "content_tags",
            index: 0
        })
    );

    // The record: role (0, 2), id (NO_REF, 0), alt (2, 2), lang (NO_REF, 0).
    let mut record = Vec::new();
    for word in [0u32, 2, NO_REF, 0, 2, 2, NO_REF, 0] {
        record.extend_from_slice(&word.to_ne_bytes());
    }
    let at = bytes
        .windows(record.len())
        .position(|w| w == record.as_slice())
        .expect("the tag record is in the payload");
    // Role removed: only alt is left, which is not a tag.
    let mut unnamed = bytes.clone();
    unnamed[at..at + 4].copy_from_slice(&NO_REF.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&unnamed),
        Err(SceneDecodeError::InvalidValue {
            buffer: "content_tags",
            index: 0
        })
    );
    // A run past the end of the text.
    let mut past = bytes.clone();
    past[at + 4..at + 8].copy_from_slice(&99u32.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&past),
        Err(SceneDecodeError::DanglingReference {
            buffer: "content_tags",
            index: 0
        })
    );
}

#[test]
fn a_tag_marker_naming_no_tag_does_not_decode() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        sb.push_tag(&ContentTag::role("P")).unwrap();
        sb.pop_tag().unwrap();
    }
    let bytes = scene.to_bytes();
    // The EndTag draw: kind 7, flags 0, reserved 0, then four handles.
    let mut marker = vec![7u8, 0, 0, 0];
    for word in [NO_REF, NO_REF, 0, NO_REF] {
        marker.extend_from_slice(&word.to_ne_bytes());
    }
    let at = bytes
        .windows(marker.len())
        .position(|w| w == marker.as_slice())
        .expect("marker");
    let mut corrupt = bytes.clone();
    corrupt[at + 12..at + 16].copy_from_slice(&3u32.to_ne_bytes());
    assert_eq!(
        Scene::from_bytes(&corrupt),
        Err(SceneDecodeError::DanglingReference {
            buffer: "tags",
            index: 1
        })
    );
}

#[test]
fn re_encoding_and_resolving_tags_allocates_nothing() {
    // Paths are built by the caller; building one allocates by design.
    let path = square(0.0);
    let paint = Paint::hex(0x112233ff);
    let frame = |scene: &mut Scene, resolver: &mut Resolver| {
        {
            let mut sb = SceneBuilder::new(scene);
            sb.push_tag(&ContentTag::role("Document").with_lang("ta-IN"))
                .unwrap();
            for i in 0..40 {
                sb.push_tag(&ContentTag::role("P").with_id("para").with_alt("text"))
                    .unwrap();
                layer(&mut sb);
                let transform = Affine::translate((i as f64, 0.0).into());
                sb.fill(FillRule::NonZero, transform, &paint, &path)
                    .unwrap();
                sb.pop_layer().unwrap();
                sb.pop_tag().unwrap();
            }
            sb.finish().unwrap_err();
        }
        let resolved = resolver.resolve(
            scene,
            &ResolveParams::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
        );
        resolved.tags().len()
    };
    let mut scene = Scene::new();
    let mut resolver = Resolver::new();
    let (count, first) = measure(|| frame(&mut scene, &mut resolver));
    assert_eq!(count, 82);
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    let hash = scene.content_hash();
    scene.reset();
    let (_, second) = measure(|| frame(&mut scene, &mut resolver));
    assert_eq!(second.acquisitions(), 0, "I-9: tags allocated ({second:?})");
    assert_eq!(scene.content_hash(), hash);
}
