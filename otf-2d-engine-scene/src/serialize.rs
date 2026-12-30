//! Byte serialisation for [`Scene`].
//!
//! The scene is already a set of flat buffers of plain records with `u32`
//! handles instead of pointers (I-2), so serialising it is a header plus each
//! buffer's records written field by field in their in-memory order — no
//! traversal, no pointer fixups, no intermediate representation.
//!
//! # This is a cache format, not an interchange format
//!
//! The payload is raw record bytes in host layout and host byte order. That is
//! the point: it makes `to_bytes`/`from_bytes` cheap enough to sit in front of
//! a disk cache. It also means the bytes are only valid for the machine and
//! the build that produced them, and that an older version's are never
//! migrated: whoever kept them encodes the scene again. So the header carries three guards — an
//! endianness sentinel, a record-layout fingerprint, and a format version —
//! and [`Scene::from_bytes`] refuses anything that does not match.
//!
//! Decoding is total: every input either produces a `Scene` whose handles are
//! all in range, or an error. It never produces a scene that indexes out of
//! bounds downstream.

use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use crate::codec::{Record, Source};
use crate::handles::NO_REF;
use crate::records::ClipRunDesc;
use crate::records::{
    ALTERNATE_CMYK, ALTERNATE_RGB, ColorStopRec, ContentTagDesc, DrawKind, DrawTag, DropShadowDesc,
    FontDesc, GlyphRec, GlyphRunDesc, LAYER_ISOLATED, LAYER_KNOCKOUT, LAYER_MASK_ALPHA,
    LAYER_MASK_LUMINOSITY, LAYER_MASKED, LayerDesc, NodeDesc, PATTERN_UNCOLORED, PRINT_CMYK,
    PRINT_SPOT, PaintDesc, PaintKind, PathDesc, PatternDesc, PrintColorDesc, RunRec, ShadowDesc,
    ShapeKind, StrokeDesc, TransformRec,
};
use crate::scene::Scene;
use crate::unit::SceneUnit;

/// `b"OTF2DSCN"`.
const MAGIC: [u8; 8] = *b"OTF2DSCN";

/// Bumped whenever the header or the buffer order changes. A record *layout*
/// change is caught by [`layout_id`] instead, which needs no discipline to
/// maintain.
const VERSION: u32 = 10;

/// Written in host byte order. A reader on the other endianness sees the
/// byte-reversed value and rejects the input rather than reading garbage.
const ENDIAN_SENTINEL: u32 = 0x0102_0304;

/// Number of buffers, and so the number of counts in the header.
const BUFFER_COUNT: usize = 27;

/// `magic 8 | version 4 | endian 4 | layout 4 | unit 1 | blend space 1 | pad 2 | counts 8*N`.
const HEADER_LEN: usize = 24 + BUFFER_COUNT * 8;

/// Every buffer starts on an eight-byte boundary so that a future zero-copy
/// reader can cast in place; `f64` and `u64` records need it.
const ALIGN: usize = 8;

