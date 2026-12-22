//! Compositing.
//!
//! Source-over with the sixteen blend modes of the W3C's Compositing and
//! Blending Level 1 (D-103), which are PDF's too. The other Porter-Duff
//! operators are later work; [`BlendMode`] is `#[non_exhaustive]` so they
//! can be added without a breaking change.

use crate::color::Color;

/// How a source is combined with its destination: source-over, with the
/// source's colour first mixed with the backdrop's by one of the modes of
/// CSS `mix-blend-mode` and PDF `BM`.
///
/// The mixing happens where both are present; where the backdrop is
/// transparent the source keeps its own colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
#[non_exhaustive]
pub enum BlendMode {
    /// Source over destination — the ordinary painter's model. CSS and PDF
    /// call it `normal`.
    #[default]
    SrcOver = 0,
    /// The product of the two: never lighter than either.
    Multiply = 1,
    /// The product of their complements: never darker than either.
    Screen = 2,
    /// Multiply or screen, by how dark the backdrop is.
    Overlay = 3,
    /// The darker of the two, channel by channel.
    Darken = 4,
    /// The lighter of the two, channel by channel.
    Lighten = 5,
    /// Brightens the backdrop to reflect the source.
    ColorDodge = 6,
    /// Darkens the backdrop to reflect the source.
    ColorBurn = 7,
    /// Multiply or screen, by how dark the source is.
    HardLight = 8,
    /// Darkens or lightens, by how dark the source is, softly.
    SoftLight = 9,
    /// The darker subtracted from the lighter.
    Difference = 10,
    /// Like difference, with less contrast.
    Exclusion = 11,
    /// The source's hue with the backdrop's saturation and luminosity.
    Hue = 12,
    /// The source's saturation with the backdrop's hue and luminosity.
    Saturation = 13,
    /// The source's hue and saturation with the backdrop's luminosity.
    Color = 14,
    /// The source's luminosity with the backdrop's hue and saturation.
    Luminosity = 15,
}

impl BlendMode {
    /// Every mode, in discriminant order.
    pub const ALL: [BlendMode; 16] = [
        BlendMode::SrcOver,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    /// The mode a stored value names, if any.
    pub const fn from_u32(value: u32) -> Option<BlendMode> {
        if (value as usize) < BlendMode::ALL.len() {
            Some(BlendMode::ALL[value as usize])
        } else {
            None
        }
    }

    /// The mode's name in CSS `mix-blend-mode`.
    pub const fn css_name(self) -> &'static str {
        match self {
            BlendMode::SrcOver => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::ColorDodge => "color-dodge",
            BlendMode::ColorBurn => "color-burn",
            BlendMode::HardLight => "hard-light",
            BlendMode::SoftLight => "soft-light",
            BlendMode::Difference => "difference",
            BlendMode::Exclusion => "exclusion",
            BlendMode::Hue => "hue",
            BlendMode::Saturation => "saturation",
            BlendMode::Color => "color",
            BlendMode::Luminosity => "luminosity",
        }
    }

    /// `B(Cb, Cs)`: the backdrop's and the source's colours mixed, both
    /// straight (not premultiplied). The formulas are defined on `0..=1`,
    /// so components outside it (D-87) are clamped first, except in
    /// source-over, which is the source as it is.
    pub fn mix(self, backdrop: [f32; 3], source: [f32; 3]) -> [f32; 3] {
        if self == BlendMode::SrcOver {
            return source;
        }
        // Written so NaN becomes 0.
        let unit = |v: f32| if v > 0.0 { v.min(1.0) } else { 0.0 };
        let (cb, cs) = (backdrop.map(unit), source.map(unit));
        let separable =
            |f: fn(f32, f32) -> f32| -> [f32; 3] { core::array::from_fn(|c| f(cb[c], cs[c])) };
        match self {
            BlendMode::SrcOver => cs,
            BlendMode::Multiply => separable(multiply),
            BlendMode::Screen => separable(screen),
            BlendMode::Overlay => separable(|b, s| hard_light(s, b)),
            BlendMode::Darken => separable(f32::min),
            BlendMode::Lighten => separable(f32::max),
            BlendMode::ColorDodge => separable(|b, s| {
                if b == 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }),
            BlendMode::ColorBurn => separable(|b, s| {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }),
            BlendMode::HardLight => separable(hard_light),
            BlendMode::SoftLight => separable(|b, s| {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let d = if b <= 0.25 {
                        ((16.0 * b - 12.0) * b + 4.0) * b
                    } else {
                        b.sqrt()
                    };
                    b + (2.0 * s - 1.0) * (d - b)
                }
            }),
            BlendMode::Difference => separable(|b, s| (b - s).abs()),
            BlendMode::Exclusion => separable(|b, s| b + s - 2.0 * b * s),
            BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
            BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
            BlendMode::Color => set_lum(cs, lum(cb)),
            BlendMode::Luminosity => set_lum(cb, lum(cs)),
        }
    }

    /// The premultiplied `src` as it is painted over premultiplied
    /// `backdrop`: its colour mixed with the backdrop's by as much as the
    /// backdrop is there, `(1 − αb)·cs + αs·αb·B(Cb, Cs)`. Painting the
    /// result source-over completes the blend.
    #[inline]
    pub fn over_backdrop(self, src: [f32; 4], backdrop: [f32; 4]) -> [f32; 4] {
        let (sa, ba) = (src[3], backdrop[3]);
        if self == BlendMode::SrcOver || !(sa > 0.0 && ba > 0.0) {
            return src;
        }
        let straight = |p: [f32; 4]| [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        let mixed = self.mix(straight(backdrop), straight(src));
        let mut out = src;
        for c in 0..3 {
            out[c] = src[c] * (1.0 - ba) + sa * ba * mixed[c];
        }
        out
    }
}

