//! Compositing.
//!
//! v1 supports `src-over` and group opacity (Doc 01 §4, stage 7). The full
//! Porter-Duff set and the separable blend modes land in M6; [`BlendMode`] is
//! `#[non_exhaustive]` so they can be added without a breaking change, and
//! nothing here accepts a mode it cannot execute.

use crate::color::Color;

/// How a source is combined with its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BlendMode {
    /// Source over destination — the ordinary painter's model.
    #[default]
    SrcOver,
}

/// Composites premultiplied `src` over premultiplied `dst`.
///
/// Both must be in the same colour space; converting per pixel in the fine
/// loop is not affordable, so stage 2 normalises paints to the target space
/// instead.
#[inline]
pub fn src_over_premul(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    let inv_a = 1.0 - src[3];
    [
        src[0] + dst[0] * inv_a,
        src[1] + dst[1] * inv_a,
        src[2] + dst[2] * inv_a,
        src[3] + dst[3] * inv_a,
    ]
}

/// [`src_over_premul`] for [`Color`], converting `src` into `dst`'s space.
pub fn src_over(src: Color, dst: Color) -> Color {
    let src = src.convert_to(dst.space);
    let [r, g, b, a] = src_over_premul(src.to_premul(), dst.to_premul());
    Color::from_premul_f32(r, g, b, a, dst.space)
}

/// Applies coverage to a premultiplied source. Coverage scales all four
/// channels because the source is premultiplied — this is the operation the
/// fine rasterizer performs per pixel.
#[inline]
pub fn apply_coverage(src: [f32; 4], coverage: f32) -> [f32; 4] {
    [
        src[0] * coverage,
        src[1] * coverage,
        src[2] * coverage,
        src[3] * coverage,
    ]
}

/// Where colours mix when they are composited (D-100): the space in which
/// a scene's fills, coverage, layer opacity, images and shadows blend.
///
/// The engine's model is linear light (Doc 01 §7, D-31), and that is the
/// default. CSS, Canvas 2D and PDF specify compositing in gamma-encoded
/// sRGB instead, so content from them declares [`BlendSpace::Srgb`] to
/// render as their specifications and browsers do: 60% white over black is
/// 203 in linear light and 153 in sRGB. Gradient interpolation is the
/// paint's, not the blend's, and is the same in both (D-71).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BlendSpace {
    /// Linear light: physically correct mixing. The default.
    #[default]
    LinearLight = 0,
    /// Gamma-encoded sRGB, as CSS, Canvas 2D and PDF specify.
    Srgb = 1,
}

impl BlendSpace {
    /// The space a stored byte names, if any.
    pub const fn from_u8(value: u8) -> Option<BlendSpace> {
        match value {
            0 => Some(BlendSpace::LinearLight),
            1 => Some(BlendSpace::Srgb),
            _ => None,
        }
    }

    /// `color` in sRGB primaries, premultiplied, as this space blends it:
    /// linear for [`BlendSpace::LinearLight`], encoded for
    /// [`BlendSpace::Srgb`]. Values outside `0..=1` are kept (D-87).
    pub fn premul(self, color: Color) -> [f32; 4] {
        let premul = color.convert_to(crate::ColorSpace::Srgb).to_premul();
        self.from_linear_premul(premul)
    }

    /// A linear premultiplied value in this space.
    #[inline]
    pub fn from_linear_premul(self, premul: [f32; 4]) -> [f32; 4] {
        match self {
            BlendSpace::LinearLight => premul,
            BlendSpace::Srgb => map_straight(premul, crate::linear_to_srgb),
        }
    }

    /// A premultiplied value in this space as linear light.
    #[inline]
    pub fn to_linear_premul(self, premul: [f32; 4]) -> [f32; 4] {
        match self {
            BlendSpace::LinearLight => premul,
            BlendSpace::Srgb => map_straight(premul, crate::srgb_to_linear),
        }
    }
}

/// Applies `f` to the colour channels of a premultiplied value with its
/// alpha divided out, then multiplies alpha back in.
#[inline]
fn map_straight(premul: [f32; 4], f: fn(f32) -> f32) -> [f32; 4] {
    let a = premul[3];
    if a.is_nan() || a <= 0.0 {
        return [0.0; 4];
    }
    [
        f(premul[0] / a) * a,
        f(premul[1] / a) * a,
        f(premul[2] / a) * a,
        a,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{linear_to_srgb, srgb_to_linear};

    #[test]
    fn linear_light_is_the_default_and_round_trips_in_one_byte() {
        assert_eq!(BlendSpace::default(), BlendSpace::LinearLight);
        for space in [BlendSpace::LinearLight, BlendSpace::Srgb] {
            assert_eq!(BlendSpace::from_u8(space as u8), Some(space));
        }
        assert_eq!(BlendSpace::from_u8(2), None);
    }

    #[test]
    fn srgb_premultiplies_the_encoded_value() {
        let color = Color::from_srgb8(255, 128, 0, 153);
        let a = 153.0 / 255.0;
        let srgb = BlendSpace::Srgb.premul(color);
        let expected = [a, 128.0 / 255.0 * a, 0.0, a];
        for (got, want) in srgb.iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{srgb:?}");
        }
        let linear = BlendSpace::LinearLight.premul(color);
        assert!((linear[1] - srgb_to_linear(128.0 / 255.0) * a).abs() < 1e-6);
        // Each space's values back to linear light agree.
        let back = BlendSpace::Srgb.to_linear_premul(srgb);
        for (got, want) in back.iter().zip(linear) {
            assert!((got - want).abs() < 1e-6, "{back:?} vs {linear:?}");
        }
        assert_eq!(BlendSpace::LinearLight.to_linear_premul(linear), linear);
    }

    #[test]
    fn extended_values_survive_and_nothing_divides_by_zero() {
        // A wide-gamut component outside 0..=1 keeps its sign (D-87).
        let premul = [-0.1f32 * 0.5, 1.2 * 0.5, 0.25, 0.5];
        let there = BlendSpace::Srgb.from_linear_premul(premul);
        assert!(there[0] < 0.0 && there[1] > 0.5, "{there:?}");
        assert!((there[0] / 0.5 - linear_to_srgb(-0.1)).abs() < 1e-6);
        let back = BlendSpace::Srgb.to_linear_premul(there);
        for (got, want) in back.iter().zip(premul) {
            assert!((got - want).abs() < 1e-5, "{back:?}");
        }
        for alpha in [0.0, -1.0, f32::NAN] {
            let none = BlendSpace::Srgb.from_linear_premul([0.3, 0.3, 0.3, alpha]);
            assert_eq!(none[..3], [0.0; 3], "alpha {alpha}");
        }
    }
}
