//! The glyph atlas on its own (T4.3, D-93): what goes in comes back byte for
//! byte, the atlas never outgrows its budget, compaction keeps every glyph
//! intact, and a glyph drawn this frame is never evicted.

use otf_2d_engine_cache::{GlyphCache, GlyphKey, GlyphPlacement};

fn key(glyph: u32) -> GlyphKey {
    GlyphKey {
        face: glyph % 3,
        glyph,
        matrix: [64, 0, 0, -64],
        subpixel: (glyph % 4) as u8,
        embolden: 0,
        foreground: 0,
        blend_space: 0,
    }
}

/// A deterministic size for each glyph: 1–`max` pixels each way.
fn size(glyph: u32, max: u32) -> (u32, u32) {
    let h = glyph.wrapping_mul(2_654_435_761);
    (1 + (h >> 8) % max, 1 + (h >> 20) % max)
}

/// Bytes no two glyphs share, so a glyph read back from the wrong place
/// shows.
fn bitmap(glyph: u32, width: u32, height: u32) -> Vec<u8> {
    (0..width * height)
        .map(|i| (glyph.wrapping_mul(31).wrapping_add(i.wrapping_mul(7)) % 251) as u8 + 1)
        .collect()
}

fn placement(width: u32, height: u32) -> GlyphPlacement {
    GlyphPlacement {
        left: -1,
        top: -(height as i32),
        width,
        height,
    }
}

/// Inserts `glyph` at its size, returning whether it was kept.
fn put(cache: &mut GlyphCache, glyph: u32, max: u32) -> bool {
    let (w, h) = size(glyph, max);
    cache.insert(key(glyph), placement(w, h), &bitmap(glyph, w, h))
}

/// The glyph's bytes read back are exactly what went in.
fn check(cache: &GlyphCache, glyph: u32, max: u32) {
    let (w, h) = size(glyph, max);
    let (got, coverage) = cache.coverage(&key(glyph)).expect("cached");
    assert_eq!(got, placement(w, h), "glyph {glyph}");
    let expected = bitmap(glyph, w, h);
    for row in 0..h as usize {
        assert_eq!(
            coverage.row(row),
            &expected[row * w as usize..(row + 1) * w as usize],
            "glyph {glyph} row {row}"
        );
    }
}

#[test]
fn bitmaps_come_back_exactly_as_they_went_in() {
    let mut cache = GlyphCache::with_budget(4 << 20);
    cache.begin_frame();
    for glyph in 0..2000 {
        assert!(put(&mut cache, glyph, 48));
    }
    for glyph in 0..2000 {
        check(&cache, glyph, 48);
    }
    let stats = cache.stats();
    assert!(stats.glyph_coverage_bytes <= 4 << 20);
    assert_eq!(stats.evictions, 0);
}

#[test]
fn empty_and_oversized_glyphs() {
    let mut cache = GlyphCache::with_pages(1 << 20, 256);
    // A space covers nothing but is still a hit next time.
    assert!(cache.insert(key(1), GlyphPlacement::default(), &[]));
    assert_eq!(cache.get(&key(1)), Some(GlyphPlacement::default()));
    // Wider than a page: refused, nothing kept.
    assert!(!cache.insert(key(2), placement(257, 4), &vec![1; 257 * 4]));
    assert!(cache.get(&key(2)).is_none());
    // Too few bytes for the size: refused.
    assert!(!cache.insert(key(3), placement(8, 8), &[1; 10]));
}

/// D-93: a million draws over a working set four times the budget. The atlas
/// never holds more than its budget, and every hit reads the right bytes.
#[test]
fn a_million_draws_never_exceed_the_budget() {
    const BUDGET: usize = 256 << 10;
    const MAX: u32 = 24;
    let mut cache = GlyphCache::with_pages(BUDGET, 128);
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut draws = 0u64;
    while draws < 1_000_000 {
        cache.begin_frame();
        // A frame: mostly a hot set of 300 glyphs, some from a long tail.
        for _ in 0..500 {
            let glyph = if next() % 10 < 8 {
                (next() % 300) as u32
            } else {
                300 + (next() % 3000) as u32
            };
            match cache.get(&key(glyph)) {
                Some(_) => {
                    if draws.is_multiple_of(97) {
                        check(&cache, glyph, MAX);
                    }
                }
                None => {
                    put(&mut cache, glyph, MAX);
                }
            }
            assert!(cache.atlas_bytes() <= BUDGET, "after {draws} draws");
            draws += 1;
        }
    }
    let stats = cache.stats();
    assert!(stats.evictions > 0 && stats.compactions > 0, "{stats:?}");
    assert!(stats.glyph_live_bytes <= stats.glyph_coverage_bytes);
    let hit_rate = stats.glyph_hits as f64 / (stats.glyph_hits + stats.glyph_misses) as f64;
    assert!(hit_rate > 0.75, "hit rate {hit_rate:.3}: {stats:?}");
}

