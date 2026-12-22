//! The pixel target stage 6 writes into.
//!
//! `otf-2d-engine-raster` deliberately does not own a `Pixmap`: allocating and
//! owning the surface is the CPU backend's job (Doc 02 §7), and a consumer
//! rendering into a window surface or a shared-memory buffer must be able to
//! lend the bytes without a copy. Stage 6 only needs a borrowed, strided,
//! format-tagged view.

use crate::fine::{FineTables, LINEAR_SCALE};

/// Byte layout of a target pixel.
///
/// # What "premultiplied" means here
///
/// The stored byte is the **sRGB encoding of the premultiplied linear value**,
/// and alpha is linear. This is the convention that makes decode → blend →
/// encode exact, which is what lets an untouched pixel come back bit-identical
/// (D-32). For an opaque pixel — the case the u8 fast path exists for — it
/// coincides with every other premultiplied convention.
///
/// # The float format
///
/// [`PixelFormat::Rgba32FPremul`] is the `f32` pipeline's own (T3.8, D-87):
/// four native-endian `f32`s per pixel — 16 bytes — in R, G, B, A order,
/// linear light, premultiplied, with sRGB primaries and **no clamp**. A
/// Display P3 or Rec.2020 colour beyond sRGB is kept as components outside
/// `0..=1` (extended sRGB, as scRGB), and values above 1 carry HDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PixelFormat {
    #[default]
    Rgba8Premul,
    Bgra8Premul,
    /// Linear, premultiplied, extended-range `f32` RGBA; see above.
    Rgba32FPremul,
}

impl PixelFormat {
    /// Bytes per pixel.
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgba8Premul | PixelFormat::Bgra8Premul => 4,
            PixelFormat::Rgba32FPremul => 16,
        }
    }

    /// Where the red, green and blue channels sit. Alpha is always last.
    pub const fn channel_order(self) -> [usize; 3] {
        match self {
            PixelFormat::Rgba8Premul | PixelFormat::Rgba32FPremul => [0, 1, 2],
            PixelFormat::Bgra8Premul => [2, 1, 0],
        }
    }

    /// True for [`PixelFormat::Rgba32FPremul`]: the format only the `f32`
    /// pipeline writes.
    pub const fn is_float(self) -> bool {
        matches!(self, PixelFormat::Rgba32FPremul)
    }
}

/// Why a byte slice cannot be a render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TargetError {
    /// The slice is shorter than `stride * height`.
    TooSmall { needed: usize, found: usize },
    /// The stride does not cover `width` pixels.
    StrideTooSmall { needed: usize, found: usize },
}

impl core::fmt::Display for TargetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooSmall { needed, found } => {
                write!(f, "target needs {needed} bytes, got {found}")
            }
            Self::StrideTooSmall { needed, found } => {
                write!(f, "stride {found} does not cover a row of {needed} bytes")
            }
        }
    }
}

impl core::error::Error for TargetError {}

/// A borrowed, strided pixel buffer.
///
/// By default the buffer is the whole surface: its pixel `(0, 0)` is device
/// pixel `(0, 0)`. [`TargetMut::with_origin`] makes it a window onto a
/// larger surface instead (D-98).
#[derive(Debug)]
pub struct TargetMut<'a> {
    data: &'a mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    origin: Option<(i32, i32)>,
}

