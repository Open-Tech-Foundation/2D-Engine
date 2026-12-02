//! Print colours: device CMYK, and how it becomes RGB when rasterizing.
//!
//! The engine carries CMYK as the producer gave it, so a print PDF made from a
//! scene keeps its separations (D-64). It never composites in CMYK: the raster
//! path converts a CMYK colour to RGB at the moment it evaluates the paint,
//! either with the naive formula or through a table the caller built — `otf-pdf`
//! builds one from a document's output-intent ICC profile (D-67). The engine
//! only interpolates the table; it does not read ICC profiles.

use core::fmt;

use crate::color::Color;
use crate::space::ColorSpace;
use crate::srgb::srgb_to_linear;

/// Device CMYK: components in `0..=1`, straight (not premultiplied) alpha.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cmyk {
    pub c: f32,
    pub m: f32,
    pub y: f32,
    pub k: f32,
    /// Opacity in `0..=1`.
    pub a: f32,
}

impl Cmyk {
    /// An opaque CMYK colour.
    pub const fn new(c: f32, m: f32, y: f32, k: f32) -> Cmyk {
        Cmyk { c, m, y, k, a: 1.0 }
    }

    /// The same colour at opacity `a`.
    pub const fn with_alpha(self, a: f32) -> Cmyk {
        Cmyk { a, ..self }
    }

    /// True when every component, alpha included, is in `0..=1`. `NaN` is not.
    pub fn is_valid(&self) -> bool {
        [self.c, self.m, self.y, self.k, self.a]
            .iter()
            .all(|v| (0.0..=1.0).contains(v))
    }

    /// The naive conversion into sRGB: `R = (1 − C)(1 − K)` and likewise for
    /// green and blue, as gamma-encoded sRGB.
    ///
    /// What PDF viewers do for `DeviceCMYK` without an output intent, and so
    /// what the engine does without a [`CmykConversion`].
    pub fn to_srgb_naive(self) -> Color {
        let ink = |v: f32| srgb_to_linear((1.0 - v) * (1.0 - self.k));
        Color::from_rgba_f32(ink(self.c), ink(self.m), ink(self.y), self.a)
    }
}

/// A colour a process — not a spot — prints with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProcessColor {
    Rgb(Color),
    Cmyk(Cmyk),
}

impl From<Color> for ProcessColor {
    fn from(color: Color) -> ProcessColor {
        ProcessColor::Rgb(color)
    }
}

impl From<Cmyk> for ProcessColor {
    fn from(cmyk: Cmyk) -> ProcessColor {
        ProcessColor::Cmyk(cmyk)
    }
}

impl ProcessColor {
    /// The colour as RGB for rasterizing: an RGB colour as it is, CMYK
    /// through `table`, or the naive formula without one.
    pub fn to_rgb(self, table: Option<&CmykConversion<'_>>) -> Color {
        match self {
            ProcessColor::Rgb(color) => color,
            ProcessColor::Cmyk(cmyk) => match table {
                Some(table) => table.convert(cmyk),
                None => cmyk.to_srgb_naive(),
            },
        }
    }
}

/// A caller-built CMYK → RGB conversion (D-67).
///
/// A 4-D grid over C, M, Y and K, sampled at `grid` evenly spaced points per
/// axis from 0 to 1, each entry a linear-light RGB triple in `space`. Entries
/// are laid out with K varying fastest, then Y, M and C:
/// `table[((c·grid + m)·grid + y)·grid + k]`. Between grid points the
/// engine interpolates linearly along all four axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CmykConversion<'t> {
    pub grid: u8,
    pub space: ColorSpace,
    pub table: &'t [[f32; 3]],
}

/// Why a [`CmykConversion`] cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CmykTableError {
    /// Fewer than two points per axis: nothing to interpolate between.
    GridTooSmall { grid: u8 },
    /// The table is not `grid⁴` entries long.
    WrongLength { expected: usize, found: usize },
    /// An entry is `NaN` or infinite.
    NonFinite { index: usize },
}

