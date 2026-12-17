//! The glyph coverage cache (Doc 03 §5, T4.2–T4.3, D-92, D-93).
//!
//! A glyph is rasterized once, as coverage only (A8: one byte per pixel),
//! and every later draw of it — in any colour, gradient or image paint —
//! reuses those bytes: colour is applied when the coverage is painted, never
//! baked in. The backend does the rasterizing; this module keeps the results
//! within a byte budget and counts what it does.
//!
//! Colour glyphs (T4.4) are the exception: they are painted once into RGBA
//! and kept in a second cache of the same kind, four bytes per pixel, under
//! their own budget.
//!
//! # Atlas
//!
//! Bitmaps live in square pages, packed into shelves: rows of one height
//! class (a multiple of four pixels) filled left to right. Pages are made as
//! needed, never more than the budget holds, so the atlas can never grow past
//! it — an unbounded glyph atlas is the classic renderer leak.
//!
//! # Eviction and compaction
//!
//! When a bitmap does not fit, the least recently used glyphs are evicted —
//! never one drawn in the current frame, which the frame may still be reading.
//! A shelf whose glyphs are all gone is reused; space freed inside a shelf
//! that still holds glyphs is not, so if eviction alone leaves no room the
//! atlas is compacted: every live bitmap is repacked into fresh shelves. When
//! even that leaves no room the caller draws the glyph uncached.

use std::collections::HashMap;

/// The side of a full-size atlas page: 1024² bytes, 1 MiB (Doc 03 §6).
pub const PAGE_SIDE: u32 = 1024;
/// The side of a page under a budget too small for one full-size page.
pub const SMALL_PAGE_SIDE: u32 = 256;

/// What makes two glyph bitmaps identical.
///
/// The matrix and offset are quantised (D-93), so draws that differ by less
/// than a bucket share a bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    /// The backend's identifier for one font at one variation location.
    pub face: u32,
    /// Glyph index within the font.
    pub glyph: u32,
    /// The 2×2 matrix from em units to device pixels, in quarter pixels:
    /// size, scale, rotation and skew.
    pub matrix: [i32; 4],
    /// The glyph origin's horizontal offset within its pixel, in quarters.
    pub subpixel: u8,
    /// Synthetic emboldening, in 1/4096 em: the total widening (T4.5).
    pub embolden: i32,
    /// For a colour glyph, the text colour its foreground entries take, as
    /// packed sRGB8 RGBA (T4.4); zero otherwise.
    pub foreground: u32,
    /// For a colour glyph, the blend space its layers composite in, as
    /// `BlendSpace as u8` (D-100): the same glyph paints differently in
    /// each. Zero otherwise.
    pub blend_space: u8,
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

/// A glyph's bitmap, borrowed: `height` rows of `width` pixels, `stride`
/// bytes apart. A row is `width` bytes of coverage, or `4 × width` bytes of
/// RGBA in a colour cache.
#[derive(Clone, Copy, Debug)]
pub struct Coverage<'a> {
    bytes: &'a [u8],
    stride: usize,
    width: usize,
    height: usize,
}

impl<'a> Coverage<'a> {
    /// Coverage laid out row after row with no gap.
    pub fn packed(bytes: &'a [u8], width: u32, height: u32) -> Coverage<'a> {
        Coverage {
            bytes,
            stride: width as usize,
            width: width as usize,
            height: height as usize,
        }
    }

    /// The bytes from the first pixel on, and the distance between rows.
    pub fn parts(&self) -> (&'a [u8], usize) {
        (self.bytes, self.stride)
    }

    /// Row `row`, or an empty slice past the end.
    pub fn row(&self, row: usize) -> &'a [u8] {
        if row >= self.height {
            return &[];
        }
        let start = row * self.stride;
        self.bytes.get(start..start + self.width).unwrap_or(&[])
    }
}

/// How much the caches may hold (Doc 03 §6). Only the glyph coverage budget
/// is in use so far; the others are for the caches M5 and M6 build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheBudgets {
    pub node_bytes: usize,
    pub tile_bytes: usize,
    pub glyph_coverage_bytes: usize,
    pub glyph_color_bytes: usize,
}