impl<'a> TargetMut<'a> {
    /// A tightly packed target.
    pub fn new(
        data: &'a mut [u8],
        width: u32,
        height: u32,
        format: PixelFormat,
    ) -> Result<TargetMut<'a>, TargetError> {
        let stride = width as usize * format.bytes_per_pixel();
        TargetMut::with_stride(data, width, height, stride, format)
    }

    /// A target whose rows are `stride` bytes apart.
    pub fn with_stride(
        data: &'a mut [u8],
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<TargetMut<'a>, TargetError> {
        let row = width as usize * format.bytes_per_pixel();
        if stride < row {
            return Err(TargetError::StrideTooSmall {
                needed: row,
                found: stride,
            });
        }
        let needed = stride
            .checked_mul(height as usize)
            .ok_or(TargetError::TooSmall {
                needed: usize::MAX,
                found: data.len(),
            })?;
        if data.len() < needed {
            return Err(TargetError::TooSmall {
                needed,
                found: data.len(),
            });
        }
        Ok(TargetMut {
            data,
            width,
            height,
            stride,
            format,
            origin: None,
        })
    }

    /// Makes the target a window onto a larger surface: its top-left pixel
    /// is device pixel `(x, y)`, and it shows the `width × height` device
    /// pixels from there (D-98).
    ///
    /// Everything is still computed in device space, so a window renders
    /// exactly the bytes of the same region of a render of the whole
    /// surface. The origin may be negative, and the window may reach past
    /// the surface's edges; what lies outside the surface is the base
    /// colour, or left as it is with [`Backdrop::Target`](crate::Backdrop).
    #[must_use]
    pub fn with_origin(mut self, x: i32, y: i32) -> TargetMut<'a> {
        self.origin = Some((x, y));
        self
    }

    /// The device pixel at the target's top-left, when it is a window onto
    /// a larger surface; `None` when it is the whole surface.
    #[inline]
    pub fn origin(&self) -> Option<(i32, i32)> {
        self.origin
    }

    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    #[inline]
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// One row of pixels, or `None` past the bottom edge.
    #[inline]
    pub fn row(&self, y: u32) -> Option<&[u8]> {
        if y >= self.height {
            return None;
        }
        let start = y as usize * self.stride;
        let end = start + self.width as usize * self.format.bytes_per_pixel();
        self.data.get(start..end)
    }

    /// One row of pixels to write, or `None` past the bottom edge.
    #[inline]
    pub fn row_mut(&mut self, y: u32) -> Option<&mut [u8]> {
        if y >= self.height {
            return None;
        }
        let start = y as usize * self.stride;
        let end = start + self.width as usize * self.format.bytes_per_pixel();
        self.data.get_mut(start..end)
    }

    /// The bytes of pixel `(x, y)` of the surface the target shows (its own
    /// pixels, unless it has an origin), or `None` outside it.
    #[inline]
    pub fn pixel_at(&self, x: u32, y: u32) -> Option<&[u8]> {
        let (ox, oy) = self.origin.unwrap_or((0, 0));
        let x = u32::try_from(x as i64 - ox as i64).ok()?;
        let y = u32::try_from(y as i64 - oy as i64).ok()?;
        let size = self.format.bytes_per_pixel();
        let start = x as usize * size;
        self.row(y)?.get(start..start + size)
    }

    /// The bytes covered by the target's rows, exactly.
    ///
    /// Trimmed to `stride * height`: a caller may lend a larger buffer, and
    /// the extra must not turn into a phantom band when the target is split
    /// for threading.
    #[inline]
    pub fn rows_mut(&mut self) -> &mut [u8] {
        let len = self.stride * self.height as usize;
        &mut self.data[..len]
    }

    /// Fills the whole target with one colour, encoded for its format.
    pub fn clear(&mut self, color: otf_2d_engine_color::Color, tables: &FineTables) {
        if self.format.is_float() {
            // In the tables' space: a float target being drawn into holds
            // the values the pipeline blends (D-100).
            let bytes = float_bytes(tables.space().premul(color));
            for y in 0..self.height {
                let Some(row) = self.row_mut(y) else { continue };
                for pixel in row.as_chunks_mut::<16>().0 {
                    *pixel = bytes;
                }
            }
            return;
        }
        let bytes = encode_color(color, self.format, tables);
        for y in 0..self.height {
            let Some(row) = self.row_mut(y) else { continue };
            for pixel in row.as_chunks_mut::<4>().0 {
                *pixel = bytes;
            }
        }
    }
}

/// A colour as one [`PixelFormat::Rgba32FPremul`] pixel: converted to sRGB
/// primaries without clamping, premultiplied, native-endian.
pub fn float_pixel(color: otf_2d_engine_color::Color) -> [u8; 16] {
    float_bytes(
        color
            .convert_to(otf_2d_engine_color::ColorSpace::Srgb)
            .to_premul(),
    )
}

/// Premultiplied values as one [`PixelFormat::Rgba32FPremul`] pixel.
fn float_bytes(premul: [f32; 4]) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    for (channel, value) in premul.iter().enumerate() {
        bytes[channel * 4..channel * 4 + 4].copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

/// Encodes a linear premultiplied colour into the bytes of an 8-bit format.
/// For [`PixelFormat::Rgba32FPremul`] use [`float_pixel`].
pub fn encode_color(
    color: otf_2d_engine_color::Color,
    format: PixelFormat,
    tables: &FineTables,
) -> [u8; 4] {
    let premul = tables.space().premul(color);
    let mut bytes = [0u8; 4];
    let order = format.channel_order();
    for (channel, &slot) in order.iter().enumerate() {
        let level = quantize(premul[channel]);
        bytes[slot] = tables.encode(level);
    }
    bytes[3] = tables.encode_alpha(quantize(premul[3]));
    bytes
}

/// A unit-interval value as a fixed-point linear level.
#[inline]
pub(crate) fn quantize(value: f32) -> u32 {
    if value.is_nan() || value <= 0.0 {
        return 0;
    }
    let scaled = value * LINEAR_SCALE as f32 + 0.5;
    if scaled >= LINEAR_SCALE as f32 {
        LINEAR_SCALE
    } else {
        scaled as u32
    }
}
