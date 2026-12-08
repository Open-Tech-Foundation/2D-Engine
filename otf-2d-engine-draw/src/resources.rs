//! What a drawing refers to but does not hold (Doc 05 D5).

use core::fmt;

use otf_2d_engine_scene::ImageRef;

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

/// What [`build`](crate::build) may look things up in. Fonts join with text
/// boxes (DA.4).
#[derive(Clone, Copy, Default)]
pub struct Resources<'a> {
    /// The images `Image` steps name. Without it, an `Image` step is an
    /// error.
    pub images: Option<&'a dyn ImageSizes>,
}

impl<'a> Resources<'a> {
    /// Nothing to look up: enough for a drawing without images.
    pub const NONE: Resources<'static> = Resources { images: None };

    /// With these images.
    pub fn images(images: &'a dyn ImageSizes) -> Resources<'a> {
        Resources {
            images: Some(images),
        }
    }

    pub(crate) fn image_size(&self, image: ImageRef) -> Option<(u32, u32)> {
        self.images?.size(image)
    }
}

impl fmt::Debug for Resources<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resources")
            .field("images", &self.images.map(|_| ".."))
            .finish()
    }
}
