//! Damage tracking, tile cache and glyph cache for 2D-Engine.
//!
//! See [Doc 03](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/03-incrementality.md). Every cache here is disableable and
//! must produce byte-identical output when bypassed (invariant I-6 in
//! [the rules](https://github.com/Open-Tech-Foundation/2D-Engine/blob/main/docs/00-rules.md)).
#![forbid(unsafe_code)]

mod glyph;

pub use glyph::{
    CacheBudgets, CacheStats, Coverage, GlyphCache, GlyphKey, GlyphPlacement, PAGE_SIDE,
    SMALL_PAGE_SIDE,
};

// The README examples run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
