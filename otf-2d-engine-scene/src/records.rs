//! The plain-old-data records that make up the arena buffers.
//!
//! Every type here is `#[repr(C)]` plain data: no padding, no enums, no
//! pointers, every bit pattern valid. That is what lets the whole scene
//! serialise as its in-memory image (Doc 02 §2, `codec.rs`) and what keeps
//! `Scene: Send + Sync` free rather than asserted.
//!
//! The encoding format is **not public API** (Doc 02 §8). These types are
//! visible so the raster crate can read them, not so consumers can write them.

/// What one draw command is.
///
/// Stored as a `u8` in [`DrawTag`] rather than a Rust enum, because an enum
/// with an invalid discriminant is undefined behaviour and a deserialised
/// scene is untrusted bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DrawKind {
    Fill = 0,
    Stroke = 1,
    Glyphs = 2,
    Image = 3,
    PushLayer = 4,
    PopLayer = 5,
    /// Opens a content tag (D-65). `payload` is its `content_tags` index.
    BeginTag = 6,
    /// Closes the content tag whose index is in `payload`.
    EndTag = 7,
    /// A box shadow (D-99). `payload` is its `shadows` index; `paint` its
    /// solid colour.
    Shadow = 8,
    /// Begins a tiling pattern's content (D-105), which is not drawn where
    /// it stands. `payload` is its `patterns` index.
    BeginPattern = 9,
    /// Ends the pattern whose index is in `payload`.
    EndPattern = 10,
}

impl DrawKind {
    #[inline]
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Option<DrawKind> {
        match v {
            0 => Some(DrawKind::Fill),
            1 => Some(DrawKind::Stroke),
            2 => Some(DrawKind::Glyphs),
            3 => Some(DrawKind::Image),
            4 => Some(DrawKind::PushLayer),
            5 => Some(DrawKind::PopLayer),
            6 => Some(DrawKind::BeginTag),
            7 => Some(DrawKind::EndTag),
            8 => Some(DrawKind::Shadow),
            9 => Some(DrawKind::BeginPattern),
            10 => Some(DrawKind::EndPattern),
            _ => None,
        }
    }
}

/// One draw command, in submission order.
///
/// 20 bytes, no padding. Which arena `payload` and `aux` index depends on
/// `kind`; see [`crate::Scene`]'s accessors, which do the interpretation once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct DrawTag {
    /// A [`DrawKind`] discriminant.
    pub kind: u8,
    /// Kind-specific bits. `Fill`: bit 0 is the fill rule.
    pub flags: u8,
    /// Reserved for future kind-specific data. Kept so the record stays a
    /// multiple of four bytes without an implicit padding hole.
    pub reserved: u16,
    /// The resolved transform for this draw.
    pub transform: u32,
    /// The paint, or `NO_REF` for kinds that carry none.
    pub paint: u32,
    /// `PathRef` for fills and strokes, `GlyphRunRef` for glyphs, `ImageRef`
    /// for images, `LayerRef` for layer boundaries.
    pub payload: u32,
    /// `StrokeRef` for strokes. Unused (`NO_REF`) otherwise.
    pub aux: u32,
}

/// Bit 0 of [`DrawTag::flags`] on a `Fill`: set means even-odd.
pub const FLAG_EVEN_ODD: u8 = 1 << 0;

/// Bit 1 of [`DrawTag::flags`] on a fill, stroke or glyph run: the draw
/// overprints (D-76). Carried for vector writers; rasterizers ignore it.
pub const FLAG_OVERPRINT: u8 = 1 << 1;

/// Bit 2: with [`FLAG_OVERPRINT`], the nonzero overprint mode (PDF `OPM 1`).
pub const FLAG_OVERPRINT_NONZERO: u8 = 1 << 2;

/// Which recognised primitive a path is, if any (Doc 02 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum ShapeKind {
    #[default]
    General = 0,
    Rect = 1,
    RoundedRect = 2,
}

impl ShapeKind {
    #[inline]
    pub const fn to_u32(self) -> u32 {
        self as u32
    }

    #[inline]
    pub const fn from_u32(v: u32) -> Option<ShapeKind> {
        match v {
            0 => Some(ShapeKind::General),
            1 => Some(ShapeKind::Rect),
            2 => Some(ShapeKind::RoundedRect),
            _ => None,
        }
    }
}