impl fmt::Display for CmykTableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridTooSmall { grid } => {
                write!(f, "CMYK table grid of {grid} has nothing to interpolate")
            }
            Self::WrongLength { expected, found } => {
                write!(
                    f,
                    "CMYK table has {found} entries, its grid needs {expected}"
                )
            }
            Self::NonFinite { index } => write!(f, "CMYK table entry {index} is not finite"),
        }
    }
}

impl core::error::Error for CmykTableError {}

impl CmykConversion<'_> {
    /// Checks the table can be interpolated. A renderer calls this before it
    /// draws anything, so a bad table is an error, never a panic or a wrong
    /// colour mid-frame (I-8).
    pub fn validate(&self) -> Result<(), CmykTableError> {
        if self.grid < 2 {
            return Err(CmykTableError::GridTooSmall { grid: self.grid });
        }
        let expected = (self.grid as usize).pow(4);
        if self.table.len() != expected {
            return Err(CmykTableError::WrongLength {
                expected,
                found: self.table.len(),
            });
        }
        if let Some(index) = self
            .table
            .iter()
            .position(|rgb| rgb.iter().any(|v| !v.is_finite()))
        {
            return Err(CmykTableError::NonFinite { index });
        }
        Ok(())
    }

    /// Converts through the table. A table that does not
    /// [validate](Self::validate) gives transparent black rather than
    /// indexing out of bounds.
    pub fn convert(&self, cmyk: Cmyk) -> Color {
        if self.validate().is_err() {
            return Color::TRANSPARENT;
        }
        let n = self.grid as usize;
        let last = (n - 1) as f32;
        // Each axis: the cell below and how far into it, clamped to the grid.
        let axis = |v: f32| {
            let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) } * last;
            let i = (v as usize).min(n - 2);
            (i, v - i as f32)
        };
        let [(ci, cf), (mi, mf), (yi, yf), (ki, kf)] =
            [axis(cmyk.c), axis(cmyk.m), axis(cmyk.y), axis(cmyk.k)];

        let mut rgb = [0.0f32; 3];
        for corner in 0..16usize {
            let pick = |bit: usize, i: usize, f: f32| {
                if corner & bit != 0 {
                    (i + 1, f)
                } else {
                    (i, 1.0 - f)
                }
            };
            let (c, wc) = pick(8, ci, cf);
            let (m, wm) = pick(4, mi, mf);
            let (y, wy) = pick(2, yi, yf);
            let (k, wk) = pick(1, ki, kf);
            let weight = wc * wm * wy * wk;
            if weight == 0.0 {
                continue;
            }
            let entry = self.table[((c * n + m) * n + y) * n + k];
            for (out, v) in rgb.iter_mut().zip(entry) {
                *out += v * weight;
            }
        }
        let a = if cmyk.a.is_nan() {
            0.0
        } else {
            cmyk.a.clamp(0.0, 1.0)
        };
        Color::from_rgba_f32_in(rgb[0], rgb[1], rgb[2], a, self.space)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// A table sampling `f` at every grid point.
    fn table(grid: u8, f: impl Fn([f32; 4]) -> [f32; 3]) -> Vec<[f32; 3]> {
        let n = grid as usize;
        let at = |i: usize| i as f32 / (n - 1) as f32;
        let mut out = Vec::with_capacity(n.pow(4));
        for c in 0..n {
            for m in 0..n {
                for y in 0..n {
                    for k in 0..n {
                        out.push(f([at(c), at(m), at(y), at(k)]));
                    }
                }
            }
        }
        out
    }

    fn naive([c, m, y, k]: [f32; 4]) -> [f32; 3] {
        let ink = |v: f32| srgb_to_linear((1.0 - v) * (1.0 - k));
        [ink(c), ink(m), ink(y)]
    }

    #[test]
    fn the_naive_formula_hits_its_anchors() {
        assert_eq!(Cmyk::new(0.0, 0.0, 0.0, 0.0).to_srgb_naive(), Color::WHITE);
        assert_eq!(Cmyk::new(0.0, 0.0, 0.0, 1.0).to_srgb_naive(), Color::BLACK);
        let cyan = Cmyk::new(1.0, 0.0, 0.0, 0.0).to_srgb_naive();
        assert_eq!([cyan.r, cyan.g, cyan.b, cyan.a], [0.0, 1.0, 1.0, 1.0]);
        // Alpha premultiplies like any colour.
        let half = Cmyk::new(0.0, 0.0, 0.0, 0.0)
            .with_alpha(0.5)
            .to_srgb_naive();
        assert_eq!([half.r, half.a], [0.5, 0.5]);
    }

    #[test]
    fn a_table_of_the_naive_formula_matches_it_on_the_grid() {
        let data = table(5, naive);
        let conversion = CmykConversion {
            grid: 5,
            space: ColorSpace::Srgb,
            table: &data,
        };
        conversion.validate().unwrap();
        for c in [0.0, 0.25, 0.5, 1.0] {
            for k in [0.0, 0.75, 1.0] {
                let cmyk = Cmyk::new(c, 0.5, 0.25, k);
                assert_eq!(conversion.convert(cmyk), cmyk.to_srgb_naive(), "{cmyk:?}");
            }
        }
    }

    #[test]
    fn between_grid_points_the_table_interpolates_linearly() {
        // A table linear in every axis is reproduced exactly anywhere.
        let data = table(3, |[c, m, y, k]| [c, 0.5 * m + 0.25 * k, y * 0.75]);
        let conversion = CmykConversion {
            grid: 3,
            space: ColorSpace::DisplayP3,
            table: &data,
        };
        let out = conversion.convert(Cmyk::new(0.3, 0.9, 0.6, 0.2));
        assert!((out.r - 0.3).abs() < 1e-6);
        assert!((out.g - (0.45 + 0.05)).abs() < 1e-6);
        assert!((out.b - 0.45).abs() < 1e-6);
        assert_eq!(out.space, ColorSpace::DisplayP3);
        // Out-of-range input clamps to the grid.
        assert_eq!(
            conversion.convert(Cmyk::new(2.0, -1.0, f32::NAN, 1.0)),
            conversion.convert(Cmyk::new(1.0, 0.0, 0.0, 1.0))
        );
    }

    #[test]
    fn malformed_tables_are_reported() {
        let good = table(2, naive);
        let check = |grid, table: &[[f32; 3]]| {
            CmykConversion {
                grid,
                space: ColorSpace::Srgb,
                table,
            }
            .validate()
        };
        assert_eq!(check(2, &good), Ok(()));
        assert_eq!(
            check(1, &good[..1]),
            Err(CmykTableError::GridTooSmall { grid: 1 })
        );
        assert_eq!(
            check(3, &good),
            Err(CmykTableError::WrongLength {
                expected: 81,
                found: 16
            })
        );
        let mut bad = good.clone();
        bad[9][1] = f32::INFINITY;
        assert_eq!(check(2, &bad), Err(CmykTableError::NonFinite { index: 9 }));
        // An unvalidated bad table converts to transparent, not a panic.
        let conversion = CmykConversion {
            grid: 3,
            space: ColorSpace::Srgb,
            table: &good,
        };
        assert_eq!(
            conversion.convert(Cmyk::new(0.5, 0.5, 0.5, 0.5)),
            Color::TRANSPARENT
        );
    }

    #[test]
    fn component_validity_rejects_out_of_range_and_nan() {
        assert!(Cmyk::new(0.0, 1.0, 0.5, 0.0).is_valid());
        assert!(!Cmyk::new(1.01, 0.0, 0.0, 0.0).is_valid());
        assert!(!Cmyk::new(0.0, -0.1, 0.0, 0.0).is_valid());
        assert!(!Cmyk::new(0.0, 0.0, f32::NAN, 0.0).is_valid());
        assert!(!Cmyk::new(0.0, 0.0, 0.0, 0.0).with_alpha(1.5).is_valid());
    }
}
