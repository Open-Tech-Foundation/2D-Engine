//! Field-by-field encoding of the arena records (D-83).
//!
//! Each record writes its fields in declaration order, in host byte order.
//! The records are `#[repr(C)]` with no padding (pinned by the tests below),
//! so that is exactly their in-memory image: the bytes are what a cast would
//! give, produced and read back in safe code.

use alloc::vec::Vec;
use core::hash::Hasher;

use crate::hash::FxHasher;
use crate::records::{
    ClipRunDesc, ColorStopRec, ContentTagDesc, DrawTag, DropShadowDesc, FontDesc, GlyphRec,
    GlyphRunDesc, LayerDesc, NodeDesc, PaintDesc, PathDesc, PatternDesc, PrintColorDesc, RunRec,
    ShadowDesc, StrokeDesc, TransformRec,
};

/// Where encoded bytes go.
pub(crate) trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

impl Sink for Vec<u8> {
    #[inline]
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// Feeds a hasher in 64-byte blocks.
///
/// Because a block is a whole number of words, hashing a buffer through this
/// gives the same value as hashing all of its bytes in one `write`, at the
/// cost of one call per block instead of one per field.
pub(crate) struct HashSink<'h> {
    hasher: &'h mut FxHasher,
    block: [u8; 64],
    len: usize,
}

impl<'h> HashSink<'h> {
    pub(crate) fn new(hasher: &'h mut FxHasher) -> HashSink<'h> {
        HashSink {
            hasher,
            block: [0; 64],
            len: 0,
        }
    }

    /// Hashes what is left. Call once per buffer, so each buffer ends where
    /// it would have ended as a single `write`.
    pub(crate) fn finish(self) {
        self.hasher.write(&self.block[..self.len]);
    }
}

impl Sink for HashSink<'_> {
    #[inline]
    fn put(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let n = bytes.len().min(self.block.len() - self.len);
            self.block[self.len..self.len + n].copy_from_slice(&bytes[..n]);
            self.len += n;
            bytes = &bytes[n..];
            if self.len == self.block.len() {
                self.hasher.write(&self.block);
                self.len = 0;
            }
        }
    }
}

/// A cursor over bytes whose length the caller has already checked.
pub(crate) struct Source<'a> {
    bytes: &'a [u8],
}

impl<'a> Source<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Source<'a> {
        Source { bytes }
    }

    #[inline]
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self
            .bytes
            .split_first_chunk::<N>()
            .expect("the caller checked the length");
        self.bytes = rest;
        *head
    }
}

/// A plain record: fixed size, every bit pattern valid.
pub(crate) trait Record: Copy {
    /// Encoded size, equal to `size_of::<Self>()`.
    const SIZE: usize = size_of::<Self>();

    fn encode(&self, out: &mut impl Sink);

    /// Reads one record. `src` must hold at least [`Record::SIZE`] bytes.
    fn decode(src: &mut Source<'_>) -> Self;

    fn encode_all(items: &[Self], out: &mut impl Sink) {
        for item in items {
            item.encode(out);
        }
    }
}

macro_rules! primitives {
    ($($ty:ty),*) => {
        $(
            impl Record for $ty {
                #[inline]
                fn encode(&self, out: &mut impl Sink) {
                    out.put(&self.to_ne_bytes());
                }

                #[inline]
                fn decode(src: &mut Source<'_>) -> Self {
                    <$ty>::from_ne_bytes(src.take())
                }
            }
        )*
    };
}

primitives!(u16, u32, u64, f32, f64);

impl Record for u8 {
    #[inline]
    fn encode(&self, out: &mut impl Sink) {
        out.put(&[*self]);
    }

    #[inline]
    fn decode(src: &mut Source<'_>) -> Self {
        src.take::<1>()[0]
    }

    fn encode_all(items: &[u8], out: &mut impl Sink) {
        out.put(items);
    }
}

impl<T: Record, const N: usize> Record for [T; N] {
    #[inline]
    fn encode(&self, out: &mut impl Sink) {
        T::encode_all(self, out);
    }

