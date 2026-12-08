//! Image pixels, lent by the caller (T3.6, D-84, D-85).
//!
//! The scene names an image by [`ImageRef`] and never holds its pixels: the
//! engine opens no files and decodes nothing (Doc 01 §1, D-84). At render time
//! the caller lends the decoded pixels through [`ImageSource`], one
//! [`ImageView`] per handle, and the backend checks every view the scene uses
//! before it draws anything (I-8).

use core::fmt;

use otf_2d_engine_scene::ImageRef;

use crate::pixels::PixelFormat;

/// Where the renderer finds the pixels behind an [`ImageRef`].
///
/// Lent through [`crate::RenderParams::images`] for one render. The answer
/// for a handle must not change during that render: the backend checks each
/// view once before drawing and reads it again while drawing.
pub trait ImageSource {
    /// The pixels for `image`, or `None` when the caller has none — which
    /// fails the render with [`crate::RenderError::MissingImage`].
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>>;
}

/// A slice is a registry indexed by the handle: `ImageRef::new(i)` is
/// `views[i]`.
impl ImageSource for [ImageView<'_>] {
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>> {
        self.get(image.get()?).copied()
    }
}

impl<const N: usize> ImageSource for [ImageView<'_>; N] {
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>> {
        self.as_slice().image(image)
    }
}

impl ImageSource for alloc::vec::Vec<ImageView<'_>> {
    fn image(&self, image: ImageRef) -> Option<ImageView<'_>> {
        self.as_slice().image(image)
    }
}

/// Decoded pixels, borrowed.
///
/// The bytes follow the convention of the render target (see
/// [`PixelFormat`]): 8-bit, premultiplied, gamma-encoded sRGB, alpha last.
/// So a [`crate::TargetMut`] rendered once can be drawn again unchanged, and
/// an opaque image is simply its sRGB bytes. Rows are `stride` bytes apart.
///
/// Nothing is checked when a view is made; the backend checks it before a
/// render that uses it, and a malformed one fails that render with
/// [`crate::RenderError::InvalidImage`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ImageView<'a> {
    /// The pixel bytes: at least `stride × height` of them.
    pub pixels: &'a [u8],
    pub width: u32,
    pub height: u32,
    /// Bytes from the start of one row to the start of the next.
    pub stride: usize,
    pub format: PixelFormat,
}

impl<'a> ImageView<'a> {
    /// A tightly packed image: rows are `width × 4` bytes apart.
    pub fn new(pixels: &'a [u8], width: u32, height: u32, format: PixelFormat) -> ImageView<'a> {
        ImageView {
            pixels,
            width,
            height,
            stride: width as usize * format.bytes_per_pixel(),
            format,
        }
    }

    /// An image whose rows are `stride` bytes apart.
    pub fn with_stride(
        pixels: &'a [u8],
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> ImageView<'a> {
        ImageView {
            pixels,
            width,
            height,
            stride,
            format,
        }
    }

    /// Whether the renderer can read every pixel this view describes.
    pub fn check(&self) -> Result<(), ImageError> {
        if self.format.is_float() {
            return Err(ImageError::FloatFormat);
        }
        if self.width == 0 || self.height == 0 {
            return Err(ImageError::Empty {
                width: self.width,
                height: self.height,
            });
        }
        let row = (self.width as usize)
            .checked_mul(self.format.bytes_per_pixel())
            .ok_or(ImageError::TooSmall {
                needed: usize::MAX,
                found: self.pixels.len(),
            })?;
        if self.stride < row {
            return Err(ImageError::StrideTooSmall {
                needed: row,
                found: self.stride,
            });
        }
        // The last row needs only its own pixels, not a whole stride: a
        // sub-rectangle of a larger buffer ends where its last pixel does.
        let needed = self
            .stride
            .checked_mul(self.height as usize - 1)
            .and_then(|rows| rows.checked_add(row))
            .ok_or(ImageError::TooSmall {
                needed: usize::MAX,
                found: self.pixels.len(),
            })?;
        if self.pixels.len() < needed {
            return Err(ImageError::TooSmall {
                needed,
                found: self.pixels.len(),
            });
        }
        Ok(())
    }
}

impl fmt::Debug for ImageView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageView")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("stride", &self.stride)
            .field("format", &self.format)
            .field("bytes", &self.pixels.len())
            .finish()
    }
}

/// Why an [`ImageView`] cannot be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageError {
    /// No pixels: a width or height of zero.
    Empty { width: u32, height: u32 },
    /// The stride does not cover a row of `width` pixels.
    StrideTooSmall { needed: usize, found: usize },
    /// Fewer bytes than the rows need.
    TooSmall { needed: usize, found: usize },
    /// Images are 8-bit (D-85); a float pixmap cannot be drawn as one.
    FloatFormat,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { width, height } => write!(f, "image is {width}×{height}"),
            Self::StrideTooSmall { needed, found } => {
                write!(f, "stride {found} does not cover a row of {needed} bytes")
            }
            Self::TooSmall { needed, found } => {
                write!(f, "image needs {needed} bytes, got {found}")
            }
            Self::FloatFormat => f.write_str("images are 8-bit; a float pixmap is not one"),
        }
    }
}

impl core::error::Error for ImageError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_view_checks() {
        let bytes = [0u8; 2 * 3 * 4];
        assert_eq!(
            ImageView::new(&bytes, 2, 3, PixelFormat::Rgba8Premul).check(),
            Ok(())
        );
    }

    #[test]
    fn the_last_row_needs_only_its_pixels() {
        // Two rows of one pixel, 16 bytes apart: 16 + 4 bytes suffice.
        let bytes = [0u8; 20];
        let view = ImageView::with_stride(&bytes, 1, 2, 16, PixelFormat::Rgba8Premul);
        assert_eq!(view.check(), Ok(()));
        let short = ImageView::with_stride(&bytes[..19], 1, 2, 16, PixelFormat::Rgba8Premul);
        assert_eq!(
            short.check(),
            Err(ImageError::TooSmall {
                needed: 20,
                found: 19
            })
        );
    }

    #[test]
    fn malformed_views_say_why() {
        let bytes = [0u8; 64];
        let format = PixelFormat::Bgra8Premul;
        assert_eq!(
            ImageView::new(&bytes, 0, 4, format).check(),
            Err(ImageError::Empty {
                width: 0,
                height: 4
            })
        );
        assert_eq!(
            ImageView::with_stride(&bytes, 4, 1, 15, format).check(),
            Err(ImageError::StrideTooSmall {
                needed: 16,
                found: 15
            })
        );
        assert_eq!(
            ImageView::new(&bytes, 4, 5, format).check(),
            Err(ImageError::TooSmall {
                needed: 80,
                found: 64
            })
        );
        assert!(matches!(
            ImageView::with_stride(&bytes, 1, u32::MAX, usize::MAX / 2, format).check(),
            Err(ImageError::TooSmall {
                needed: usize::MAX,
                ..
            })
        ));
    }

    #[test]
    fn a_slice_is_a_registry_by_index() {
        let bytes = [7u8; 4];
        let views = [ImageView::new(&bytes, 1, 1, PixelFormat::Rgba8Premul)];
        assert!(views.image(ImageRef::new(0)).is_some());
        assert!(views.image(ImageRef::new(1)).is_none());
        assert!(views.image(ImageRef::NONE).is_none());
    }
}