/// A fingerprint of every record's size.
///
/// Adding a field to a record changes this, so stale bytes are rejected even
/// if someone forgets to bump [`VERSION`]. FNV-1a over the sizes, chosen
/// because it is four lines and needs no state.
fn layout_id() -> u32 {
    let sizes = [
        size_of::<DrawTag>(),
        size_of::<PathDesc>(),
        size_of::<TransformRec>(),
        size_of::<PaintDesc>(),
        size_of::<ColorStopRec>(),
        size_of::<StrokeDesc>(),
        size_of::<GlyphRunDesc>(),
        size_of::<GlyphRec>(),
        size_of::<LayerDesc>(),
        size_of::<NodeDesc>(),
        size_of::<RunRec>(),
        size_of::<PrintColorDesc>(),
        size_of::<ContentTagDesc>(),
        size_of::<FontDesc>(),
        size_of::<ShadowDesc>(),
        size_of::<DropShadowDesc>(),
        size_of::<PatternDesc>(),
        size_of::<ClipRunDesc>(),
    ];
    let mut hash: u32 = 0x811c_9dc5;
    for size in sizes {
        hash ^= size as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Why a byte slice is not a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SceneDecodeError {
    /// The input does not start with `OTF2DSCN`.
    BadMagic,
    /// The input ended before a declared buffer did.
    Truncated {
        /// Bytes the header said were there.
        needed: usize,
        /// Bytes actually supplied.
        found: usize,
    },
    /// Written by a different version of this format.
    UnsupportedVersion {
        /// The version in the header.
        found: u32,
        /// The version this build writes.
        expected: u32,
    },
    /// Written on a machine with the opposite byte order.
    ForeignEndian,
    /// Written by a build whose record layout differs.
    LayoutMismatch {
        /// The fingerprint in the header.
        found: u32,
        /// This build's fingerprint.
        expected: u32,
    },
    /// The unit byte is not a [`SceneUnit`] discriminant.
    UnknownUnit(u8),
    /// The blend-space byte is not a
    /// [`BlendSpace`](otf_2d_engine_color::BlendSpace) discriminant (D-100).
    UnknownBlendSpace(u8),
    /// A declared element count does not fit in this machine's address space.
    CountOverflow,
    /// A record holds a discriminant that no enum variant claims.
    UnknownDiscriminant {
        /// Which buffer the record is in.
        buffer: &'static str,
        /// The record's index.
        index: usize,
    },
    /// A value the encoder would have refused: a CMYK component or spot tint
    /// outside `0..=1`, or a spot name that is not UTF-8.
    InvalidValue {
        /// Which buffer the record is in.
        buffer: &'static str,
        /// The record's index.
        index: usize,
    },
    /// A handle points outside the buffer it indexes.
    DanglingReference {
        /// Which buffer the offending record is in.
        buffer: &'static str,
        /// The record's index.
        index: usize,
    },
}

impl fmt::Display for SceneDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => write!(f, "not a 2D-Engine scene: bad magic"),
            Self::Truncated { needed, found } => {
                write!(f, "scene is truncated: needs {needed} bytes, got {found}")
            }
            Self::UnsupportedVersion { found, expected } => {
                write!(
                    f,
                    "scene format version {found}, this build writes {expected}"
                )
            }
            Self::ForeignEndian => write!(f, "scene was written with the opposite byte order"),
            Self::LayoutMismatch { found, expected } => {
                write!(
                    f,
                    "scene record layout {found:#010x} != this build's {expected:#010x}"
                )
            }
            Self::UnknownUnit(v) => write!(f, "unknown scene unit {v}"),
            Self::UnknownBlendSpace(v) => write!(f, "unknown blend space {v}"),
            Self::CountOverflow => write!(f, "scene declares more elements than can be addressed"),
            Self::UnknownDiscriminant { buffer, index } => {
                write!(f, "unknown discriminant in {buffer}[{index}]")
            }
            Self::InvalidValue { buffer, index } => {
                write!(f, "value out of range in {buffer}[{index}]")
            }
            Self::DanglingReference { buffer, index } => {
                write!(f, "handle out of range in {buffer}[{index}]")
            }
        }
    }
}

impl core::error::Error for SceneDecodeError {}

// ---------------------------------------------------------------- writing

/// Rounds `n` up to the next multiple of [`ALIGN`].
#[inline]
const fn aligned(n: usize) -> usize {
    n.next_multiple_of(ALIGN)
}

/// Appends `data` and pads to the next eight-byte boundary *relative to
/// `start`*, not to `out`. Padding relative to the buffer would make the bytes
/// depend on what was already in `out`, and the decoder measures from the
/// start of the message.
fn push_buffer<T: Record>(out: &mut Vec<u8>, start: usize, data: &[T]) {
    T::encode_all(data, out);
    out.resize(start + aligned(out.len() - start), 0);
}