/// Where one path's verbs and points live, plus its precomputed bounds.
///
/// 88 bytes. `bounds` doubles as the rectangle for `Rect` and `RoundedRect`
/// shapes, which is exact: `PathBuilder::rounded_rect` clamps its radii so the
/// control bounds equal the rect it was built from.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct PathDesc {
    /// `[x0, y0, x1, y1]` control-point bounds in scene space.
    pub bounds: [f64; 4],
    /// Corner radii for `ShapeKind::RoundedRect`, clockwise from top left.
    /// Zero otherwise.
    pub radii: [f64; 4],
    /// Offset into `path_verbs`.
    pub verb_offset: u32,
    pub verb_len: u32,
    /// Offset into `path_data`, counted in `f64` elements — two per point.
    pub point_offset: u32,
    pub point_len: u32,
    /// A [`ShapeKind`] discriminant.
    pub shape: u32,
    /// Reserved. Keeps the record eight-byte aligned with no padding hole.
    pub reserved: u32,
}

/// An affine, stored as the six coefficients `Affine` exposes.
///
/// `f64` per D-21: the scene is device-independent, and stage 2 is where
/// coordinates become bounded enough for `f32`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(transparent)]
pub struct TransformRec(pub [f64; 6]);

/// What kind of paint a [`PaintDesc`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum PaintKind {
    #[default]
    Solid = 0,
    LinearGradient = 1,
    RadialGradient = 2,
    Image = 3,
    /// A tiling pattern (D-105).
    Pattern = 4,
    /// A conic gradient (D-118).
    ConicGradient = 5,
}

impl PaintKind {
    #[inline]
    pub const fn to_u32(self) -> u32 {
        self as u32
    }

    #[inline]
    pub const fn from_u32(v: u32) -> Option<PaintKind> {
        match v {
            0 => Some(PaintKind::Solid),
            1 => Some(PaintKind::LinearGradient),
            2 => Some(PaintKind::RadialGradient),
            3 => Some(PaintKind::Image),
            4 => Some(PaintKind::Pattern),
            5 => Some(PaintKind::ConicGradient),
            _ => None,
        }
    }
}

/// Set in [`PaintDesc::flags`] when a radial gradient has an explicit focal
/// point. Without it the focal coincides with the centre.
pub const PAINT_FLAG_HAS_FOCAL: u32 = 1 << 0;

/// One paint. 104 bytes, no padding.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct PaintDesc {
    /// A [`PaintKind`] discriminant.
    pub kind: u32,
    /// [`crate::Extend`] for gradients, [`crate::Sampling`] for images.
    pub mode: u32,
    /// The [`otf_2d_engine_color::ColorSpace`] of `color` and of the stops.
    pub color_space: u32,
    pub flags: u32,
    /// Premultiplied linear RGBA for `Solid`, and for an uncoloured
    /// `Pattern`. Unused otherwise.
    pub color: [f32; 4],
    /// Linear: `[start.x, start.y, end.x, end.y, _, _]`.
    /// Radial: `[center.x, center.y, radius, focal.x, focal.y, _]`.
    /// Conic: `[center.x, center.y, start_angle, turns.0, turns.1, _]`.
    pub geometry: [f64; 6],
    /// Offset into `stops`, for gradients.
    pub stops_offset: u32,
    pub stops_len: u32,
    /// `ImageRef` for image paints, `PatternRef` for patterns.
    pub image: u32,
    /// `TransformRef` for image paints and patterns.
    pub transform: u32,
    /// For a colour, `Solid` or an uncoloured pattern's, that is CMYK or a spot, the index of its
    /// [`PrintColorDesc`]; `NO_REF` for plain RGB (D-64).
    pub print_color: u32,
    /// Reserved. Keeps the record a multiple of eight bytes.
    pub reserved: u32,
}

/// A contiguous run inside a densely packed buffer. 8 bytes.
///
/// `StopsRef` and `VariationsRef` index a table of these rather than the data
/// buffer directly, so a handle carries its own length. Without it a consumer
/// would have to pass the length alongside every handle, and a mismatched pair
/// would be a bounds error nothing could catch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct RunRec {
    /// First element.
    pub offset: u32,
    /// Element count.
    pub len: u32,
}

/// A content tag's strings, as runs of the scene's text (D-65). A run whose
/// `offset` is `NO_REF` is an absent field; a present one may be empty.
/// 32 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct ContentTagDesc {
    pub role: RunRec,
    pub id: RunRec,
    pub alt: RunRec,
    pub lang: RunRec,
}

