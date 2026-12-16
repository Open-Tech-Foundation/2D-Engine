//! Source text on glyph runs (TV.6, D-63).
//!
//! The engine stores the text a run was shaped from and hands it back; it
//! never reads it. These tests pin the round trip, every rejection, and that
//! carrying text costs no steady-state allocation.

use otf_2d_engine_color::Color;
use otf_2d_engine_geom::Affine;
use otf_2d_engine_scene::{
    EncodeError, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneDecodeError,
    SourceText,
};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

fn glyphs(n: usize) -> Vec<Glyph> {
    (0..n)
        .map(|i| Glyph::new(i as u32 + 1, i as f32 * 8.0, 0.0))
        .collect()
}

fn draw(
    sb: &mut SceneBuilder<'_>,
    glyphs: &[Glyph],
    text: Option<SourceText<'_>>,
) -> Result<(), EncodeError> {
    sb.add_font(
        FontRef::new(0),
        otf_2d_engine_scene::FontIdentity::new(0x5eed_f00d_cafe_babe, 3),
    )?;
    sb.draw_glyphs(
        FontRef::new(0),
        16.0,
        Affine::IDENTITY,
        &Paint::Solid(Color::BLACK.into()),
        glyphs,
        GlyphOptions::default(),
        text,
    )
}

/// Encodes one run per entry and reads each run's text back.
fn round_trip(runs: &[(usize, Option<SourceText<'_>>)]) -> Vec<Option<(String, Vec<u32>)>> {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        for (n, text) in runs {
            draw(&mut sb, &glyphs(*n), *text).expect("valid run");
        }
        sb.finish().unwrap();
    }
    // Through the byte format too: what a cache hands back must be the same.
    let decoded = Scene::from_bytes(&scene.to_bytes()).expect("decodes");
    assert_eq!(decoded, scene);
    scene
        .glyph_runs()
        .iter()
        .map(|run| {
            scene
                .run_text(run)
                .map(|t| (t.text.to_owned(), t.clusters.to_vec()))
        })
        .collect()
}

#[test]
fn text_and_clusters_read_back_unchanged() {
    // "நன்றி" (Tamil): five code points, three byte each, shaped into three
    // glyphs whose clusters start at bytes 0, 3 and 12.
    let tamil = "நன்றி";
    // Arabic is right to left: glyphs come out visually, so the cluster
    // offsets run backwards.
    let arabic = "شكرا";
    let hindi = "धन्यवाद";
    let read = round_trip(&[
        (3, Some(SourceText::with_clusters(tamil, &[0, 3, 12]))),
        (4, Some(SourceText::with_clusters(arabic, &[6, 4, 2, 0]))),
        (2, Some(SourceText::whole(hindi))),
        (1, None),
        (2, Some(SourceText::with_clusters("fi!", &[0, 2]))),
    ]);
    assert_eq!(read[0], Some((tamil.to_owned(), vec![0, 3, 12])));
    assert_eq!(read[1], Some((arabic.to_owned(), vec![6, 4, 2, 0])));
    assert_eq!(read[2], Some((hindi.to_owned(), vec![])));
    assert_eq!(
        read[3], None,
        "a run without text has none, not an empty one"
    );
    assert_eq!(read[4], Some(("fi!".to_owned(), vec![0, 2])));
}

#[test]
fn empty_text_is_text_not_its_absence() {
    let read = round_trip(&[(1, Some(SourceText::whole("")))]);
    assert_eq!(read[0], Some((String::new(), vec![])));
}