impl Scene {
    /// Serialises the arena to bytes.
    ///
    /// Round-tripping preserves [`Scene::content_hash`] exactly: the hash is
    /// taken over the same buffers this writes, in the same order.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.memory_usage().total() + 128);
        self.write_to(&mut out);
        out
    }

    /// Appends the serialised arena to `out`.
    ///
    /// Use this instead of [`Scene::to_bytes`] when writing many scenes into
    /// one reused buffer: it allocates nothing once `out` has the capacity.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_ne_bytes());
        out.extend_from_slice(&ENDIAN_SENTINEL.to_ne_bytes());
        out.extend_from_slice(&layout_id().to_ne_bytes());
        out.push(self.unit.to_u8());
        out.push(self.blend_space as u8);
        out.extend_from_slice(&[0u8; 2]);

        let counts: [u64; BUFFER_COUNT] = [
            self.tags.len() as u64,
            self.path_data.len() as u64,
            self.path_verbs.len() as u64,
            self.paths.len() as u64,
            self.transforms.len() as u64,
            self.paints.len() as u64,
            self.stops.len() as u64,
            self.stop_runs.len() as u64,
            self.strokes.len() as u64,
            self.dash_data.len() as u64,
            self.glyph_runs.len() as u64,
            self.glyphs.len() as u64,
            self.variations.len() as u64,
            self.variation_runs.len() as u64,
            self.layers.len() as u64,
            self.node_hashes.len() as u64,
            self.node_descs.len() as u64,
            self.text.len() as u64,
            self.clusters.len() as u64,
            self.print_colors.len() as u64,
            self.spots.len() as u64,
            self.content_tags.len() as u64,
            self.fonts.len() as u64,
            self.shadows.len() as u64,
            self.patterns.len() as u64,
            self.clip_runs.len() as u64,
            self.drop_shadows.len() as u64,
        ];
        for count in counts {
            out.extend_from_slice(&count.to_ne_bytes());
        }
        debug_assert_eq!(out.len() - start, HEADER_LEN);

        push_buffer(out, start, &self.tags);
        push_buffer(out, start, &self.path_data);
        push_buffer(out, start, &self.path_verbs);
        push_buffer(out, start, &self.paths);
        push_buffer(out, start, &self.transforms);
        push_buffer(out, start, &self.paints);
        push_buffer(out, start, &self.stops);
        push_buffer(out, start, &self.stop_runs);
        push_buffer(out, start, &self.strokes);
        push_buffer(out, start, &self.dash_data);
        push_buffer(out, start, &self.glyph_runs);
        push_buffer(out, start, &self.glyphs);
        push_buffer(out, start, &self.variations);
        push_buffer(out, start, &self.variation_runs);
        push_buffer(out, start, &self.layers);
        push_buffer(out, start, &self.node_hashes);
        push_buffer(out, start, &self.node_descs);
        push_buffer(out, start, &self.text);
        push_buffer(out, start, &self.clusters);
        push_buffer(out, start, &self.print_colors);
        push_buffer(out, start, &self.spots);
        push_buffer(out, start, &self.content_tags);
        push_buffer(out, start, &self.fonts);
        push_buffer(out, start, &self.shadows);
        push_buffer(out, start, &self.patterns);
        push_buffer(out, start, &self.clip_runs);
        push_buffer(out, start, &self.drop_shadows);
    }
}

// ---------------------------------------------------------------- reading

/// A bounds-checked cursor over the payload.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], SceneDecodeError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(SceneDecodeError::CountOverflow)?;
        let padded = aligned(end);
        if padded > self.bytes.len() {
            return Err(SceneDecodeError::Truncated {
                needed: padded,
                found: self.bytes.len(),
            });
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = padded;
        Ok(slice)
    }

    /// Reads `count` records.
    ///
    /// Field by field, so the alignment of the caller's slice never matters.
    fn buffer<T: Record>(&mut self, count: usize) -> Result<Vec<T>, SceneDecodeError> {
        let len = count
            .checked_mul(T::SIZE)
            .ok_or(SceneDecodeError::CountOverflow)?;
        let mut src = Source::new(self.take(len)?);
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(T::decode(&mut src));
        }
        Ok(out)
    }
}

/// True when `offset .. offset + len` fits inside `total` elements.
#[inline]
fn spans(offset: u32, len: u32, total: usize) -> bool {
    (offset as usize)
        .checked_add(len as usize)
        .is_some_and(|end| end <= total)
}

/// True when a handle is either absent or in range.
#[inline]
fn optional(handle: u32, total: usize) -> bool {
    handle == NO_REF || (handle as usize) < total
}