impl Default for CacheBudgets {
    fn default() -> Self {
        CacheBudgets {
            node_bytes: 32 << 20,
            tile_bytes: 64 << 20,
            glyph_coverage_bytes: 16 << 20,
            glyph_color_bytes: 8 << 20,
        }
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
    /// Glyphs too large for the atlas, drawn without it.
    pub glyph_bypassed: u64,
    /// Bytes of atlas pages held: never more than the coverage budget.
    pub glyph_coverage_bytes: usize,
    /// Bytes of coverage the cached glyphs themselves take.
    pub glyph_live_bytes: usize,
    /// Bytes of colour glyph atlas pages held: never more than the colour
    /// budget (T4.4).
    pub glyph_color_bytes: usize,
    pub evictions: u64,
    pub compactions: u64,
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    page: u32,
    shelf: u32,
    x: u32,
    y: u32,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    placement: GlyphPlacement,
    /// `None` for a glyph that covers nothing (a space).
    slot: Option<Slot>,
    last_used: u64,
}

#[derive(Clone, Copy, Debug)]
struct Shelf {
    y: u32,
    height: u32,
    cursor: u32,
    live: u32,
}

#[derive(Debug)]
struct Page {
    data: Vec<u8>,
    shelves: Vec<Shelf>,
    /// The first row no shelf has claimed.
    top: u32,
}

/// Rasterized glyph coverage, kept across frames within a byte budget.
#[derive(Debug)]
pub struct GlyphCache {
    entries: HashMap<GlyphKey, Entry>,
    pages: Vec<Page>,
    side: u32,
    /// Bytes per pixel: 1 for coverage, 4 for colour.
    bpp: u32,
    max_pages: usize,
    frame: u64,
    live_bytes: usize,
    /// Reused by eviction and compaction.
    order: Vec<(u64, GlyphKey)>,
    moving: Vec<u8>,
    /// Where each glyph in `order` sat before a compaction, and each page's
    /// shelves and top: kept so a compaction that cannot place a glyph this
    /// frame uses can be undone.
    saved_slots: Vec<Slot>,
    saved_shelves: Vec<Shelf>,
    saved_pages: Vec<(u32, usize)>,
    hits: u64,
    misses: u64,
    bypassed: u64,
    evictions: u64,
    compactions: u64,
}

impl Default for GlyphCache {
    fn default() -> Self {
        GlyphCache::with_budget(CacheBudgets::default().glyph_coverage_bytes)
    }
}

impl GlyphCache {
    pub fn new() -> GlyphCache {
        GlyphCache::default()
    }

    /// A cache whose pages never take more than `bytes`. Pages are
    /// [`PAGE_SIDE`]² when the budget holds one, [`SMALL_PAGE_SIDE`]²
    /// otherwise; a budget too small for even that caches nothing.
    pub fn with_budget(bytes: usize) -> GlyphCache {
        let full = (PAGE_SIDE * PAGE_SIDE) as usize;
        let side = if bytes >= full {
            PAGE_SIDE
        } else {
            SMALL_PAGE_SIDE
        };
        GlyphCache::with_pages(bytes, side)
    }

    /// A cache of `side`² pages within `bytes`: for tests that need to fill
    /// an atlas quickly.
    pub fn with_pages(bytes: usize, side: u32) -> GlyphCache {
        GlyphCache::with_format(bytes, side, 1)
    }

    /// A colour cache within `bytes`: RGBA, four bytes per pixel, in
    /// [`PAGE_SIDE`]² pages when the budget holds one and
    /// [`SMALL_PAGE_SIDE`]² otherwise.
    pub fn color_with_budget(bytes: usize) -> GlyphCache {
        let full = (PAGE_SIDE * PAGE_SIDE * 4) as usize;
        let side = if bytes >= full {
            PAGE_SIDE
        } else {
            SMALL_PAGE_SIDE
        };
        GlyphCache::with_format(bytes, side, 4)
    }

    /// A cache of `side`² pages of `bpp` bytes per pixel within `bytes`.
    pub fn with_format(bytes: usize, side: u32, bpp: u32) -> GlyphCache {
        let side = side.max(4);
        let bpp = bpp.max(1);
        GlyphCache {
            entries: HashMap::new(),
            pages: Vec::new(),
            side,
            bpp,
            max_pages: bytes / (side as usize * side as usize * bpp as usize),
            frame: 0,
            live_bytes: 0,
            order: Vec::new(),
            moving: Vec::new(),
            saved_slots: Vec::new(),
            saved_shelves: Vec::new(),
            saved_pages: Vec::new(),
            hits: 0,
            misses: 0,
            bypassed: 0,
            evictions: 0,
            compactions: 0,
        }
    }

