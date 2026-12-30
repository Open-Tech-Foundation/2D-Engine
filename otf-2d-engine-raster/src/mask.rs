//! Coverage masks for non-rectangular clips (T3.5).
//!
//! A rectangular clip never reaches here: it is folded into the geometry
//! before binning, so its edges are antialiased by the same coverage the fill
//! computes and stage 6 never hears of it. Every other clip becomes a mask —
//! one byte of coverage per pixel over the clip's bounding rectangle — that
//! stage 6 multiplies into each draw's own coverage.
//!
//! # Built from strips
//!
//! A clip path is rasterized by the same stages 3–5 as a fill, so a mask edge
//! is exactly as antialiased as a filled edge would be, and nested clips
//! intersect by multiplying their coverages, pixel by pixel. The arithmetic
//! is integer and rounds the same way everywhere, so a mask is a pure
//! function of its paths and the result cannot depend on threads or SIMD.
//!
//! # Reused, not allocated
//!
//! The mask owns its buffers and keeps them across draws and frames; a
//! steady-state frame grows nothing (I-9).

use alloc::vec::Vec;

use crate::strips::{StripKind, Strips};

/// One byte of clip coverage per pixel, over a rectangle of the target.
#[derive(Debug, Default, Clone)]
pub struct CoverageMask {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    data: Vec<u8>,
    /// One path's coverage, before it is multiplied in.
    scratch: Vec<u8>,
}

impl CoverageMask {
    pub fn new() -> CoverageMask {
        CoverageMask::default()
    }

    /// Starts a mask over the `width × height` pixels from `(x, y)`, fully
    /// open: every pixel lets everything through until a path is
    /// intersected.
    pub fn reset(&mut self, x: u32, y: u32, width: u32, height: u32) {
        self.x = x;
        self.y = y;
        self.width = width;
        self.height = height;
        let len = width as usize * height as usize;
        self.data.clear();
        self.data.resize(len, 255);
    }

    /// Narrows the mask to what `strips` cover: the clip path they were
    /// rasterized from is intersected with every path before it.
    ///
    /// Coverage outside the mask's rectangle is ignored, and pixels inside it
    /// that the strips do not reach are closed.
    pub fn intersect(&mut self, strips: &Strips<'_>) {
        let len = self.data.len();
        self.scratch.clear();
        self.scratch.resize(len, 0);
        let band_height = strips.geometry().height as u32;
        let (x0, y0) = (self.x, self.y);
        let (x1, y1) = (x0 + self.width, y0 + self.height);
        let width = self.width as usize;

        for strip in strips.strips() {
            let alphas = strips.strip_alphas(strip);
            let first = strip.x.max(x0);
            let last = (strip.x + strip.width).min(x1);
            if first >= last {
                continue;
            }
            for row in 0..strip.rows as u32 {
                let y = strip.band * band_height + row;
                if y < y0 || y >= y1 {
                    continue;
                }
                let line = (y - y0) as usize * width;
                for x in first..last {
                    let alpha = match strip.kind {
                        StripKind::Uniform { .. } => alphas.get(row as usize),
                        StripKind::Alpha { .. } => {
                            alphas.get(row as usize * strip.width as usize + (x - strip.x) as usize)
                        }
                    };
                    if let Some(&alpha) = alpha {
                        self.scratch[line + (x - x0) as usize] = alpha;
                    }
                }
            }
        }

        for (open, &path) in self.data.iter_mut().zip(&self.scratch) {
            *open = mul_coverage(*open, path);
        }
    }

    /// The coverage at pixel `(x, y)`; closed outside the mask's rectangle.
    #[inline]
    pub fn at(&self, x: u32, y: u32) -> u8 {
        if x < self.x || y < self.y {
            return 0;
        }
        let (dx, dy) = (x - self.x, y - self.y);
        if dx >= self.width || dy >= self.height {
            return 0;
        }
        self.data[dy as usize * self.width as usize + dx as usize]
    }

    /// Multiplies this mask's coverage of the pixels from `(x, y)` rightwards
    /// into `coverage`: [`CoverageMask::at`] for each.
    #[inline]
    pub(crate) fn apply(&self, x: u32, y: u32, coverage: &mut [u8]) {
        let end = x as usize + coverage.len();
        // The part of the pixels the mask's rectangle holds.
        let (left, right) = (self.x as usize, self.x as usize + self.width as usize);
        let first = (x as usize).max(left);
        let last = end.min(right);
        if y < self.y || y - self.y >= self.height || first >= last {
            coverage.fill(0);
            return;
        }
        let line = (y - self.y) as usize * self.width as usize;
        let open = &self.data[line + first - left..line + last - left];
        let start = first - x as usize;
        let inside = start + open.len();
        coverage[..start].fill(0);
        coverage[inside..].fill(0);
        for (coverage, &open) in coverage[start..inside].iter_mut().zip(open) {
            *coverage = mul_coverage(*coverage, open);
        }
    }

    /// The rectangle covered, as `(x, y, width, height)` in pixels.
    pub fn rect(&self) -> (u32, u32, u32, u32) {
        (self.x, self.y, self.width, self.height)
    }

    /// Bytes held across frames.
    pub fn memory_usage(&self) -> usize {
        self.data.capacity() + self.scratch.capacity()
    }
}

/// `a × b / 255`, rounded to nearest: two coverages applied one after the
/// other. Exact at the ends — 255 is the identity and 0 annihilates.
#[inline]
pub(crate) fn mul_coverage(a: u8, b: u8) -> u8 {
    let product = a as u32 * b as u32 + 128;
    ((product + (product >> 8)) >> 8) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_multiplies_with_exact_ends_and_rounding() {
        for a in 0..=255u32 {
            for b in 0..=255u32 {
                let exact = (a * b) as f64 / 255.0;
                let got = mul_coverage(a as u8, b as u8) as f64;
                assert!((got - exact).abs() <= 0.5, "{a} × {b}: {got} vs {exact}");
            }
            assert_eq!(mul_coverage(a as u8, 255), a as u8);
            assert_eq!(mul_coverage(a as u8, 0), 0);
        }
    }

    #[test]
    fn outside_the_rectangle_is_closed_and_a_fresh_mask_is_open() {
        let mut mask = CoverageMask::new();
        mask.reset(10, 20, 4, 3);
        assert_eq!(mask.at(10, 20), 255);
        assert_eq!(mask.at(13, 22), 255);
        assert_eq!(mask.at(9, 20), 0);
        assert_eq!(mask.at(14, 20), 0);
        assert_eq!(mask.at(10, 23), 0);
        assert_eq!(mask.at(10, 19), 0);
    }

    #[test]
    fn a_row_of_the_mask_is_its_pixels_one_by_one() {
        let mut mask = CoverageMask::new();
        mask.reset(10, 20, 7, 3);
        for (i, open) in mask.data.iter_mut().enumerate() {
            *open = (i * 12) as u8;
        }
        for y in 18..25 {
            for x in 0..20 {
                for len in 0..20usize {
                    let before: Vec<u8> = (0..len).map(|i| 255 - (i * 9) as u8).collect();
                    let mut row = before.clone();
                    mask.apply(x, y, &mut row);
                    for (i, (&got, &was)) in row.iter().zip(&before).enumerate() {
                        let expected = mul_coverage(was, mask.at(x + i as u32, y));
                        assert_eq!(got, expected, "({x}, {y}) + {i} of {len}");
                    }
                }
            }
        }
    }
}
