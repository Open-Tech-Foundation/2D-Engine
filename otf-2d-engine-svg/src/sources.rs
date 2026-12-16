//! What the caller lends for one write: fonts for glyph outlines, and image
//! files for image draws. A scene names both only by handle.

use std::borrow::Cow;

use otf_2d_engine_scene::{FontRef, ImageRef};
use otf_fonts_core::{Collection, FaceId, Font};

/// Where the writer finds the font behind a [`FontRef`]: the same
/// [`Font`] the CPU renderer and the shaper read.
pub trait FontSource {
    /// The font for `font`, or `None` when the caller has none, which fails
    /// the write.
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>>;
}

/// A slice is a source indexed by the handle: `FontRef::new(i)` is
/// `fonts[i]`.
impl FontSource for [Font] {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.get(font.get()?).map(Cow::Borrowed)
    }
}

impl<const N: usize> FontSource for [Font; N] {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.as_slice().font(font)
    }
}

impl FontSource for Vec<Font> {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.as_slice().font(font)
    }
}

/// A font collection is a source indexed by face: `FontRef::new(i)` is
/// `FaceId(i)`, as the drawing API numbers the faces it matched. Write a
/// scene built from a collection with that same collection.
impl FontSource for Collection {
    fn font(&self, font: FontRef) -> Option<Cow<'_, Font>> {
        self.font(FaceId(font.get()?)).map(Cow::Owned)
    }
}

/// An image file as the caller holds it, written into the SVG unchanged as
/// a `data:` URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodedImage<'a> {
    /// A whole PNG or JPEG file. The format is read from its signature.
    pub bytes: &'a [u8],
    /// Width in pixels: the image covers `0..width` in image space, as it
    /// does for the CPU renderer.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl<'a> EncodedImage<'a> {
    /// A PNG or JPEG file of `width × height` pixels.
    pub fn new(bytes: &'a [u8], width: u32, height: u32) -> EncodedImage<'a> {
        EncodedImage {
            bytes,
            width,
            height,
        }
    }

    /// The media type, or `None` for bytes that are neither format, or a
    /// PNG whose header disagrees with the stated size.
    pub(crate) fn media_type(&self) -> Option<&'static str> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
        if let Some(rest) = self.bytes.strip_prefix(PNG) {
            // The first chunk is IHDR: length, type, width, height.
            let header = rest.get(..16)?;
            let width = u32::from_be_bytes(header[8..12].try_into().ok()?);
            let height = u32::from_be_bytes(header[12..16].try_into().ok()?);
            return (&header[4..8] == b"IHDR" && width == self.width && height == self.height)
                .then_some("image/png");
        }
        self.bytes
            .starts_with(&[0xFF, 0xD8, 0xFF])
            .then_some("image/jpeg")
    }
}

/// Where the writer finds the file behind an [`ImageRef`].
pub trait EncodedImages {
    /// The image for `image`, or `None` when the caller has none, which
    /// fails the write.
    fn image(&self, image: ImageRef) -> Option<EncodedImage<'_>>;
}

/// A slice is a source indexed by the handle.
impl EncodedImages for [EncodedImage<'_>] {
    fn image(&self, image: ImageRef) -> Option<EncodedImage<'_>> {
        self.get(image.get()?).copied()
    }
}

impl EncodedImages for Vec<EncodedImage<'_>> {
    fn image(&self, image: ImageRef) -> Option<EncodedImage<'_>> {
        self.as_slice().image(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn the_format_comes_from_the_signature() {
        let file = png(3, 2);
        assert_eq!(
            EncodedImage::new(&file, 3, 2).media_type(),
            Some("image/png")
        );
        assert_eq!(EncodedImage::new(&file, 2, 3).media_type(), None);
        assert_eq!(EncodedImage::new(&file[..20], 3, 2).media_type(), None);
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0];
        assert_eq!(
            EncodedImage::new(&jpeg, 9, 9).media_type(),
            Some("image/jpeg")
        );
        assert_eq!(EncodedImage::new(&jpeg, 0, 9).media_type(), None);
        assert_eq!(EncodedImage::new(b"GIF89a", 1, 1).media_type(), None);
        assert_eq!(EncodedImage::new(b"<svg/>", 1, 1).media_type(), None);
    }
}