/// One gradient stop. 28 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct ColorStopRec {
    pub offset: f32,
    /// Premultiplied linear RGBA, when the stop's colour (or its spot's
    /// alternate) is RGB. Zero otherwise.
    pub color: [f32; 4],
    pub color_space: u32,
    /// [`PrintColorDesc`] index for a CMYK or spot stop, else `NO_REF`.
    pub print_color: u32,
}

/// [`PrintColorDesc::kind`]: device CMYK, in `cmyk`.
pub const PRINT_CMYK: u32 = 0;
/// [`PrintColorDesc::kind`]: a spot colour at a tint.
pub const PRINT_SPOT: u32 = 1;
/// [`PrintColorDesc::alternate`] of a spot: RGB, held by the paint or stop.
pub const ALTERNATE_RGB: u32 = 0;
/// [`PrintColorDesc::alternate`] of a spot: CMYK, held in `cmyk`.
pub const ALTERNATE_CMYK: u32 = 1;

/// A CMYK or spot colour as the producer gave it (D-64). 36 bytes.
///
/// An RGB colour — a plain one, or a spot's RGB alternate — stays in the
/// referencing record's `color`, so the raster path reads RGB the same way
/// whatever it came wrapped in.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct PrintColorDesc {
    /// [`PRINT_CMYK`] or [`PRINT_SPOT`].
    pub kind: u32,
    /// `SpotRef` for a spot, `NO_REF` for CMYK.
    pub spot: u32,
    /// The spot's tint, `0..=1`. Unused for CMYK.
    pub tint: f32,
    /// A spot's alternate: [`ALTERNATE_RGB`] or [`ALTERNATE_CMYK`]. Unused
    /// for CMYK.
    pub alternate: u32,
    /// `C, M, Y, K, alpha` — the colour itself, or a spot's CMYK alternate.
    pub cmyk: [f32; 5],
}

/// One stroke style. 32 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct StrokeDesc {
    pub width: f32,
    /// Meaningful only when `join` is miter.
    pub miter_limit: f32,
    /// 0 miter, 1 round, 2 bevel.
    pub join: u32,
    /// A [`crate::Cap`] discriminant.
    pub start_cap: u32,
    pub end_cap: u32,
    pub dash_offset: f32,
    /// Offset into `dash_data`.
    pub dash_offset_index: u32,
    pub dash_len: u32,
}

/// Join discriminants as stored in [`StrokeDesc::join`].
pub const JOIN_MITER: u32 = 0;
pub const JOIN_ROUND: u32 = 1;
pub const JOIN_BEVEL: u32 = 2;

/// One glyph run. 72 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct GlyphRunDesc {
    /// `FontRef` into the caller's registry.
    pub font: u32,
    /// Em size in scene units.
    pub size: f32,
    /// Offset into `glyphs`.
    pub glyph_offset: u32,
    pub glyph_len: u32,
    /// Offset into `variations`.
    pub variations_offset: u32,
    pub variations_len: u32,
    pub synthetic_bold: f32,
    pub synthetic_skew: f32,
    /// A [`crate::Hinting`] discriminant. Always `0` in v1 (D-05).
    pub hinting: u32,
    /// Offset into `text` of the source text, or `NO_REF` when the run
    /// carries none (D-63). Never read by the raster path.
    pub text_offset: u32,
    /// Source text length in bytes.
    pub text_len: u32,
    /// Offset into `clusters`: one byte offset into the text per glyph, or
    /// none at all (`cluster_len == 0`) when the run maps to its text whole.
    pub cluster_offset: u32,
    pub cluster_len: u32,
    /// A [`crate::TextRenderMode`] discriminant (D-106).
    pub mode: u32,
    /// `StrokeRef` of a mode that strokes, else `NO_REF`.
    pub stroke: u32,
    /// `PaintRef` the stroke is painted with, else `NO_REF`.
    pub stroke_paint: u32,
    /// The letter spacing already in the glyphs' positions (D-121), in the
    /// run's units. Never read by the raster path.
    pub letter_spacing: f32,
    /// `1` when the producer gave the letter spacing; `0` when it did not,
    /// and `letter_spacing` is then zero.
    pub letter_spacing_known: u32,
}

/// One glyph run a text clip is made of (D-106). 8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct ClipRunDesc {
    /// `GlyphRunRef`, of a mode that clips.
    pub run: u32,
    /// `TransformRef` the run was drawn under.
    pub transform: u32,
}