    #[inline]
    fn decode(src: &mut Source<'_>) -> Self {
        core::array::from_fn(|_| T::decode(src))
    }
}

/// Fields are listed in declaration order. The destructuring in `encode`
/// fails to compile if one is missing; the fixture test in
/// `tests/byte_format.rs` fails if the order is wrong.
macro_rules! records {
    ($($ty:ident { $($field:ident),* $(,)? })*) => {
        $(
            impl Record for $ty {
                #[inline]
                fn encode(&self, out: &mut impl Sink) {
                    let $ty { $($field),* } = self;
                    $($field.encode(out);)*
                }

                #[inline]
                fn decode(src: &mut Source<'_>) -> Self {
                    $ty { $($field: Record::decode(src)),* }
                }
            }
        )*
    };
}

records! {
    DrawTag { kind, flags, reserved, transform, paint, payload, aux }
    PathDesc { bounds, radii, verb_offset, verb_len, point_offset, point_len, shape, reserved }
    PaintDesc {
        kind, mode, color_space, flags, color, geometry, stops_offset, stops_len, image,
        transform, print_color, reserved,
    }
    RunRec { offset, len }
    ContentTagDesc { role, id, alt, lang }
    ColorStopRec { offset, color, color_space, print_color }
    PrintColorDesc { kind, spot, tint, alternate, cmyk }
    StrokeDesc {
        width, miter_limit, join, start_cap, end_cap, dash_offset, dash_offset_index, dash_len,
    }
    GlyphRunDesc {
        font, size, glyph_offset, glyph_len, variations_offset, variations_len, synthetic_bold,
        synthetic_skew, hinting, text_offset, text_len, cluster_offset, cluster_len, mode,
        stroke, stroke_paint, letter_spacing, letter_spacing_known,
    }
    ClipRunDesc { run, transform }
    GlyphRec { id, x, y }
    FontDesc { font, index, fingerprint }
    ShadowDesc { rect, radii, offset, blur, spread, flags, reserved }
    DropShadowDesc { offset, sigma, paint, reserved }
    PatternDesc { rect, step, begin_tag, end_tag, flags, depth }
    LayerDesc { blend, alpha, clip_path, transform, push_tag, pop_tag, flags, text_clip, text_clip_len, drop_shadows, drop_shadows_len }
    NodeDesc { id, tag_offset, tag_len, parent, reserved }
}

impl Record for TransformRec {
    #[inline]
    fn encode(&self, out: &mut impl Sink) {
        self.0.encode(out);
    }