impl Scene {
    /// Reconstructs a scene from [`Scene::to_bytes`] output.
    ///
    /// Rejects bytes from a different format version, byte order or record
    /// layout, and validates every handle, so a decoded scene is as safe to
    /// hand to stage 2 as an encoded one.
    pub fn from_bytes(bytes: &[u8]) -> Result<Scene, SceneDecodeError> {
        if bytes.len() < HEADER_LEN {
            if bytes.len() < MAGIC.len() || bytes[..MAGIC.len()] != MAGIC {
                return Err(SceneDecodeError::BadMagic);
            }
            return Err(SceneDecodeError::Truncated {
                needed: HEADER_LEN,
                found: bytes.len(),
            });
        }
        if bytes[..8] != MAGIC {
            return Err(SceneDecodeError::BadMagic);
        }
        let word = |at: usize| {
            u32::from_ne_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };

        let version = word(8);
        if version != VERSION {
            return Err(SceneDecodeError::UnsupportedVersion {
                found: version,
                expected: VERSION,
            });
        }
        if word(12) != ENDIAN_SENTINEL {
            return Err(SceneDecodeError::ForeignEndian);
        }
        let layout = word(16);
        if layout != layout_id() {
            return Err(SceneDecodeError::LayoutMismatch {
                found: layout,
                expected: layout_id(),
            });
        }
        let unit = SceneUnit::from_u8(bytes[20]).ok_or(SceneDecodeError::UnknownUnit(bytes[20]))?;
        let blend_space = otf_2d_engine_color::BlendSpace::from_u8(bytes[21])
            .ok_or(SceneDecodeError::UnknownBlendSpace(bytes[21]))?;

        let mut counts = [0usize; BUFFER_COUNT];
        for (i, count) in counts.iter_mut().enumerate() {
            let at = 24 + i * 8;
            let raw = u64::from_ne_bytes(bytes[at..at + 8].try_into().expect("eight bytes"));
            *count = usize::try_from(raw).map_err(|_| SceneDecodeError::CountOverflow)?;
        }

        let mut reader = Reader {
            bytes,
            pos: HEADER_LEN,
        };
        let scene = Scene {
            tags: reader.buffer(counts[0])?,
            path_data: reader.buffer(counts[1])?,
            path_verbs: reader.buffer(counts[2])?,
            paths: reader.buffer(counts[3])?,
            transforms: reader.buffer(counts[4])?,
            paints: reader.buffer(counts[5])?,
            stops: reader.buffer(counts[6])?,
            stop_runs: reader.buffer(counts[7])?,
            strokes: reader.buffer(counts[8])?,
            dash_data: reader.buffer(counts[9])?,
            glyph_runs: reader.buffer(counts[10])?,
            glyphs: reader.buffer(counts[11])?,
            variations: reader.buffer(counts[12])?,
            variation_runs: reader.buffer(counts[13])?,
            layers: reader.buffer(counts[14])?,
            node_hashes: reader.buffer(counts[15])?,
            node_descs: reader.buffer(counts[16])?,
            text: reader.buffer(counts[17])?,
            clusters: reader.buffer(counts[18])?,
            print_colors: reader.buffer(counts[19])?,
            spots: reader.buffer(counts[20])?,
            content_tags: reader.buffer(counts[21])?,
            fonts: reader.buffer(counts[22])?,
            shadows: reader.buffer(counts[23])?,
            patterns: reader.buffer(counts[24])?,
            clip_runs: reader.buffer(counts[25])?,
            drop_shadows: reader.buffer(counts[26])?,
            unit,
            blend_space,
        };
        scene.validate()?;
        Ok(scene)
    }

