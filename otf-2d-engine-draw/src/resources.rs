//! What a drawing refers to but does not hold (Doc 05 D5).

use core::fmt;

use otf_2d_engine_scene::ImageRef;
use otf_fonts_core::Collection;

/// The pixel size of each image in the caller's registry.
///
/// Fitting an image into its box needs only its size; the pixels go to the
/// renderer, never through this crate. Implemented for a list of sizes
/// indexed by `ImageRef`, and for any `Fn(ImageRef) -> Option<(u32, u32)>`,
/// so a registry can answer for itself.
pub trait ImageSizes {
    /// `(width, height)` in pixels, or `None` if there is no such image.
    fn size(&self, image: ImageRef) -> Option<(u32, u32)>;
}

impl ImageSizes for [(u32, u32)] {
    fn size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self.get(image.get()?).copied()
    }
}

impl<const N: usize> ImageSizes for [(u32, u32); N] {
    fn size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self.as_slice().size(image)
    }
}

impl ImageSizes for Vec<(u32, u32)> {
    fn size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self.as_slice().size(image)
    }
}

impl<F: Fn(ImageRef) -> Option<(u32, u32)>> ImageSizes for F {
    fn size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self(image)
    }
}

/// What [`build`](crate::build) may look things up in.
#[derive(Clone, Copy, Default)]
pub struct Resources<'a> {
    /// The images `Image` steps name. Without it, an `Image` step is an
    /// error.
    pub images: Option<&'a dyn ImageSizes>,
    /// The fonts `Text` steps choose from, with CSS font matching and
    /// fallback. Without it, a `Text` step is an error.
    ///
    /// A glyph run names its face by its place in the collection:
    /// `FontRef::new(i)` is `FaceId(i)`. Render or write the scene with this
    /// same collection (`RenderParams::fonts = Some(&collection)` on the CPU
    /// renderer, `SvgOptions::with_fonts(&collection)` for SVG), which read
    /// faces by that rule. The scene also records which face each handle
    /// is (D-97), so the renderer and the writer refuse other fonts, or
    /// these in another order, with `FontMismatch`.
    pub fonts: Option<&'a Collection>,
}

impl<'a> Resources<'a> {
    /// Nothing to look up: enough for a drawing without images or text.
    pub const NONE: Resources<'static> = Resources {
        images: None,
        fonts: None,
    };

    /// With these images.
    pub fn images(images: &'a dyn ImageSizes) -> Resources<'a> {
        Resources {
            images: Some(images),
            fonts: None,
        }
    }

    /// With these fonts.
    pub fn fonts(fonts: &'a Collection) -> Resources<'a> {
        Resources {
            images: None,
            fonts: Some(fonts),
        }
    }

    /// These resources, with these images as well.
    #[must_use]
    pub fn with_images(mut self, images: &'a dyn ImageSizes) -> Resources<'a> {
        self.images = Some(images);
        self
    }

    /// These resources, with these fonts as well.
    #[must_use]
    pub fn with_fonts(mut self, fonts: &'a Collection) -> Resources<'a> {
        self.fonts = Some(fonts);
        self
    }

    pub(crate) fn image_size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self.images?.size(image)
    }
}

impl fmt::Debug for Resources<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resources")
            .field("images", &self.images.map(|_| ".."))
            .field("fonts", &self.fonts.map(Collection::len))
            .finish()
    }
}