#[test]
fn every_malformed_source_text_is_rejected() {
    let tamil = "நன்றி"; // 15 bytes, characters start every 3
    let cases: [(&str, usize, SourceText<'_>); 6] = [
        (
            "too few clusters",
            3,
            SourceText::with_clusters(tamil, &[0, 3]),
        ),
        (
            "too many clusters",
            1,
            SourceText::with_clusters(tamil, &[0, 3]),
        ),
        (
            "offset past the text",
            2,
            SourceText::with_clusters(tamil, &[0, 30]),
        ),
        (
            "offset at the very end",
            2,
            SourceText::with_clusters(tamil, &[0, 15]),
        ),
        (
            "offset inside a character",
            2,
            SourceText::with_clusters(tamil, &[0, 4]),
        ),
        (
            "clusters into empty text",
            1,
            SourceText::with_clusters("", &[0]),
        ),
    ];
    for (name, n, text) in cases {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        assert_eq!(
            draw(&mut sb, &glyphs(n), Some(text)),
            Err(EncodeError::InvalidSourceText),
            "{name}"
        );
        // Nothing half-encoded is left behind.
        drop(sb);
        assert!(scene.is_empty(), "{name} left a draw");
        assert!(scene.glyph_runs().is_empty(), "{name} left a run");
    }
}

#[test]
fn decoding_rejects_text_that_is_not_utf8_or_clusters_that_do_not_fit() {
    let mut scene = Scene::new();
    {
        let mut sb = SceneBuilder::new(&mut scene);
        draw(
            &mut sb,
            &glyphs(2),
            Some(SourceText::with_clusters("aé", &[0, 1])),
        )
        .unwrap();
        sb.finish().unwrap();
    }
    let bytes = scene.to_bytes();
    // The text buffer holds `a`, then `é` as C3 A9. Find it and break it.
    let at = bytes
        .windows(3)
        .rposition(|w| w == [b'a', 0xc3, 0xa9])
        .expect("the text is in the payload");

    let mut bad_utf8 = bytes.clone();
    bad_utf8[at + 2] = 0x41; // C3 41 is not UTF-8
    assert!(matches!(
        Scene::from_bytes(&bad_utf8),
        Err(SceneDecodeError::UnknownDiscriminant {
            buffer: "glyph_runs",
            ..
        })
    ));

    // The last match is the cluster buffer (the font record after it does
    // not match): its second offset. Point it inside `é`.
    let mut bad_cluster = bytes.clone();
    let cluster = bad_cluster
        .windows(8)
        .rposition(|w| w == [0, 0, 0, 0, 1, 0, 0, 0] || w == [0, 0, 0, 0, 0, 0, 0, 1])
        .expect("the clusters are in the payload");
    bad_cluster[cluster + 4..cluster + 8].copy_from_slice(&2u32.to_ne_bytes());
    assert!(matches!(
        Scene::from_bytes(&bad_cluster),
        Err(SceneDecodeError::DanglingReference {
            buffer: "glyph_runs",
            ..
        })
    ));
}

#[test]
fn source_text_changes_the_scene_hash_but_nothing_else_about_the_run() {
    let encode = |text: Option<SourceText<'_>>| {
        let mut scene = Scene::new();
        let mut sb = SceneBuilder::new(&mut scene);
        draw(&mut sb, &glyphs(2), text).unwrap();
        sb.finish().unwrap();
        scene
    };
    let plain = encode(None);
    let carried = encode(Some(SourceText::with_clusters("ab", &[0, 1])));
    assert_ne!(plain.content_hash(), carried.content_hash());
    assert_eq!(plain.tags(), carried.tags());
    assert_eq!(plain.glyphs(), carried.glyphs());
    let (a, b) = (plain.glyph_runs()[0], carried.glyph_runs()[0]);
    assert_eq!((a.font, a.size, a.glyph_len), (b.font, b.size, b.glyph_len));
}

#[test]
fn re_encoding_a_frame_with_source_text_allocates_nothing() {
    let runs: Vec<Vec<Glyph>> = (1..40).map(glyphs).collect();
    let text = "ஒரு வாக்கியம் — a sentence";
    let clusters: Vec<Vec<u32>> = runs
        .iter()
        .map(|run| {
            let starts: Vec<u32> = text.char_indices().map(|(i, _)| i as u32).collect();
            (0..run.len()).map(|i| starts[i % starts.len()]).collect()
        })
        .collect();
    let frame = |scene: &mut Scene| {
        let mut sb = SceneBuilder::new(scene);
        for (run, clusters) in runs.iter().zip(&clusters) {
            draw(
                &mut sb,
                run,
                Some(SourceText::with_clusters(text, clusters)),
            )
            .unwrap();
        }
        sb.finish().unwrap();
    };
    let mut scene = Scene::new();
    let (_, first) = measure(|| frame(&mut scene));
    assert!(
        first.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    scene.reset();
    let (_, second) = measure(|| frame(&mut scene));
    assert_eq!(
        second.acquisitions(),
        0,
        "I-9: re-encoding with text allocated ({second:?})"
    );
}