/// The face behind one [`crate::FontRef`]: what the producer recorded when
/// it added the font, for a renderer to check the font it is lent against
/// (D-97). 16 bytes. Kept sorted by `font`, one record per handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct FontDesc {
    /// The `FontRef` into the caller's registry.
    pub font: u32,
    /// The face's index within its file.
    pub index: u32,
    /// `otf_fonts_core::Font::fingerprint` of the face's file.
    pub fingerprint: u64,
}

/// One box shadow (D-99), as [`crate::BoxShadow`] holds it. 136 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct ShadowDesc {
    /// The box, `[x0, y0, x1, y1]`.
    pub rect: [f64; 4],
    /// Corner radii, clockwise from top left, each across then down.
    pub radii: [f64; 8],
    /// `[dx, dy]`.
    pub offset: [f64; 2],
    pub blur: f64,
    pub spread: f64,
    /// Bit 0: inset.
    pub flags: u32,
    /// Reserved. Keeps the record eight-byte aligned with no padding hole.
    pub reserved: u32,
}

/// One drop shadow of a layer (D-110), as [`crate::DropShadow`] holds it. 32
/// bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct DropShadowDesc {
    /// `[dx, dy]`, in the layer's space.
    pub offset: [f64; 2],
    /// The Gaussian's standard deviation, in the layer's space.
    pub sigma: f64,
    /// `PaintRef` of its solid colour.
    pub paint: u32,
    /// Reserved. Keeps the record eight-byte aligned with no padding hole.
    pub reserved: u32,
}

impl DropShadowDesc {
    /// The shadow as `transform`, its layer's, places it on the device.
    pub fn on_device(&self, transform: otf_2d_engine_geom::Affine) -> crate::DeviceShadow {
        let [x, y] = self.offset;
        crate::DeviceShadow::new(otf_2d_engine_geom::Vec2::new(x, y), self.sigma, transform)
    }
}

/// One tiling pattern (D-105): its geometry, and the draw tags that are its
/// content. 64 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct PatternDesc {
    /// The tile box, `[x0, y0, x1, y1]`.
    pub rect: [f64; 4],
    /// The distance between tiles, `[x, y]`.
    pub step: [f64; 2],
    /// Index of the `BeginPattern` tag.
    pub begin_tag: u32,
    /// Index of the `EndPattern` tag, or `NO_REF` while open.
    pub end_tag: u32,
    /// [`PATTERN_UNCOLORED`].
    pub flags: u32,
    /// One, or one more than the deepest pattern its content is painted
    /// with.
    pub depth: u32,
}

/// Bit 0 of [`PatternDesc::flags`]: the content takes the paint's colour.
pub const PATTERN_UNCOLORED: u32 = 1 << 0;

/// Bit 0 of [`ShadowDesc::flags`]: an inset shadow.
pub const SHADOW_INSET: u32 = 1 << 0;

/// One positioned glyph. 12 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct GlyphRec {
    /// Glyph index within the font — not a codepoint.
    pub id: u32,
    pub x: f32,
    pub y: f32,
}

/// One layer boundary. 44 bytes.
///
/// A push and its pop share a record; `pop_tag` is filled in when the pop is
/// encoded, which is what lets stage 2 resolve layer extents without walking
/// a tree.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct LayerDesc {
    /// A [`otf_2d_engine_color::BlendMode`] discriminant.
    pub blend: u32,
    /// Group opacity.
    pub alpha: f32,
    /// `PathRef` of the clip, or `NO_REF` for an unclipped layer.
    pub clip_path: u32,
    /// The transform the clip is expressed in.
    pub transform: u32,
    /// Index of the `PushLayer` tag that opened this layer.
    pub push_tag: u32,
    /// Index of the `PopLayer` tag that closed it, or `NO_REF` while open.
    pub pop_tag: u32,
    /// [`LAYER_ISOLATED`], [`LAYER_KNOCKOUT`] and the mask bits.
    pub flags: u32,
    /// Offset into `clip_runs` of the text the layer is clipped to (D-106).
    pub text_clip: u32,
    /// How many runs that is: zero for a layer with no text clip.
    pub text_clip_len: u32,
    /// Offset into `drop_shadows` of the shadows the layer casts (D-110).
    pub drop_shadows: u32,
    /// How many: zero for a layer with none.
    pub drop_shadows_len: u32,
}

