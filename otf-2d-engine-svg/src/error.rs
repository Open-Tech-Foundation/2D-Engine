//! What can stop a scene from being written.

use core::fmt;

use otf_2d_engine_scene::{FontIdentity, FontRef, ImageRef, UnitRequired};

/// Something in the scene that SVG 1.1 cannot express. The writer refuses
/// it rather than writing something that renders differently.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Unsupported {
    /// A layer with a clip, opacity or blend mode of its own, holding a
    /// layer that blends with what is beneath both. SVG isolates such a
    /// group, so the inner blend would stop at it.
    BlendThroughGroup,
    /// A knockout layer (D-104) where something translucent, an image or a
    /// layer lies among its elements after the first: SVG has no knockout
    /// groups, and painting over would show what the element should replace.
    Knockout,
    /// A text clip (D-106) with synthetic bold: SVG clips to outlines alone,
    /// and the bold is a stroke around them.
    BoldTextClip,
    /// Overprint (D-76) is a print setting with no SVG form.
    Overprint,
    /// A fill or stroke painted with an image (`Paint::Image`).
    ImagePaint,
    /// A stroke whose start and end caps differ: SVG has one cap.
    MixedCaps,
    /// A radial gradient whose focal point is not inside its circle: SVG 1.1
    /// moves such a focal point onto the circle.
    FocalOutsideCircle,
    /// A gradient with no stops, a stop offset outside `0..=1`, a radius of
    /// zero or less, or a linear gradient whose ends coincide.
    DegenerateGradient,
    /// A conic gradient (D-118): SVG has linear and radial ones.
    ConicGradient,
    /// A colour glyph (`COLR`): only outlines are written.
    ColorGlyph {
        /// The font.
        font: FontRef,
        /// The glyph.
        glyph: u32,
    },
    /// A content tag with a structure role, which SVG 1.1 has no attribute
    /// for. [`crate::SvgOptions::omit_tag_roles`] writes the tag without it.
    TagRole,
    /// A coordinate, size or transform that is NaN or infinite.
    NonFinite,
    /// A kind of scene item this version of the writer does not know.
    UnknownItem,
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlendThroughGroup => {
                f.write_str("a blend mode reaching through a group SVG isolates")
            }
            Self::Knockout => f.write_str("a knockout group with a translucent element"),
            Self::BoldTextClip => f.write_str("a clip to text with synthetic bold"),
            Self::Overprint => f.write_str("overprint"),
            Self::ImagePaint => f.write_str("a path painted with an image"),
            Self::MixedCaps => f.write_str("a stroke with different start and end caps"),
            Self::FocalOutsideCircle => {
                f.write_str("a radial gradient with its focal point outside the circle")
            }
            Self::DegenerateGradient => f.write_str("a degenerate gradient"),
            Self::ConicGradient => f.write_str("a conic gradient"),
            Self::ColorGlyph { font, glyph } => {
                write!(f, "colour glyph {glyph} of font {}", font_index(*font))
            }
            Self::TagRole => f.write_str("a content tag role"),
            Self::NonFinite => f.write_str("a value that is not finite"),
            Self::UnknownItem => f.write_str("a kind of item this writer does not know"),
        }
    }
}

/// Why a scene could not be written. Nothing is returned on error: there is
/// no partial document.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum SvgError {
    /// The scene's unit is `Logical`, so it has no size (D-19).
    UnitRequired,
    /// The width or height is not finite and greater than zero.
    InvalidExtent,
    /// The ID prefix is not empty and not an XML name.
    InvalidIdPrefix,
    /// The scene draws something SVG 1.1 cannot express. `item` counts the
    /// scene's items in paint order, from 0.
    Unsupported {
        /// Which item.
        item: usize,
        /// What it needs.
        feature: Unsupported,
    },
    /// The scene draws glyphs and no font was lent for this handle.
    MissingFont(FontRef),
    /// The font lent for a handle is not the face the scene recorded for it
    /// (D-97): fonts lent in another order, or another collection.
    /// `expected` is `None` when the scene records no face for the handle.
    FontMismatch {
        /// The handle.
        font: FontRef,
        /// The face the scene records.
        expected: Option<FontIdentity>,
        /// The face lent.
        found: FontIdentity,
    },
    /// A font could not be read; the message says why.
    InvalidFont {
        /// The font.
        font: FontRef,
        /// What is wrong with it.
        message: String,
    },
    /// The scene draws an image and no encoded image was lent for it.
    MissingImage(ImageRef),
    /// An image's bytes are not a PNG or JPEG file, or its size is zero or
    /// disagrees with the PNG header.
    InvalidImage(ImageRef),
    /// A content tag's ID is not an XML name.
    InvalidId(String),
    /// Two content tags carry the same ID.
    DuplicateId(String),
    /// A content tag's text holds a character XML cannot carry at all.
    InvalidText,
}

impl From<UnitRequired> for SvgError {
    fn from(_: UnitRequired) -> SvgError {
        SvgError::UnitRequired
    }
}

impl fmt::Display for SvgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnitRequired => {
                f.write_str("the scene has no physical unit; SVG output needs one")
            }
            Self::InvalidExtent => f.write_str("the width and height must be finite and positive"),
            Self::InvalidIdPrefix => f.write_str("the ID prefix is not an XML name"),
            Self::Unsupported { item, feature } => {
                write!(f, "item {item}: SVG 1.1 cannot express {feature}")
            }
            Self::MissingFont(font) => write!(f, "no font {} was lent", font_index(*font)),
            Self::FontMismatch { font, expected, .. } => match expected {
                Some(_) => write!(
                    f,
                    "font {} is not the face the scene was built with",
                    font_index(*font)
                ),
                None => write!(
                    f,
                    "the scene records no face for font {}",
                    font_index(*font)
                ),
            },
            Self::InvalidFont { font, message } => {
                write!(f, "font {}: {message}", font_index(*font))
            }
            Self::MissingImage(image) => write!(f, "no image {} was lent", image_index(*image)),
            Self::InvalidImage(image) => {
                write!(
                    f,
                    "image {} is not a PNG or JPEG of its stated size",
                    image_index(*image)
                )
            }
            Self::InvalidId(id) => write!(f, "content tag ID {id:?} is not an XML name"),
            Self::DuplicateId(id) => write!(f, "content tag ID {id:?} is used twice"),
            Self::InvalidText => f.write_str("a content tag holds a character XML cannot carry"),
        }
    }
}

impl core::error::Error for SvgError {}

fn font_index(font: FontRef) -> String {
    font.get().map_or_else(|| "none".into(), |i| i.to_string())
}

fn image_index(image: ImageRef) -> String {
    image.get().map_or_else(|| "none".into(), |i| i.to_string())
}
