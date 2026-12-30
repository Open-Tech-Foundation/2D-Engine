<div align="center">

# otf-2d-engine-cache

***Bounded caches for 2D-Engine: a glyph atlas within a byte budget***

[crates.io](https://crates.io/crates/otf-2d-engine-cache) | [Docs](https://docs.rs/otf-2d-engine-cache) | [2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine)

</div>

<div align="right">

*An [Open Tech Foundation](https://opentechf.org/) project*

</div>

> Every cache here has a hard byte budget with eviction, and every one can
> be bypassed with byte-identical output. Today that is the glyph cache:
> coverage and colour-glyph bitmaps packed into atlas pages, evicted least
> recently used. The tile and node caches of incremental redraw come later.

## Use it

A backend asks for a glyph, rasterizes it on a miss, and keeps it:

```rust
use otf_2d_engine_cache::{GlyphCache, GlyphKey, GlyphPlacement};

let mut cache = GlyphCache::with_budget(1 << 20);
let key = GlyphKey {
    face: 0,
    glyph: 36,
    matrix: [64, 0, 0, 64],
    subpixel: 0,
    embolden: 0,
    foreground: 0,
    blend_space: 0,
};

cache.begin_frame();
assert!(cache.get(&key).is_none()); // a miss: rasterize it
let placement = GlyphPlacement { left: 0, top: -8, width: 6, height: 8 };
assert!(cache.insert(key, placement, &[255; 6 * 8]));

cache.begin_frame();
assert_eq!(cache.get(&key), Some(placement)); // a hit: no rasterizing
assert!(cache.atlas_bytes() <= 1 << 20);
let stats = cache.stats();
assert_eq!((stats.glyph_hits, stats.glyph_misses), (1, 1));
```

## What is in it

- `GlyphCache`: A8 coverage or RGBA colour glyphs in square atlas pages,
  shelf-packed, evicted least recently used and compacted when fragmented;
  never larger than its budget
- `GlyphKey`, quantised so near-identical draws share a bitmap
- `CacheBudgets` and `CacheStats`: the byte budgets and counters for every
  cache

## Supported processors

- **x86:** x86-64-v3, which includes AVX2: Intel Core from 2013 (Haswell) and
  AMD from 2015 (Excavator, and every Ryzen).
- **ARM:** any 64-bit ARM processor.

Nothing checks for this when a program runs. On x86, build yours with
`-C target-cpu=x86-64-v3`; in a virtual machine, use the host's processor
type, since others can hide AVX2.

## Status

0.x: no stability promise yet; the API may change between minor versions.
2D-Engine's stability policy binds from 1.0. Minimum Rust version: 1.98.1.

## License

Apache-2.0. See [LICENSE](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/LICENSE).