/// Bit 0 of [`LayerDesc::flags`]: an isolated group.
pub const LAYER_ISOLATED: u32 = 1 << 0;
/// Bit 1 of [`LayerDesc::flags`]: a knockout group.
pub const LAYER_KNOCKOUT: u32 = 1 << 1;
/// Bit 2 of [`LayerDesc::flags`]: the layer is an alpha mask for the one
/// around it (D-109).
pub const LAYER_MASK_ALPHA: u32 = 1 << 2;
/// Bit 3 of [`LayerDesc::flags`]: the layer is a luminosity mask for the one
/// around it (D-109).
pub const LAYER_MASK_LUMINOSITY: u32 = 1 << 3;
/// Bit 4 of [`LayerDesc::flags`]: the layer's last child is its mask.
pub const LAYER_MASKED: u32 = 1 << 4;

/// One reusable subtree (Doc 03 §3).
///
/// Reserved: written by `push_node`, consumed by the node cache in M6. The
/// hash lives in a parallel `node_hashes` buffer, structure-of-arrays style,
/// because the cache compares hashes without touching anything else here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct NodeDesc {
    /// The caller-supplied [`crate::NodeId`].
    pub id: u64,
    /// First draw tag this node contributed.
    pub tag_offset: u32,
    pub tag_len: u32,
    /// Enclosing node index, or `NO_REF` at the top level.
    pub parent: u32,
    pub reserved: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, size_of};

    /// `codec.rs` tests reject padding, and pinning the sizes makes an
    /// accidental layout change visible in the diff — the arena layout is
    /// frozen at the M1 gate and cannot be retrofitted.
    #[test]
    fn record_sizes_are_pinned() {
        assert_eq!(size_of::<DrawTag>(), 20);
        assert_eq!(size_of::<PathDesc>(), 88);
        assert_eq!(size_of::<TransformRec>(), 48);
        assert_eq!(size_of::<PaintDesc>(), 104);
        assert_eq!(size_of::<ColorStopRec>(), 28);
        assert_eq!(size_of::<PrintColorDesc>(), 36);
        assert_eq!(size_of::<RunRec>(), 8);
        assert_eq!(size_of::<StrokeDesc>(), 32);
        assert_eq!(size_of::<GlyphRunDesc>(), 72);
        assert_eq!(size_of::<ClipRunDesc>(), 8);
        assert_eq!(size_of::<GlyphRec>(), 12);
        assert_eq!(size_of::<LayerDesc>(), 44);
        assert_eq!(size_of::<DropShadowDesc>(), 32);
        assert_eq!(size_of::<NodeDesc>(), 24);
        assert_eq!(size_of::<ContentTagDesc>(), 32);
        assert_eq!(size_of::<ShadowDesc>(), 136);
        assert_eq!(size_of::<PatternDesc>(), 64);
    }

    #[test]
    fn records_never_need_more_than_eight_byte_alignment() {
        // Serialisation writes buffers back to back; anything stricter would
        // need explicit padding in the wire format.
        assert!(align_of::<DrawTag>() <= 8);
        assert!(align_of::<PathDesc>() <= 8);
        assert!(align_of::<PaintDesc>() <= 8);
        assert!(align_of::<TransformRec>() <= 8);
    }

    #[test]
    fn discriminants_round_trip_and_reject_unknown_values() {
        for kind in [
            DrawKind::Fill,
            DrawKind::Stroke,
            DrawKind::Glyphs,
            DrawKind::Image,
            DrawKind::PushLayer,
            DrawKind::PopLayer,
            DrawKind::BeginTag,
            DrawKind::EndTag,
            DrawKind::Shadow,
            DrawKind::BeginPattern,
            DrawKind::EndPattern,
        ] {
            assert_eq!(DrawKind::from_u8(kind.to_u8()), Some(kind));
        }
        assert_eq!(DrawKind::from_u8(11), None);
        assert_eq!(DrawKind::from_u8(255), None);

        for kind in [ShapeKind::General, ShapeKind::Rect, ShapeKind::RoundedRect] {
            assert_eq!(ShapeKind::from_u32(kind.to_u32()), Some(kind));
        }
        assert_eq!(ShapeKind::from_u32(3), None);

        for kind in [
            PaintKind::Solid,
            PaintKind::LinearGradient,
            PaintKind::RadialGradient,
            PaintKind::Image,
            PaintKind::Pattern,
            PaintKind::ConicGradient,
        ] {
            assert_eq!(PaintKind::from_u32(kind.to_u32()), Some(kind));
        }
        assert_eq!(PaintKind::from_u32(6), None);
    }
}
