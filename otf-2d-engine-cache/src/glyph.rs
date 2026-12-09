//! The glyph coverage cache (Doc 03 §5, T4.2).
//!
//! A glyph is rasterized once, as coverage only (A8: one byte per pixel),
//! and every later draw of it — in any colour, gradient or image paint —
//! reuses those bytes: colour is applied when the coverage is painted, never
//! baked in. The backend does the rasterizing; this module only keeps the
//! results and counts hits and misses.
//!
//! T4.2 keys glyphs exactly and keeps every one; T4.3 adds the quantised
//! sizes and subpixel offsets, the byte budget, LRU eviction, compaction and
//! the large-glyph bypass.

use std::collections::HashMap;

/// What makes two glyph bitmaps identical.
///
/// Every field is exact: two draws share a bitmap only when the
/// rasterizer would produce the same bytes for both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    /// The backend's identifier for one font at one variation location.
    pub face: u32,
    /// Glyph index within the font.
    pub glyph: u32,
    /// The bits of the 2×2 matrix from design units to device pixels: size,
    /// scale, rotation and skew.
    pub matrix: [u64; 4],
    /// The bits of the glyph origin's offset within its pixel, `[0, 1)`.
    pub offset: [u64; 2],
}

/// Where a cached glyph's coverage lies, relative to the pixel its origin
/// falls in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphPlacement {
    /// Column of the bitmap's left edge, from the origin's pixel.
    pub left: i32,
    /// Row of the bitmap's top edge, from the origin's pixel.
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    placement: GlyphPlacement,
    offset: usize,
}

/// Rasterized glyph coverage, kept across frames.
#[derive(Debug, Default)]
pub struct GlyphCache {
    entries: HashMap<GlyphKey, Entry>,
    /// Every bitmap, back to back.
    atlas: Vec<u8>,
    hits: u64,
    misses: u64,
}

impl GlyphCache {
    pub fn new() -> GlyphCache {
        GlyphCache::default()
    }

    /// The cached coverage for `key`, counting a hit, or `None`, counting a
    /// miss: the caller then rasterizes it and calls [`insert`](Self::insert).
    pub fn get(&mut self, key: &GlyphKey) -> Option<(GlyphPlacement, &[u8])> {
        match self.entries.get(key) {
            Some(entry) => {
                self.hits += 1;
                let len = entry.placement.width as usize * entry.placement.height as usize;
                let bytes = self.atlas.get(entry.offset..entry.offset + len)?;
                Some((entry.placement, bytes))
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// The cached coverage for `key`, without counting a lookup: for reading
    /// back a glyph [`get`](Self::get) or [`insert`](Self::insert) already
    /// accounted for.
    pub fn peek(&self, key: &GlyphKey) -> Option<(GlyphPlacement, &[u8])> {
        let entry = self.entries.get(key)?;
        let len = entry.placement.width as usize * entry.placement.height as usize;
        let bytes = self.atlas.get(entry.offset..entry.offset + len)?;
        Some((entry.placement, bytes))
    }

    /// Keeps `coverage`, `placement.width × placement.height` bytes, for
    /// `key`. Replaces an earlier entry for the same key.
    pub fn insert(&mut self, key: GlyphKey, placement: GlyphPlacement, coverage: &[u8]) {
        let len = placement.width as usize * placement.height as usize;
        let offset = self.atlas.len();
        self.atlas
            .extend_from_slice(coverage.get(..len).unwrap_or(&[]));
        self.atlas.resize(offset + len, 0);
        self.entries.insert(key, Entry { placement, offset });
    }

    /// Drops every glyph.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.atlas.clear();
    }

    /// How many glyphs are cached.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Lookups that found their glyph, since the cache was made.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Lookups that had to rasterize, since the cache was made.
    pub fn misses(&self) -> u64 {
        self.misses
    }

    /// Coverage bytes held.
    pub fn bytes(&self) -> usize {
        self.atlas.len()
    }

    /// Bytes held, including spare capacity.
    pub fn memory_usage(&self) -> usize {
        self.atlas.capacity()
            + self.entries.capacity()
                * (core::mem::size_of::<GlyphKey>() + core::mem::size_of::<Entry>())
    }
}

/// What every cache has done (Doc 03 §6). Only the glyph cache exists so
/// far; the node and tile counters stay zero until M5 and M6 build them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub node_hits: u64,
    pub node_misses: u64,
    pub tile_hits: u64,
    pub tile_misses: u64,
    pub glyph_hits: u64,
    pub glyph_misses: u64,
    /// Coverage bytes the glyph cache holds.
    pub glyph_coverage_bytes: usize,
    pub evictions: u64,
    pub compactions: u64,
}