/// Forced fragmentation: fill the atlas, evict every other glyph so no shelf
/// empties, then insert glyphs that only fit once the holes are gathered up.
#[test]
fn compaction_gathers_the_holes_and_keeps_every_glyph() {
    const SIDE: u32 = 128;
    let mut cache = GlyphCache::with_pages((SIDE * SIDE) as usize * 2, SIDE);
    cache.begin_frame();
    // 16×16 glyphs: 8 per shelf, 8 shelves per page, two pages.
    let fixed = |glyph: u32| bitmap(glyph, 16, 16);
    for glyph in 0..128 {
        assert!(
            cache.insert(key(glyph), placement(16, 16), &fixed(glyph)),
            "glyph {glyph}"
        );
    }
    // Full, and every glyph in it drawn this frame: no room.
    assert!(!cache.insert(key(999), placement(16, 16), &fixed(999)));

    // Next frame: keep the odd glyphs in use; the even ones go stale.
    cache.begin_frame();
    for glyph in (1..128).step_by(2) {
        assert!(cache.get(&key(glyph)).is_some());
    }
    // New glyphs need room only the even glyphs' holes can give.
    for glyph in 1000..1040 {
        assert!(
            cache.insert(key(glyph), placement(16, 16), &fixed(glyph)),
            "glyph {glyph}: {:?}",
            cache.stats()
        );
    }
    let stats = cache.stats();
    assert!(stats.compactions >= 1, "{stats:?}");
    assert!(stats.glyph_coverage_bytes <= (SIDE * SIDE) as usize * 2);
    // Every glyph this frame drew survived, bytes intact, wherever it moved.
    for glyph in (1..128).step_by(2).chain(1000..1040) {
        let (_, coverage) = cache.coverage(&key(glyph)).expect("kept");
        let expected = fixed(glyph);
        for row in 0..16 {
            assert_eq!(
                coverage.row(row),
                &expected[row * 16..row * 16 + 16],
                "glyph {glyph}"
            );
        }
    }
}

#[test]
fn a_glyph_drawn_this_frame_is_never_evicted() {
    const SIDE: u32 = 64;
    let mut cache = GlyphCache::with_pages((SIDE * SIDE) as usize, SIDE);
    cache.begin_frame();
    let mut kept = Vec::new();
    for glyph in 0.. {
        if !cache.insert(key(glyph), placement(16, 16), &bitmap(glyph, 16, 16)) {
            break;
        }
        kept.push(glyph);
    }
    // The one page is full of glyphs this frame drew: nothing may go.
    assert_eq!(kept.len(), 16);
    assert_eq!(cache.stats().evictions, 0);
    for glyph in kept {
        assert!(cache.coverage(&key(glyph)).is_some());
    }
    // Next frame, the same insert succeeds by evicting.
    cache.begin_frame();
    assert!(cache.insert(key(500), placement(16, 16), &bitmap(500, 16, 16)));
    assert!(cache.stats().evictions > 0);
}

#[test]
fn removing_a_face_drops_its_glyphs_and_frees_their_room() {
    let mut cache = GlyphCache::with_pages(64 * 64, 64);
    cache.begin_frame();
    for glyph in 0..12 {
        assert!(put(&mut cache, glyph, 12));
    }
    cache.remove_face(0);
    for glyph in 0..12 {
        assert_eq!(
            cache.coverage(&key(glyph)).is_some(),
            glyph % 3 != 0,
            "glyph {glyph}"
        );
    }
    for glyph in (0..12).filter(|g| g % 3 != 0) {
        check(&cache, glyph, 12);
    }
}

/// What the renderer relies on: once a glyph is in for this frame, its
/// bytes stay readable until the frame ends, whatever later inserts evict
/// or compact. Glyphs of many sizes churn through a tight atlas, so
/// compaction repacks shelves often; after every insert, every glyph this
/// frame kept must read back exactly. Any order hidden in the cache's hash
/// map would make this pass or fail by the process's seed, so it runs over
/// many fresh caches.
#[test]
fn a_compaction_never_loses_a_glyph_this_frame_kept() {
    for seed in 0..200u32 {
        let mut cache = GlyphCache::with_pages(2 * 64 * 64, 64);
        for frame in 0..12u32 {
            cache.begin_frame();
            let mut kept: Vec<u32> = Vec::new();
            for i in 0..40u32 {
                let glyph = seed * 7919 + (frame * 13 + i * 5) % 97;
                // A hit is kept for the frame; a miss is kept if it fits.
                if cache.get(&key(glyph)).is_some() || put(&mut cache, glyph, 24) {
                    kept.push(glyph);
                }
                for &glyph in &kept {
                    check(&cache, glyph, 24);
                }
            }
        }
    }
}