    /// Starts a frame. Glyphs used from here on are kept until the next
    /// call, whatever the budget.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// The cached placement for `key`, counting a hit and marking it used
    /// this frame, or `None`, counting a miss: the caller then rasterizes it
    /// and calls [`insert`](Self::insert).
    pub fn get(&mut self, key: &GlyphKey) -> Option<GlyphPlacement> {
        match self.entries.get_mut(key) {
            Some(entry) => {
                self.hits += 1;
                entry.last_used = self.frame;
                Some(entry.placement)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// The cached coverage for `key`, without counting a lookup.
    pub fn coverage(&self, key: &GlyphKey) -> Option<(GlyphPlacement, Coverage<'_>)> {
        let entry = self.entries.get(key)?;
        let placement = entry.placement;
        let Some(slot) = entry.slot else {
            return Some((placement, Coverage::packed(&[], 0, 0)));
        };
        let page = self.pages.get(slot.page as usize)?;
        let (side, bpp) = (self.side as usize, self.bpp as usize);
        let start = (slot.y as usize * side + slot.x as usize) * bpp;
        Some((
            placement,
            Coverage {
                bytes: page.data.get(start..)?,
                stride: side * bpp,
                width: placement.width as usize * bpp,
                height: placement.height as usize,
            },
        ))
    }

    /// Keeps `coverage`, `placement.width × placement.height` pixels row
    /// after row, for `key`, evicting and compacting as needed. `false`
    /// when it cannot fit even so — too large for a page, or the atlas full
    /// of glyphs this frame uses — and nothing was kept.
    pub fn insert(&mut self, key: GlyphKey, placement: GlyphPlacement, coverage: &[u8]) -> bool {
        let (width, height) = (placement.width, placement.height);
        if let Some(old) = self.entries.remove(&key) {
            self.release(&old);
        }
        let frame = self.frame;
        let entry = move |slot| Entry {
            placement,
            slot,
            last_used: frame,
        };
        if width == 0 || height == 0 {
            self.entries.insert(key, entry(None));
            return true;
        }
        let bytes = (width * height * self.bpp) as usize;
        if width > self.side || height > self.side || coverage.len() < bytes {
            return false;
        }
        let slot = match self.allocate(width, height) {
            Some(slot) => Some(slot),
            None => {
                self.evict(bytes);
                match self.allocate(width, height) {
                    Some(slot) => Some(slot),
                    None => {
                        self.compact();
                        self.allocate(width, height)
                    }
                }
            }
        };
        let Some(slot) = slot else {
            return false;
        };
        self.write(slot, width, height, coverage);
        self.live_bytes += bytes;
        self.entries.insert(key, entry(Some(slot)));
        true
    }

    /// Counts a glyph drawn without the cache because it is too large.
    pub fn note_bypass(&mut self) {
        self.bypassed += 1;
    }

    /// Drops every glyph of `face`, so the identifier can name another font.
    pub fn remove_face(&mut self, face: u32) {
        let mut removed = Vec::new();
        self.entries.retain(|key, entry| {
            let keep = key.face != face;
            if !keep {
                removed.push(*entry);
            }
            keep
        });
        for entry in removed {
            self.release(&entry);
        }
    }

    /// Drops every glyph, keeping the pages' memory.
    pub fn clear(&mut self) {
        self.entries.clear();
        for page in &mut self.pages {
            page.shelves.clear();
            page.top = 0;
        }
        self.live_bytes = 0;
    }

    /// How many glyphs are cached.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// What the cache has done since it was made.
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            glyph_hits: self.hits,
            glyph_misses: self.misses,
            glyph_bypassed: self.bypassed,
            glyph_coverage_bytes: self.atlas_bytes(),
            glyph_live_bytes: self.live_bytes,
            evictions: self.evictions,
            compactions: self.compactions,
            ..CacheStats::default()
        }
    }

    /// Bytes of pages held.
    pub fn atlas_bytes(&self) -> usize {
        self.pages.len() * self.page_bytes()
    }

    /// Bytes of one page.
    fn page_bytes(&self) -> usize {
        self.side as usize * self.side as usize * self.bpp as usize
    }

    /// Bytes of one entry's bitmap.
    fn entry_bytes(&self, placement: &GlyphPlacement) -> usize {
        (placement.width * placement.height * self.bpp) as usize
    }

    /// Bytes held, including the index and spare capacity.
    pub fn memory_usage(&self) -> usize {
        self.pages
            .iter()
            .map(|p| p.data.capacity() + p.shelves.capacity() * size_of::<Shelf>())
            .sum::<usize>()
            + self.entries.capacity() * (size_of::<GlyphKey>() + size_of::<Entry>())
            + self.order.capacity() * size_of::<(u64, GlyphKey)>()
            + self.moving.capacity()
            + self.saved_slots.capacity() * size_of::<Slot>()
            + self.saved_shelves.capacity() * size_of::<Shelf>()
            + self.saved_pages.capacity() * size_of::<(u32, usize)>()
    }

    /// Room for a `width × height` bitmap, opening a shelf or a page if
    /// need be.
    fn allocate(&mut self, width: u32, height: u32) -> Option<Slot> {
        let class = height.div_ceil(4) * 4;
        let side = self.side;
        // A shelf of this class with room left.
        for (p, page) in self.pages.iter_mut().enumerate() {
            for (s, shelf) in page.shelves.iter_mut().enumerate() {
                if shelf.height == class && shelf.cursor + width <= side {
                    let slot = Slot {
                        page: p as u32,
                        shelf: s as u32,
                        x: shelf.cursor,
                        y: shelf.y,
                    };
                    shelf.cursor += width;
                    shelf.live += 1;
                    return Some(slot);
                }
            }
        }
        // A new shelf in a page with rows to spare, or a new page.
        let page = match self.pages.iter().position(|p| p.top + class <= side) {
            Some(page) => page,
            None if self.pages.len() < self.max_pages && class <= side => {
                let bytes = self.page_bytes();
                self.pages.push(Page {
                    data: vec![0; bytes],
                    shelves: Vec::new(),
                    top: 0,
                });
                self.pages.len() - 1
            }
            None => return None,
        };
        let page_ref = &mut self.pages[page];
        let y = page_ref.top;
        page_ref.top += class;
        page_ref.shelves.push(Shelf {
            y,
            height: class,
            cursor: width,
            live: 1,
        });
        Some(Slot {
            page: page as u32,
            shelf: (page_ref.shelves.len() - 1) as u32,
            x: 0,
            y,
        })
    }

    /// Frees an entry's slot; an emptied shelf starts over.
    fn release(&mut self, entry: &Entry) {
        let Some(slot) = entry.slot else { return };
        self.live_bytes -= self.entry_bytes(&entry.placement);
        if let Some(shelf) = self
            .pages
            .get_mut(slot.page as usize)
            .and_then(|page| page.shelves.get_mut(slot.shelf as usize))
        {
            shelf.live = shelf.live.saturating_sub(1);
            if shelf.live == 0 {
                shelf.cursor = 0;
            }
        }
    }

    fn write(&mut self, slot: Slot, width: u32, height: u32, coverage: &[u8]) {
        let (side, bpp) = (self.side as usize, self.bpp as usize);
        let len = width as usize * bpp;
        let page = &mut self.pages[slot.page as usize];
        for row in 0..height as usize {
            let to = ((slot.y as usize + row) * side + slot.x as usize) * bpp;
            let from = row * len;
            page.data[to..to + len].copy_from_slice(&coverage[from..from + len]);
        }
    }

    /// Evicts least recently used glyphs not drawn this frame, until about
    /// an eighth of the budget — and at least `need` bytes — is free.
    fn evict(&mut self, need: usize) {
        let frame = self.frame;
        self.order.clear();
        self.order.extend(
            self.entries
                .iter()
                .filter(|(_, e)| e.last_used < frame && e.slot.is_some())
                .map(|(k, e)| (e.last_used, *k)),
        );
        self.order.sort_unstable_by_key(|(used, _)| *used);
        let target = need.max(self.max_pages * self.page_bytes() / 8);
        let mut freed = 0;
        let mut order = core::mem::take(&mut self.order);
        for (_, key) in &order {
            if freed >= target {
                break;
            }
            if let Some(entry) = self.entries.remove(key) {
                freed += self.entry_bytes(&entry.placement);
                self.release(&entry);
                self.evictions += 1;
            }
        }
        order.clear();
        self.order = order;
    }

    /// Repacks every live bitmap into fresh shelves, so the space eviction
    /// freed inside shelves becomes usable again.
    ///
    /// Glyphs this frame uses go first, then the rest, each group tallest
    /// first and then by key: a total order, so the packing never depends
    /// on the hash map's. A glyph from an earlier frame that no longer fits
    /// is dropped. One this frame uses is never dropped — the renderer
    /// holds its key until the frame ends — so if one does not fit, the
    /// compaction is undone and the atlas left as it was.
    fn compact(&mut self) {
        self.compactions += 1;
        let (side, bpp) = (self.side as usize, self.bpp as usize);
        let frame = self.frame;
        const THIS_FRAME: u64 = 1 << 32;
        // Copy every live bitmap out, packed, in a stable order.
        self.order.clear();
        self.order.extend(
            self.entries
                .iter()
                .filter(|(_, e)| e.slot.is_some())
                .map(|(k, e)| {
                    let now = if e.last_used == frame { THIS_FRAME } else { 0 };
                    (now | u64::from(e.placement.height), *k)
                }),
        );
        self.order.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| key_order(&a.1).cmp(&key_order(&b.1)))
        });
        self.moving.clear();
        self.saved_slots.clear();
        for (_, key) in &self.order {
            let entry = &self.entries[key];
            let Some(slot) = entry.slot else { continue };
            self.saved_slots.push(slot);
            let page = &self.pages[slot.page as usize];
            let len = entry.placement.width as usize * bpp;
            for row in 0..entry.placement.height as usize {
                let at = ((slot.y as usize + row) * side + slot.x as usize) * bpp;
                self.moving.extend_from_slice(&page.data[at..at + len]);
            }
        }
        self.saved_shelves.clear();
        self.saved_pages.clear();
        for page in &mut self.pages {
            self.saved_pages.push((page.top, page.shelves.len()));
            self.saved_shelves.extend_from_slice(&page.shelves);
            page.shelves.clear();
            page.top = 0;
        }
        // Lay them back down.
        let order = core::mem::take(&mut self.order);
        let moving = core::mem::take(&mut self.moving);
        let mut offset = 0;
        let mut undo = false;
        for (rank, key) in &order {
            let placement = self.entries[key].placement;
            let len = self.entry_bytes(&placement);
            match self.allocate(placement.width, placement.height) {
                Some(slot) => {
                    self.write(slot, placement.width, placement.height, &moving[offset..]);
                    if let Some(entry) = self.entries.get_mut(key) {
                        entry.slot = Some(slot);
                    }
                }
                // Glyphs this frame uses come first, so none has been
                // dropped yet: putting everything back is exact.
                None if rank & THIS_FRAME != 0 => {
                    undo = true;
                    break;
                }
                None => {
                    self.entries.remove(key);
                    self.live_bytes -= len;
                    self.evictions += 1;
                }
            }
            offset += len;
        }
        if undo {
            let mut shelves = self.saved_shelves.iter();
            for (page, &(top, count)) in self.pages.iter_mut().zip(&self.saved_pages) {
                page.top = top;
                page.shelves.clear();
                page.shelves.extend(shelves.by_ref().take(count));
            }
            let saved = core::mem::take(&mut self.saved_slots);
            let mut offset = 0;
            for ((_, key), &slot) in order.iter().zip(&saved) {
                let placement = self.entries[key].placement;
                self.write(slot, placement.width, placement.height, &moving[offset..]);
                if let Some(entry) = self.entries.get_mut(key) {
                    entry.slot = Some(slot);
                }
                offset += self.entry_bytes(&placement);
            }
            self.saved_slots = saved;
        }
        self.order = order;
        self.moving = moving;
    }
}

/// Every field of a key, for a total order.
fn key_order(key: &GlyphKey) -> (u32, u32, [i32; 4], u8, i32, u32) {
    (
        key.face,
        key.glyph,
        key.matrix,
        key.subpixel,
        key.embolden,
        key.foreground,
    )
}