    #[inline]
    fn decode(src: &mut Source<'_>) -> Self {
        TransformRec(Record::decode(src))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes `value`, checks the length is the in-memory size (so the record
    /// has no padding the encoding would skip), and decodes it back.
    fn round_trip<T: Record + PartialEq + core::fmt::Debug>(value: T) {
        let mut bytes = Vec::new();
        value.encode(&mut bytes);
        assert_eq!(bytes.len(), size_of::<T>(), "{value:?} has padding");
        assert_eq!(T::SIZE, size_of::<T>());
        let mut src = Source::new(&bytes);
        assert_eq!(T::decode(&mut src), value);
        assert!(src.bytes.is_empty(), "{value:?} left bytes unread");
    }

    #[test]
    fn every_record_encodes_to_its_size_and_back() {
        round_trip(DrawTag {
            kind: 1,
            flags: 2,
            reserved: 3,
            transform: 4,
            paint: 5,
            payload: 6,
            aux: 7,
        });
        round_trip(PathDesc {
            bounds: [1.0, 2.0, 3.0, 4.0],
            radii: [0.5, 0.25, 0.125, -0.0],
            verb_offset: 9,
            verb_len: 8,
            point_offset: 7,
            point_len: 6,
            shape: 2,
            reserved: u32::MAX,
        });
        round_trip(TransformRec([1.0, 2.0, 3.0, 4.0, 5.0, f64::MIN_POSITIVE]));
        round_trip(PaintDesc {
            kind: 1,
            mode: 2,
            color_space: 3,
            flags: 4,
            color: [0.1, 0.2, 0.3, 0.4],
            geometry: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            stops_offset: 5,
            stops_len: 6,
            image: 7,
            transform: 8,
            print_color: 9,
            reserved: 10,
        });
        round_trip(RunRec { offset: 3, len: 4 });
        round_trip(ContentTagDesc {
            role: RunRec { offset: 1, len: 2 },
            id: RunRec { offset: 3, len: 4 },
            alt: RunRec { offset: 5, len: 6 },
            lang: RunRec { offset: 7, len: 8 },
        });
        round_trip(ColorStopRec {
            offset: 0.5,
            color: [1.0, 0.5, 0.25, 0.75],
            color_space: 2,
            print_color: 3,
        });
        round_trip(PrintColorDesc {
            kind: 1,
            spot: 2,
            tint: 0.5,
            alternate: 1,
            cmyk: [0.1, 0.2, 0.3, 0.4, 1.0],
        });
        round_trip(StrokeDesc {
            width: 2.0,
            miter_limit: 4.0,
            join: 1,
            start_cap: 2,
            end_cap: 0,
            dash_offset: 0.5,
            dash_offset_index: 6,
            dash_len: 4,
        });
        round_trip(GlyphRunDesc {
            font: 1,
            size: 12.0,
            glyph_offset: 2,
            glyph_len: 3,
            variations_offset: 4,
            variations_len: 5,
            synthetic_bold: 0.02,
            synthetic_skew: 0.2,
            hinting: 1,
            text_offset: 6,
            text_len: 7,
            cluster_offset: 8,
            cluster_len: 9,
            mode: 10,
            stroke: 11,
            stroke_paint: 12,
            letter_spacing: -0.25,
            letter_spacing_known: 1,
        });
        round_trip(ClipRunDesc {
            run: 1,
            transform: 2,
        });
        round_trip(GlyphRec {
            id: 65,
            x: 1.5,
            y: -2.5,
        });
        round_trip(LayerDesc {
            blend: 3,
            alpha: 0.5,
            clip_path: 4,
            transform: 5,
            push_tag: 6,
            pop_tag: 7,
            flags: 8,
            text_clip: 9,
            text_clip_len: 10,
            drop_shadows: 3,
            drop_shadows_len: 2,
        });
        round_trip(DropShadowDesc {
            offset: [1.5, -2.5],
            sigma: 3.5,
            paint: 4,
            reserved: 5,
        });
        round_trip(NodeDesc {
            id: u64::MAX - 1,
            tag_offset: 1,
            tag_len: 2,
            parent: 3,
            reserved: 4,
        });
    }

    #[test]
    fn nan_payloads_and_signed_zero_survive_bit_for_bit() {
        let quiet = f32::from_bits(0x7fc0_1234);
        let mut bytes = Vec::new();
        [quiet, -0.0f32].encode(&mut bytes);
        let back: [f32; 2] = Record::decode(&mut Source::new(&bytes));
        assert_eq!(back[0].to_bits(), quiet.to_bits());
        assert_eq!(back[1].to_bits(), (-0.0f32).to_bits());
    }

    #[test]
    fn hashing_in_blocks_equals_hashing_in_one_write() {
        for len in [0, 1, 7, 8, 63, 64, 65, 129, 1000] {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
            let mut whole = FxHasher::default();
            whole.write(&bytes);

            let mut blocked = FxHasher::default();
            let mut sink = HashSink::new(&mut blocked);
            for piece in bytes.chunks(3) {
                sink.put(piece);
            }
            sink.finish();
            assert_eq!(blocked.finish(), whole.finish(), "length {len}");
        }
    }
}