    /// What the builder promises of patterns (D-105): each a valid tiling
    /// whose content is one range of tags, the ranges nested, and painted
    /// only with patterns shallower than itself, so none reaches itself.
    fn validate_patterns(&self) -> Result<(), SceneDecodeError> {
        let invalid = |buffer, index| Err(SceneDecodeError::InvalidValue { buffer, index });
        for (i, desc) in self.patterns.iter().enumerate() {
            if desc.flags & !PATTERN_UNCOLORED != 0 {
                return Err(SceneDecodeError::UnknownDiscriminant {
                    buffer: "patterns",
                    index: i,
                });
            }
            let valid = self
                .pattern(crate::handles::PatternRef::new(i as u32))
                .is_some_and(|tiling| tiling.is_valid());
            if !valid || !(1..=crate::builder::MAX_PATTERN_DEPTH).contains(&desc.depth) {
                return invalid("patterns", i);
            }
        }
        for (i, paint) in self.paints.iter().enumerate() {
            if paint.kind == PaintKind::Pattern.to_u32()
                && (paint.image as usize) >= self.patterns.len()
            {
                return Err(SceneDecodeError::DanglingReference {
                    buffer: "paints",
                    index: i,
                });
            }
        }

        let mut open = [NO_REF; crate::builder::MAX_PATTERN_DEPTH as usize];
        let mut depth = 0;
        let mut seen = 0;
        for (i, tag) in self.tags.iter().enumerate() {
            let desc = |index: u32| self.patterns.get(index as usize);
            match DrawKind::from_u8(tag.kind) {
                Some(DrawKind::BeginPattern) => {
                    let begins_here =
                        desc(tag.payload).is_some_and(|desc| desc.begin_tag as usize == i);
                    if depth == open.len() || !begins_here {
                        return invalid("tags", i);
                    }
                    open[depth] = tag.payload;
                    depth += 1;
                }
                Some(DrawKind::EndPattern) => {
                    let ends_here =
                        desc(tag.payload).is_some_and(|desc| desc.end_tag as usize == i);
                    if depth == 0 || open[depth - 1] != tag.payload || !ends_here {
                        return invalid("tags", i);
                    }
                    depth -= 1;
                    seen += 1;
                }
                // A pattern stands in many places, so holds no tags.
                Some(DrawKind::BeginTag | DrawKind::EndTag) if depth > 0 => {
                    return invalid("tags", i);
                }
                _ => {
                    // A stroked glyph run is painted twice (D-106).
                    let stroke = (tag.kind == DrawKind::Glyphs.to_u8())
                        .then(|| self.glyph_runs.get(tag.payload as usize))
                        .flatten()
                        .map_or(NO_REF, |run| run.stroke_paint);
                    let inside = depth.checked_sub(1).and_then(|top| desc(open[top]));
                    let stencil = (0..depth).any(|level| {
                        desc(open[level]).is_some_and(|desc| desc.flags & PATTERN_UNCOLORED != 0)
                    });
                    for paint in [tag.paint, stroke] {
                        let Some(paint) = self.paints.get(paint as usize) else {
                            continue;
                        };
                        let used = (paint.kind == PaintKind::Pattern.to_u32())
                            .then(|| desc(paint.image))
                            .flatten();
                        if stencil && paint.kind != PaintKind::Solid.to_u32() {
                            return invalid("tags", i);
                        }
                        if let (Some(inside), Some(used)) = (inside, used)
                            && used.depth >= inside.depth
                        {
                            return invalid("tags", i);
                        }
                    }
                }
            }
        }
        if depth != 0 || seen != self.patterns.len() {
            return invalid("patterns", seen.min(self.patterns.len().saturating_sub(1)));
        }
        Ok(())
    }