fn multiply(b: f32, s: f32) -> f32 {
    b * s
}

fn screen(b: f32, s: f32) -> f32 {
    b + s - b * s
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        multiply(b, 2.0 * s)
    } else {
        screen(b, 2.0 * s - 1.0)
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        for v in &mut out {
            *v = l + (*v - l) * l / (l - n);
        }
    }
    if x > 1.0 {
        for v in &mut out {
            *v = l + (*v - l) * (1.0 - l) / (x - l);
        }
    }
    out
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    // The spec's Cmax, Cmid, Cmin by index.
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let [min, mid, max] = order;
    let mut out = [0.0; 3];
    if c[max] > c[min] {
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
    }
    out
}

/// Composites premultiplied `src` over premultiplied `dst` with `mode`, in
/// whatever space both are in.
#[inline]
pub fn blend_premul(mode: BlendMode, src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    src_over_premul(mode.over_backdrop(src, dst), dst)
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
    fn modes_round_trip_and_have_distinct_names() {
        for (value, mode) in BlendMode::ALL.into_iter().enumerate() {
            assert_eq!(mode as usize, value);
            assert_eq!(BlendMode::from_u32(value as u32), Some(mode));
            let same = BlendMode::ALL
                .iter()
                .filter(|m| m.css_name() == mode.css_name());
            assert_eq!(same.count(), 1);
        }
        assert_eq!(BlendMode::from_u32(16), None);
        assert_eq!(BlendMode::from_u32(u32::MAX), None);
    }

    /// Each formula on one pair, worked out by hand from the specification:
    /// backdrop (0.2, 0.6, 0.8), source (0.6, 0.4, 0.1).
    #[test]
    fn every_mode_follows_its_formula() {
        let (b, s) = ([0.2, 0.6, 0.8], [0.6, 0.4, 0.1]);
        let soft_green = 0.6 - 0.2 * 0.6 * 0.4;
        let soft_blue = 0.8 - 0.8 * 0.8 * 0.2;
        let d = ((16.0 * 0.2 - 12.0) * 0.2 + 4.0) * 0.2;
        let expected = [
            (BlendMode::SrcOver, s),
            (BlendMode::Multiply, [0.12, 0.24, 0.08]),
            (BlendMode::Screen, [0.68, 0.76, 0.82]),
            (BlendMode::Overlay, [0.24, 0.52, 0.64]),
            (BlendMode::Darken, [0.2, 0.4, 0.1]),
            (BlendMode::Lighten, [0.6, 0.6, 0.8]),
            (BlendMode::ColorDodge, [0.5, 1.0, 0.8 / 0.9]),
            (BlendMode::ColorBurn, [0.0, 0.0, 0.0]),
            (BlendMode::HardLight, [0.36, 0.48, 0.16]),
            (
                BlendMode::SoftLight,
                [0.2 + 0.2 * (d - 0.2), soft_green, soft_blue],
            ),
            (BlendMode::Difference, [0.4, 0.2, 0.7]),
            (BlendMode::Exclusion, [0.56, 0.52, 0.74]),
        ];
        for (mode, want) in expected {
            let got = mode.mix(b, s);
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() < 1e-5, "{mode:?}: {got:?}");
            }
        }
        // The other four keep the luminosity the specification says.
        for (mode, of) in [
            (BlendMode::Hue, b),
            (BlendMode::Saturation, b),
            (BlendMode::Color, b),
            (BlendMode::Luminosity, s),
        ] {
            let got = mode.mix(b, s);
            assert!((lum(got) - lum(of)).abs() < 1e-5, "{mode:?}: {got:?}");
            assert_ne!(got, b, "{mode:?}");
        }
        // Hue and colour take the source's order of channels: red highest.
        for mode in [BlendMode::Hue, BlendMode::Color] {
            let got = mode.mix(b, s);
            assert!(got[0] > got[1] && got[1] > got[2], "{mode:?}: {got:?}");
        }
    }

    #[test]
    fn a_blend_stays_in_range_and_finite_whatever_it_is_given() {
        let values = [f32::NAN, f32::INFINITY, -0.4, 0.0, 0.25, 0.5, 1.0, 1.7];
        for mode in BlendMode::ALL.into_iter().skip(1) {
            for b in values {
                for s in values {
                    let got = mode.mix([b, 0.3, 1.0], [0.0, s, b]);
                    assert!(
                        got.iter().all(|v| (-1e-5..=1.00001).contains(v)),
                        "{mode:?} {b} {s}: {got:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn where_either_side_is_absent_the_other_is_kept() {
        let (color, none) = ([0.1, 0.2, 0.3, 0.5], [0.0; 4]);
        for mode in BlendMode::ALL {
            assert_eq!(blend_premul(mode, color, none), color, "{mode:?}");
            assert_eq!(blend_premul(mode, none, color), color, "{mode:?}");
        }
    }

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