    /// What the builder promises of masks (D-109): each directly inside a
    /// layer that says it has one, last in it, and holding no content tag.
    fn validate_masks(&self) -> Result<(), SceneDecodeError> {
        const MASKS: u32 = LAYER_MASK_ALPHA | LAYER_MASK_LUMINOSITY;
        if self
            .layers
            .iter()
            .all(|l| l.flags & (MASKS | LAYER_MASKED) == 0)
        {
            return Ok(());
        }
        /// An open layer, or a pattern or tag, which a mask does not cross.
        struct Open {
            flags: u32,
            /// Its mask has closed.
            done: bool,
            in_mask: bool,
        }
        let mut open: Vec<Open> = Vec::new();
        for (i, tag) in self.tags.iter().enumerate() {
            let invalid = Err(SceneDecodeError::InvalidValue {
                buffer: "tags",
                index: i,
            });
            let kind = DrawKind::from_u8(tag.kind);
            let around = open.last();
            if around.is_some_and(|open| open.done) && kind != Some(DrawKind::PopLayer) {
                return invalid;
            }
            let in_mask = around.is_some_and(|open| open.in_mask);
            match kind {
                Some(DrawKind::PushLayer) => {
                    let flags = self
                        .layers
                        .get(tag.payload as usize)
                        .map_or(0, |layer| layer.flags);
                    let mask = flags & MASKS != 0;
                    if mask && around.is_none_or(|open| open.flags & LAYER_MASKED == 0) {
                        return invalid;
                    }
                    open.push(Open {
                        flags,
                        done: false,
                        in_mask: in_mask || mask,
                    });
                }
                Some(DrawKind::BeginTag) if in_mask => return invalid,
                Some(DrawKind::BeginPattern | DrawKind::BeginTag) => open.push(Open {
                    flags: 0,
                    done: false,
                    in_mask,
                }),
                Some(DrawKind::PopLayer | DrawKind::EndPattern | DrawKind::EndTag) => {
                    let Some(closed) = open.pop() else {
                        continue;
                    };
                    if closed.flags & LAYER_MASKED != 0 && !closed.done {
                        return invalid;
                    }
                    if closed.flags & MASKS != 0
                        && let Some(masked) = open.last_mut()
                    {
                        masked.done = true;
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = open.iter().position(|open| open.flags & LAYER_MASKED != 0) {
            return Err(SceneDecodeError::InvalidValue {
                buffer: "layers",
                index: i,
            });
        }
        Ok(())
    }

    /// Checks that every handle in the arena is in range.
    ///
    /// The encoder cannot produce a scene that fails this. Decoding untrusted
    /// bytes can, which is the whole reason it exists.
    pub(crate) fn validate(&self) -> Result<(), SceneDecodeError> {
        let dangling = |buffer, index| Err(SceneDecodeError::DanglingReference { buffer, index });
        let unknown = |buffer, index| Err(SceneDecodeError::UnknownDiscriminant { buffer, index });
        let invalid = |buffer, index| Err(SceneDecodeError::InvalidValue { buffer, index });

        for (i, run) in self.spots.iter().enumerate() {
            if !spans(run.offset, run.len, self.text.len()) {
                return dangling("spots", i);
            }
            let start = run.offset as usize;
            let name = &self.text[start..start + run.len as usize];
            if name.is_empty() || core::str::from_utf8(name).is_err() {
                return invalid("spots", i);
            }
        }

        for (i, tag) in self.content_tags.iter().enumerate() {
            let mut named = false;
            for (field, run) in [tag.role, tag.id, tag.alt, tag.lang]
                .into_iter()
                .enumerate()
            {
                if run.offset == NO_REF {
                    continue;
                }
                if !spans(run.offset, run.len, self.text.len()) {
                    return dangling("content_tags", i);
                }
                let start = run.offset as usize;
                if core::str::from_utf8(&self.text[start..start + run.len as usize]).is_err() {
                    return invalid("content_tags", i);
                }
                // Role or ID, non-empty: what `push_tag` demands.
                named |= field < 2 && run.len > 0;
            }
            if !named {
                return invalid("content_tags", i);
            }
        }

        for (i, print) in self.print_colors.iter().enumerate() {
            let in_range = |v: f32| (0.0..=1.0).contains(&v);
            match print.kind {
                PRINT_CMYK => {}
                PRINT_SPOT => {
                    if (print.spot as usize) >= self.spots.len() {
                        return dangling("print_colors", i);
                    }
                    if print.alternate != ALTERNATE_RGB && print.alternate != ALTERNATE_CMYK {
                        return unknown("print_colors", i);
                    }
                    if !in_range(print.tint) {
                        return invalid("print_colors", i);
                    }
                }
                _ => return unknown("print_colors", i),
            }
            let carries_cmyk = print.kind == PRINT_CMYK || print.alternate == ALTERNATE_CMYK;
            if carries_cmyk && !print.cmyk.iter().all(|&v| in_range(v)) {
                return invalid("print_colors", i);
            }
        }
        for (i, stop) in self.stops.iter().enumerate() {
            if !optional(stop.print_color, self.print_colors.len()) {
                return dangling("stops", i);
            }
        }

        for (i, path) in self.paths.iter().enumerate() {
            if !spans(path.verb_offset, path.verb_len, self.path_verbs.len())
                || !spans(path.point_offset, path.point_len, self.path_data.len())
                || path.point_len % 2 != 0
            {
                return dangling("paths", i);
            }
            if ShapeKind::from_u32(path.shape).is_none() {
                return unknown("paths", i);
            }
        }

        for (i, paint) in self.paints.iter().enumerate() {
            if PaintKind::from_u32(paint.kind).is_none() {
                return unknown("paints", i);
            }
            if !spans(paint.stops_offset, paint.stops_len, self.stops.len())
                || !optional(paint.transform, self.transforms.len())
                || !optional(paint.print_color, self.print_colors.len())
            {
                return dangling("paints", i);
            }
        }

        for (i, run) in self.stop_runs.iter().enumerate() {
            if !spans(run.offset, run.len, self.stops.len()) {
                return dangling("stop_runs", i);
            }
        }

        for (i, run) in self.variation_runs.iter().enumerate() {
            if !spans(run.offset, run.len, self.variations.len()) {
                return dangling("variation_runs", i);
            }
        }

        for (i, stroke) in self.strokes.iter().enumerate() {
            if !spans(
                stroke.dash_offset_index,
                stroke.dash_len,
                self.dash_data.len(),
            ) {
                return dangling("strokes", i);
            }
        }

        // One record per handle, in handle order, so a lookup can search.
        for (i, pair) in self.fonts.windows(2).enumerate() {
            if pair[0].font >= pair[1].font {
                return invalid("fonts", i + 1);
            }
        }
        if let Some(i) = self.fonts.iter().position(|desc| desc.font == NO_REF) {
            return invalid("fonts", i);
        }

        // A shadow the builder would have refused (D-99).
        for i in 0..self.shadows.len() {
            let valid = self
                .shadow(crate::handles::ShadowRef::new(i as u32))
                .is_some_and(|shadow| shadow.is_valid());
            if !valid {
                return invalid("shadows", i);
            }
        }

        for (i, shadow) in self.drop_shadows.iter().enumerate() {
            let solid = self
                .paints
                .get(shadow.paint as usize)
                .is_some_and(|paint| paint.kind == PaintKind::Solid.to_u32());
            let numbers = [shadow.offset[0], shadow.offset[1], shadow.sigma];
            if !solid || !numbers.iter().all(|v| v.is_finite()) || shadow.sigma < 0.0 {
                return invalid("drop_shadows", i);
            }
        }

        for (i, run) in self.glyph_runs.iter().enumerate() {
            // Every run names a font the producer identified (D-97).
            if self
                .fonts
                .binary_search_by_key(&run.font, |desc| desc.font)
                .is_err()
            {
                return dangling("glyph_runs", i);
            }
            if !spans(run.glyph_offset, run.glyph_len, self.glyphs.len())
                || !spans(
                    run.variations_offset,
                    run.variations_len,
                    self.variations.len(),
                )
            {
                return dangling("glyph_runs", i);
            }
            // A letter spacing exactly when it is known (D-121).
            let spacing = run.letter_spacing;
            match run.letter_spacing_known {
                0 if spacing == 0.0 => {}
                1 if spacing.is_finite() => {}
                0 | 1 => return invalid("glyph_runs", i),
                _ => return unknown("glyph_runs", i),
            }
            // A mode, and a stroke exactly when it strokes (D-106).
            let Some(mode) = crate::style::TextRenderMode::from_u32(run.mode) else {
                return unknown("glyph_runs", i);
            };
            let stroked = [
                (run.stroke, self.strokes.len()),
                (run.stroke_paint, self.paints.len()),
            ];
            for (handle, total) in stroked {
                if mode.strokes() == (handle == NO_REF) {
                    return invalid("glyph_runs", i);
                }
                if !optional(handle, total) {
                    return dangling("glyph_runs", i);
                }
            }
            if run.text_offset != NO_REF {
                if !spans(run.text_offset, run.text_len, self.text.len())
                    || !spans(run.cluster_offset, run.cluster_len, self.clusters.len())
                {
                    return dangling("glyph_runs", i);
                }
                let start = run.text_offset as usize;
                let bytes = &self.text[start..start + run.text_len as usize];
                let Ok(text) = core::str::from_utf8(bytes) else {
                    return unknown("glyph_runs", i);
                };
                let start = run.cluster_offset as usize;
                let clusters = &self.clusters[start..start + run.cluster_len as usize];
                if !crate::builder::source_text_is_valid(text, clusters, run.glyph_len as usize) {
                    return dangling("glyph_runs", i);
                }
            }
        }

        for (i, clip) in self.clip_runs.iter().enumerate() {
            let Some(run) = self.glyph_runs.get(clip.run as usize) else {
                return dangling("clip_runs", i);
            };
            if !optional(clip.transform, self.transforms.len()) {
                return dangling("clip_runs", i);
            }
            if !crate::style::TextRenderMode::from_u32(run.mode).is_some_and(|mode| mode.clips()) {
                return invalid("clip_runs", i);
            }
        }

        for (i, layer) in self.layers.iter().enumerate() {
            let shadows = layer.drop_shadows_len;
            if !spans(layer.drop_shadows, shadows, self.drop_shadows.len()) {
                return dangling("layers", i);
            }
            if shadows > 0 && layer.flags & LAYER_ISOLATED == 0 {
                return invalid("layers", i);
            }
            if !spans(layer.text_clip, layer.text_clip_len, self.clip_runs.len()) {
                return dangling("layers", i);
            }
            // One clip or the other: the builder never gives a layer both.
            if layer.text_clip_len > 0 && layer.clip_path != NO_REF {
                return invalid("layers", i);
            }
            if !optional(layer.clip_path, self.paths.len())
                || !optional(layer.transform, self.transforms.len())
                || !optional(layer.push_tag, self.tags.len())
                || !optional(layer.pop_tag, self.tags.len())
            {
                return dangling("layers", i);
            }
            if otf_2d_engine_color::BlendMode::from_u32(layer.blend).is_none() {
                return unknown("layers", i);
            }
            let masks = LAYER_MASK_ALPHA | LAYER_MASK_LUMINOSITY;
            if layer.flags & !(LAYER_ISOLATED | LAYER_KNOCKOUT | LAYER_MASKED | masks) != 0
                || layer.flags & masks == masks
            {
                return unknown("layers", i);
            }
            // A mask is a plain isolated group, and has none itself.
            let plain = layer.blend == otf_2d_engine_color::BlendMode::SrcOver as u32
                && layer.alpha == 1.0
                && layer.clip_path == NO_REF
                && layer.text_clip_len == 0
                && layer.drop_shadows_len == 0
                && layer.flags & !masks == LAYER_ISOLATED;
            if layer.flags & masks != 0 && !plain {
                return invalid("layers", i);
            }
        }

        for (i, tag) in self.tags.iter().enumerate() {
            let Some(kind) = DrawKind::from_u8(tag.kind) else {
                return unknown("tags", i);
            };
            if !optional(tag.transform, self.transforms.len())
                || !optional(tag.paint, self.paints.len())
            {
                return dangling("tags", i);
            }
            let payload_ok = match kind {
                DrawKind::Fill | DrawKind::Stroke => optional(tag.payload, self.paths.len()),
                DrawKind::Glyphs => optional(tag.payload, self.glyph_runs.len()),
                // An image handle indexes the caller's registry, which the
                // scene does not own and cannot bound.
                DrawKind::Image => true,
                DrawKind::PushLayer | DrawKind::PopLayer => {
                    optional(tag.payload, self.layers.len())
                }
                DrawKind::BeginTag | DrawKind::EndTag => {
                    (tag.payload as usize) < self.content_tags.len()
                }
                DrawKind::Shadow => (tag.payload as usize) < self.shadows.len(),
                DrawKind::BeginPattern | DrawKind::EndPattern => {
                    (tag.payload as usize) < self.patterns.len()
                }
            };
            let aux_ok = match kind {
                DrawKind::Stroke => optional(tag.aux, self.strokes.len()),
                _ => true,
            };
            if !payload_ok || !aux_ok {
                return dangling("tags", i);
            }
        }

        self.validate_patterns()?;
        self.validate_masks()?;

        if self.node_hashes.len() != self.node_descs.len() {
            return dangling(
                "node_hashes",
                self.node_hashes.len().min(self.node_descs.len()),
            );
        }
        for (i, node) in self.node_descs.iter().enumerate() {
            if !spans(node.tag_offset, node.tag_len, self.tags.len())
                || !optional(node.parent, self.node_descs.len())
            {
                return dangling("node_descs", i);
            }
        }

        Ok(())
    }
}
