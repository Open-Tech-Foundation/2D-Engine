//! Box shadows (D-99): a rounded box blurred by a Gaussian, evaluated
//! analytically wherever it is needed.
//!
//! The blurred shape's density at a point is the Gaussian-weighted area of
//! the shape around it. The shape is cut into horizontal slices: one for
//! the straight middle, and slices through each corner band, cut at equal
//! steps of the corners' angle so that no slice's run moves by more than
//! about a quarter of a standard deviation. Across a slice the shape is one run
//! `[l, r]`, whose blur along the row is exact (a difference of two error
//! functions), and the slice's weight down the column is exact too:
//!
//! ```text
//! D(x, y) = Σₛ Mₛ(y) · Rₛ(x)
//! ```
//!
//! Nothing is rasterized and then blurred, so the density at a point
//! depends on that point alone: a tile, a window or a mask of any
//! resolution evaluates the same function. Under an axis-aligned transform
//! the two factors depend on a pixel's row and column alone, so
//! [`ShadowTables`] computes each once per draw and a pixel costs one
//! multiply-add per slice.

use alloc::vec::Vec;

use otf_2d_engine_geom::{Affine, CornerRadii, PathVerb, Point, Rect, Vec2};
use otf_2d_engine_scene::{BoxShadow, FillRule};

use crate::binning::{Binner, SurfaceSize, TileGeometry};
use crate::fine::RUN;
use crate::flatten::{DEFAULT_TOLERANCE, Flattener, clip_segments};
use crate::strips::{Striper, Winding};

/// How far a slice's weight reaches either side of the point, in standard
/// deviations. Beyond six the Gaussian's mass is below 10⁻⁹.
const REACH: f64 = 6.0;

/// Most slices a circular corner is cut into.
const CORNER_SLICES: usize = 32;

/// Most slices an elliptical corner is cut into (D-119). `border-radius: 50%`
/// makes corners as long as the box, where 32 steps would show under a small
/// blur.
const ELLIPSE_SLICES: usize = 256;

/// Most slice boundaries: the box's top and bottom, the four corner
/// bands' inner edges, and each corner's cuts.
const MAX_BOUNDARIES: usize = 6 + 4 * (ELLIPSE_SLICES - 1);

/// A box shadow prepared for evaluation in its own local space.
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowShape {
    /// Slice `s` spans rows `ys[s]..ys[s + 1]`, its run `runs[s]`.
    ys: [f64; MAX_BOUNDARIES],
    runs: [(f64, f64); MAX_BOUNDARIES],
    /// Slices; nothing to blur when 0.
    slices: usize,
    sigma: f64,
    /// `1 / (σ√2)`, the error functions' scale.
    k: f64,
    inset: bool,
}

impl ShadowShape {
    /// `shadow`, blurred with `sigma` (local units): usually
    /// [`BoxShadow::render_sigma`] for the transform it is drawn under.
    pub fn new(shadow: &BoxShadow, sigma: f64) -> ShadowShape {
        let sigma = if sigma.is_finite() {
            sigma.max(1e-6)
        } else {
            1e-6
        };
        let mut shape = ShadowShape {
            ys: [0.0; MAX_BOUNDARIES],
            runs: [(0.0, 0.0); MAX_BOUNDARIES],
            slices: 0,
            sigma,
            k: 1.0 / (sigma * core::f64::consts::SQRT_2),
            inset: shadow.inset,
        };
        if let Some((rect, radii)) = shadow.shadow_shape() {
            shape.slice(rect, radii);
        }
        shape
    }

    /// Cuts `rect`, `radii` (already clamped) into slices.
    fn slice(&mut self, rect: Rect, radii: CornerRadii) {
        if !(rect.height() > 0.0 && rect.width() > 0.0) {
            return;
        }
        let mut ys = [0.0; MAX_BOUNDARIES];
        let mut n = 0;
        let mut push = |y: f64| {
            if n < MAX_BOUNDARIES {
                ys[n] = y.clamp(rect.y0, rect.y1);
                n += 1;
            }
        };
        push(rect.y0);
        push(rect.y1);
        let corners = [
            (radii.top_left, true),
            (radii.top_right, true),
            (radii.bottom_right, false),
            (radii.bottom_left, false),
        ];
        for (r, top) in corners {
            if r.y <= 0.0 {
                continue;
            }
            // Equal steps of angle: no step moves the run, or the row, by
            // more than r·π/(2n), which this keeps near σ/4. What a step
            // gets wrong is the corner it cuts off, across times down, so
            // for an ellipse r is the two radii's geometric mean; half as
            // many steps are within a tenth of a code there, but never so few
            // that the corner's area is off.
            let (steps, least, most) = if r.x == r.y {
                (core::f64::consts::TAU * r.x, 1, CORNER_SLICES)
            } else {
                let mean = (r.x * r.y).sqrt();
                (core::f64::consts::PI * mean, 8, ELLIPSE_SLICES)
            };
            let cuts = ((steps / self.sigma).ceil() as usize).clamp(least, most);
            for i in 0..cuts {
                let theta = i as f64 * core::f64::consts::FRAC_PI_2 / cuts as f64;
                let depth = r.y - r.y * theta.cos();
                push(if top {
                    rect.y0 + depth
                } else {
                    rect.y1 - depth
                });
            }
            push(if top { rect.y0 + r.y } else { rect.y1 - r.y });
        }
        let ys = &mut ys[..n];
        ys.sort_unstable_by(f64::total_cmp);

        let mut slices = 0;
        self.ys[0] = ys[0];
        for &y in &ys[1..] {
            let top = self.ys[slices];
            if y - top <= 1e-9 {
                continue;
            }
            self.runs[slices] = run(rect, radii, 0.5 * (top + y));
            slices += 1;
            self.ys[slices] = y;
        }
        self.slices = slices;
    }

    /// The slices' boundaries.
    #[inline]
    fn boundaries(&self) -> &[f64] {
        &self.ys[..self.slices + if self.slices > 0 { 1 } else { 0 }]
    }

    /// The Gaussian's mass below `y` around `centre`, halved away:
    /// `mass(b) − mass(a)` is the weight of the rows from `a` to `b`.
    #[inline]
    fn mass(&self, y: f64, centre: f64) -> f64 {
        0.5 * erf((y - centre) * self.k)
    }

    /// Slice `s` blurred along the row at `x`.
    #[inline]
    fn row(&self, s: usize, x: f64) -> f64 {
        let (l, r) = self.runs[s];
        0.5 * (erf((x - l) * self.k) - erf((x - r) * self.k))
    }

    /// How much shadow there is at `p`, from 0 to 1, before the box clips
    /// it: the blurred shape for an outer shadow, one minus the blurred
    /// hole for an inset one.
    pub fn density(&self, p: Point) -> f64 {
        let ys = self.boundaries();
        let mut inside = 0.0;
        if !ys.is_empty() {
            let reach = REACH * self.sigma;
            // The slices within reach of the point.
            let first = ys.partition_point(|&y| y <= p.y - reach).saturating_sub(1);
            let mut below = self.mass(ys[first].max(p.y - reach), p.y);
            for s in first..self.slices {
                let bottom = ys[s + 1].min(p.y + reach);
                let above = self.mass(bottom, p.y);
                inside += self.row(s, p.x) * (above - below);
                below = above;
                if ys[s + 1] >= p.y + reach {
                    break;
                }
            }
        }
        self.finish(inside)
    }

    #[inline]
    fn finish(&self, inside: f64) -> f64 {
        density_from(inside, self.inset)
    }

    /// Whether the shadow falls inside its box.
    #[inline]
    pub(crate) fn is_inset(&self) -> bool {
        self.inset
    }
}

/// The density where `inside` of the blurred shape is: that much for an outer
/// shadow, and for an inset one, whose shape is a hole, the rest.
#[inline(always)]
pub(crate) fn density_from(inside: f64, inset: bool) -> f64 {
    let density = if inset { 1.0 - inside } else { inside };
    density.clamp(0.0, 1.0)
}

/// A shadow's two factors tabulated over a block of pixels, for a draw
/// whose transform is axis-aligned (D-99): each pixel's density is then a
/// dot product of its row's slice weights and its column's slice blurs.
///
/// Held by the renderer and reused, so a frame allocates only when a
/// shadow needs a larger table than any before it (I-9).
#[derive(Debug, Default)]
pub struct ShadowTables {
    /// Slice by slice, each slice's blur at every column.
    columns: Vec<f32>,
    rows: Vec<f32>,
    /// Per row, the slices whose weight there is not zero.
    spans: Vec<(u32, u32)>,
    /// A [`ShadowLattice`]'s densities, row by row.
    knots: Vec<f64>,
}

impl ShadowTables {
    pub const fn new() -> ShadowTables {
        ShadowTables {
            columns: Vec::new(),
            rows: Vec::new(),
            spans: Vec::new(),
            knots: Vec::new(),
        }
    }
}

/// [`ShadowTables`] filled for one draw.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShadowGrid<'a> {
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    slices: usize,
    columns: &'a [f32],
    rows: &'a [f32],
    spans: &'a [(u32, u32)],
}

impl ShadowGrid<'_> {
    /// The slice-weighted sums at the pixels from `(x, y)` rightwards, one
    /// for each of `sums`, or false when one of them is outside the block.
    #[inline(always)]
    pub(crate) fn inside(&self, x: u32, y: u32, sums: &mut [f32]) -> bool {
        let (Some(column), Some(row)) = (x.checked_sub(self.x0), y.checked_sub(self.y0)) else {
            return false;
        };
        let (column, row) = (column as usize, row as usize);
        if column + sums.len() > self.width as usize || row >= self.height as usize {
            return false;
        }
        let (start, end) = self.spans[row];
        let (start, end) = (start as usize, end as usize);
        let weights = &self.rows[row * self.slices..][start..end];
        // The blur of the `at`th of the row's slices at each of the pixels.
        let blurs = |at: usize| {
            let line = (start + at) * self.width as usize + column;
            &self.columns[line..line + sums.len()]
        };
        // Eight sums, then the slices left over, in this order whatever the
        // run: every render of a pixel adds the same terms the same way.
        let (wide, rest) = weights.as_chunks::<8>();
        let mut at = 0;
        let mut total = [0.0f32; RUN];
        let total = &mut total[..sums.len()];
        if !wide.is_empty() {
            for lane in 0..8 {
                let mut partial = [0.0f32; RUN];
                let partial = &mut partial[..total.len()];
                for (block, weights) in wide.iter().enumerate() {
                    let weight = weights[lane];
                    for (sum, blur) in partial.iter_mut().zip(blurs(block * 8 + lane)) {
                        *sum += weight * blur;
                    }
                }
                for (sum, partial) in total.iter_mut().zip(&*partial) {
                    *sum += partial;
                }
            }
            at = wide.len() * 8;
        }
        for (i, weight) in rest.iter().enumerate() {
            for (sum, blur) in total.iter_mut().zip(blurs(at + i)) {
                *sum += weight * blur;
            }
        }
        sums.copy_from_slice(total);
        true
    }

    /// The slice-weighted sum at pixel `(x, y)`, or `None` outside the
    /// block.
    #[inline]
    pub(crate) fn inside_at(&self, x: u32, y: u32) -> Option<f64> {
        let mut sum = [0.0f32];
        self.inside(x, y, &mut sum).then(|| f64::from(sum[0]))
    }
}

/// Knots a pixel is interpolated from, each way.
const KNOTS: usize = 6;

/// The most pixels between knots.
const MAX_STEP: usize = 16;

/// A shadow's density at every few pixels of a block, and between them by
/// interpolation, to within a bound: for a draw whose transform is not
/// axis-aligned, which has no [`ShadowGrid`] (D-126).
///
/// A blurred shape cannot change quickly. Its density is a set weighted by a
/// Gaussian, so along any line its sixth derivative is at most half the mean
/// size of the sixth Hermite polynomial over σ⁶: 13.5 / σ⁶. Through six knots
/// `h` apart, two cells either side of the pixel's own, interpolation is then
/// within `0.066 (h/σ)⁶`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShadowLattice<'a> {
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    /// Pixels between knots, each way.
    step: usize,
    /// Knots to a row.
    columns: usize,
    knots: &'a [f64],
    /// By how far a pixel is past its cell's knot, its knots' weights.
    weights: [[f64; KNOTS]; MAX_STEP],
    /// How far a density may be from [`ShadowShape::density`]'s.
    error: f64,
}

/// The most of [`ShadowLattice::error`] that is not interpolation's. `erf` is
/// within 1.2 × 10⁻⁷ and a density within 5 × 10⁻⁷ of the true one, both at
/// the pixel and, twice that once weighted, at its knots.
const LATTICE_NOISE: f64 = 2e-6;

impl ShadowLattice<'_> {
    /// How far a density may be from [`ShadowShape::density`]'s.
    #[inline]
    pub(crate) fn error(&self) -> f64 {
        self.error
    }

    /// The densities at the pixels from `(x, y)` rightwards, one for each of
    /// `out`, at most [`RUN`]; or false when one of them is outside the block.
    #[inline]
    pub(crate) fn densities(&self, x: u32, y: u32, out: &mut [f64]) -> bool {
        let (Some(x), Some(y)) = (x.checked_sub(self.x0), y.checked_sub(self.y0)) else {
            return false;
        };
        let (x, y, step) = (x as usize, y as usize, self.step);
        if out.is_empty()
            || out.len() > RUN
            || x + out.len() > self.width as usize
            || y >= self.height as usize
        {
            return false;
        }
        // The knots' rows blended into the pixels' row, then along it.
        let (first, last) = (x / step, (x + out.len() - 1) / step);
        let mut line = [0.0; RUN / 2 + 1 + KNOTS];
        let line = &mut line[..last - first + KNOTS];
        for (row, weight) in self.weights[y % step].iter().enumerate() {
            let start = (y / step + row) * self.columns + first;
            for (sum, knot) in line.iter_mut().zip(&self.knots[start..]) {
                *sum += weight * knot;
            }
        }
        let (mut cell, mut past) = (0, x % step);
        for out in out {
            let mut sum = 0.0;
            for (weight, knot) in self.weights[past].iter().zip(&line[cell..cell + KNOTS]) {
                sum += weight * knot;
            }
            *out = sum;
            past += 1;
            if past == step {
                (cell, past) = (cell + 1, 0);
            }
        }
        true
    }
}

impl ShadowShape {
    /// The shadow's density at knots over pixels `x0..x1` × `y0..y1` of a
    /// target drawn under `inverse`'s inverse, into `tables`. `None` when the
    /// blur is too small, in pixels, to skip any, or the block is too small to
    /// be worth it.
    pub(crate) fn lattice<'a>(
        &self,
        inverse: Affine,
        (x0, y0, x1, y1): (u32, u32, u32, u32),
        tables: &'a mut ShadowTables,
    ) -> Option<ShadowLattice<'a>> {
        if x1 <= x0 || y1 <= y0 || self.slices == 0 {
            return None;
        }
        let [a, b, c, d, e, f] = inverse.as_coefficients();
        // The standard deviation along a row and down a column, in pixels.
        let sigma = self.sigma / a.hypot(b).max(c.hypot(d));
        // Written so NaN is refused. Under nine pixels, knots two apart are
        // too far apart; and rounding must not move a point by 10⁻⁸ σ.
        let farthest = (a.abs() + b.abs()) * f64::from(x1)
            + (c.abs() + d.abs()) * f64::from(y1)
            + e.abs()
            + f.abs();
        if !(sigma >= 9.0 && farthest <= 1e7 * self.sigma) {
            return None;
        }
        let step = ((sigma / 6.0) as usize).clamp(2, MAX_STEP);
        let (width, height) = (x1 - x0, y1 - y0);
        let across = |pixels: u32| (pixels as usize - 1) / step + KNOTS;
        let (columns, rows) = (across(width), across(height));
        let count = columns.checked_mul(rows)?;
        if count > width as usize * height as usize / 2 {
            return None;
        }
        tables.knots.clear();
        tables.knots.reserve(count);
        let before = 2.0 * step as f64 - 0.5;
        for row in 0..rows {
            let y = f64::from(y0) + (row * step) as f64 - before;
            tables.knots.extend((0..columns).map(|column| {
                let x = f64::from(x0) + (column * step) as f64 - before;
                self.density(inverse.transform_point(Point::new(x, y)))
            }));
        }
        let mut weights = [[0.0; KNOTS]; MAX_STEP];
        for (past, weights) in weights.iter_mut().enumerate().take(step) {
            // Lagrange's, for knots at −2 to 3.
            let t = past as f64 / step as f64;
            for (i, weight) in weights.iter_mut().enumerate() {
                *weight = (0..KNOTS)
                    .filter(|&j| j != i)
                    .map(|j| (t + 2.0 - j as f64) / (i as f64 - j as f64))
                    .product();
            }
        }
        // Along the row, and down the column weighted along it: the weights'
        // sizes add up to at most 1.4.
        let error = LATTICE_NOISE + 2.4 * 0.066 * (step as f64 / sigma).powi(6);
        Some(ShadowLattice {
            x0,
            y0,
            width,
            height,
            step,
            columns,
            knots: &tables.knots,
            weights,
            error,
        })
    }

    /// Tabulates the shadow over pixels `x0..x1` × `y0..y1` of a target
    /// drawn under `transform` (local space to pixels), into `tables`.
    /// `None` unless the transform is axis-aligned: under a rotation or a
    /// skew a pixel's row does not fix its local row.
    pub(crate) fn grid<'a>(
        &self,
        transform: Affine,
        (x0, y0, x1, y1): (u32, u32, u32, u32),
        tables: &'a mut ShadowTables,
    ) -> Option<ShadowGrid<'a>> {
        let [a, b, c, d, e, f] = transform.as_coefficients();
        if b != 0.0 || c != 0.0 || a == 0.0 || d == 0.0 || x1 <= x0 || y1 <= y0 {
            return None;
        }
        let slices = self.slices;
        let (width, height) = (x1 - x0, y1 - y0);
        let cells = |n: u32| (n as usize).checked_mul(slices.max(1));
        let (columns, rows) = (cells(width)?, cells(height)?);
        tables.columns.clear();
        tables.columns.resize(columns, 0.0);
        tables.rows.clear();
        tables.rows.resize(rows, 0.0);
        tables.spans.clear();
        tables.spans.resize(height as usize, (0, 0));

        for (s, line) in tables.columns.chunks_exact_mut(width as usize).enumerate() {
            for (column, cell) in line.iter_mut().enumerate() {
                let x = ((x0 + column as u32) as f64 + 0.5 - e) / a;
                *cell = self.row(s, x) as f32;
            }
        }
        let ys = self.boundaries();
        for row in 0..height {
            let y = ((y0 + row) as f64 + 0.5 - f) / d;
            let out = &mut tables.rows[row as usize * slices..][..slices];
            let (mut start, mut end) = (slices, 0);
            if slices > 0 {
                let mut below = self.mass(ys[0], y);
                for (s, cell) in out.iter_mut().enumerate() {
                    let above = self.mass(ys[s + 1], y);
                    let weight = (above - below) as f32;
                    below = above;
                    *cell = weight;
                    // Below 10⁻⁷ a slice cannot move a density by a code.
                    if weight.abs() > 1e-7 {
                        start = start.min(s);
                        end = s + 1;
                    }
                }
            }
            tables.spans[row as usize] = if start < end {
                (start as u32, end as u32)
            } else {
                (0, 0)
            };
        }
        Some(ShadowGrid {
            x0,
            y0,
            width,
            height,
            slices,
            columns: &tables.columns,
            rows: &tables.rows,
            spans: &tables.spans,
        })
    }

    /// The density from a grid's sum, as [`ShadowShape::density`] gives it.
    #[inline]
    pub(crate) fn density_from(&self, inside: f64) -> f64 {
        self.finish(inside)
    }
}

/// The run of the rounded rectangle at row `y`: its left and right edges.
fn run(rect: Rect, radii: CornerRadii, y: f64) -> (f64, f64) {
    // How far a corner of radii `r` whose centre is `dy` rows away pulls
    // the edge in.
    let inset = |r: Vec2, dy: f64| {
        if r.y <= 0.0 || dy <= 0.0 {
            0.0
        } else {
            // Stretched from the circle of radius `r.y`: by one for a circle.
            r.x - (r.x / r.y) * (r.y * r.y - dy * dy).max(0.0).sqrt()
        }
    };
    let left = if y < rect.y0 + radii.top_left.y {
        inset(radii.top_left, rect.y0 + radii.top_left.y - y)
    } else if y > rect.y1 - radii.bottom_left.y {
        inset(radii.bottom_left, y - (rect.y1 - radii.bottom_left.y))
    } else {
        0.0
    };
    let right = if y < rect.y0 + radii.top_right.y {
        inset(radii.top_right, rect.y0 + radii.top_right.y - y)
    } else if y > rect.y1 - radii.bottom_right.y {
        inset(radii.bottom_right, y - (rect.y1 - radii.bottom_right.y))
    } else {
        0.0
    };
    (rect.x0 + left, rect.x1 - right)
}

/// The error function, to within 1.2 × 10⁻⁷ (Numerical Recipes' `erfc`
/// by Chebyshev fitting): far below what an 8-bit, or a float, shadow can
/// show, and the same on every platform `exp` is.
pub(crate) fn erf(x: f64) -> f64 {
    if x.is_nan() {
        return 0.0;
    }
    let z = x.abs();
    // Past four, erf is 1 to within 1.6 × 10⁻⁸.
    if z >= 4.0 {
        return x.signum();
    }
    let t = 1.0 / (1.0 + 0.5 * z);
    let tail = t
        * (-z * z - 1.265_512_23
            + t * (1.000_023_68
                + t * (0.374_091_96
                    + t * (0.096_784_18
                        + t * (-0.186_288_06
                            + t * (0.278_868_07
                                + t * (-1.135_203_98
                                    + t * (1.488_515_87
                                        + t * (-0.822_152_23 + t * 0.170_872_77)))))))))
            .exp();
    if x >= 0.0 { 1.0 - tail } else { tail - 1.0 }
}

/// The circle's cubic handle length, as `PathBuilder::rounded_rect` draws a
/// corner.
const ARC_HANDLE: f64 = 0.552_284_749_830_793_4;

/// What a renderer fills to draw a box shadow, in the shadow's local space:
/// path verbs and points, on the stack.
///
/// For a blurred shadow it is where the shadow shows, painted with a
/// [`ShadowPaint`](crate::ShadowPaint): its extent less its box, or for an
/// inset one its box. For one without a blur it is the shadow itself, painted
/// in its colour alone (D-120): the box moved and spread, less the box; or
/// for an inset one the box, less the hole.
#[derive(Debug, Clone)]
pub struct ShadowOutline {
    verbs: [u8; 20],
    verb_len: usize,
    points: [f64; 68],
    point_len: usize,
}

impl ShadowOutline {
    const fn empty() -> ShadowOutline {
        ShadowOutline {
            verbs: [0; 20],
            verb_len: 0,
            points: [0.0; 68],
            point_len: 0,
        }
    }

    /// `None` when the transform has no inverse.
    pub fn new(shadow: &BoxShadow, transform: Affine) -> Option<ShadowOutline> {
        let sigma = shadow.render_sigma(transform)?;
        let mut outline = ShadowOutline::empty();
        let boxed = shadow.box_shape();
        if shadow.is_sharp() {
            // The one to keep winds up on the surface and the one to cut
            // winds down, so a mirroring transform turns both round.
            let down = transform.determinant() < 0.0;
            let shape = shadow.shadow_shape();
            let (keep, cut) = if shadow.inset {
                (Some(boxed), shape)
            } else {
                (shape, Some(boxed))
            };
            // Neither moved nor spread, there is nothing beside the box.
            if keep != cut {
                if let Some((rect, radii)) = keep {
                    outline.rounded(rect, radii, down);
                }
                if let Some((rect, radii)) = cut {
                    outline.rounded(rect, radii, !down);
                }
            }
            return Some(outline);
        }
        if !shadow.inset {
            let e = shadow.extent(sigma);
            outline.rounded(e, CornerRadii::ZERO, true);
        }
        outline.rounded(boxed.0, boxed.1, true);
        Some(outline)
    }

    /// The rule the outline is filled by.
    pub fn rule(shadow: &BoxShadow) -> Winding {
        if shadow.is_sharp() {
            Winding::Positive
        } else if shadow.inset {
            Winding::NonZero
        } else {
            Winding::EvenOdd
        }
    }

    /// A rounded rectangle from its top left, clockwise or the other way.
    /// Nothing for an empty one.
    fn rounded(&mut self, r: Rect, radii: CornerRadii, clockwise: bool) {
        if !(r.width() > 0.0 && r.height() > 0.0) {
            return;
        }
        // Each corner: the corner itself, and its curve's start and end going
        // clockwise.
        let (tl, tr, br, bl) = (
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        );
        let mut corners = [
            ([r.x1, r.y0], [r.x1 - tr.x, r.y0], [r.x1, r.y0 + tr.y], tr),
            ([r.x1, r.y1], [r.x1, r.y1 - br.y], [r.x1 - br.x, r.y1], br),
            ([r.x0, r.y1], [r.x0 + bl.x, r.y1], [r.x0, r.y1 - bl.y], bl),
            ([r.x0, r.y0], [r.x0, r.y0 + tl.y], [r.x0 + tl.x, r.y0], tl),
        ];
        let mut first = [r.x0 + tl.x, r.y0];
        if !clockwise {
            corners.reverse();
            for (_, start, end, _) in &mut corners {
                core::mem::swap(start, end);
            }
            first = corners[3].2;
        }
        self.verb(PathVerb::MoveTo, &first);
        for ([x, y], start, end, radii) in corners {
            self.verb(PathVerb::LineTo, &start);
            if radii.y > 0.0 {
                let toward = |p: [f64; 2]| {
                    [
                        p[0] + ARC_HANDLE * (x - p[0]),
                        p[1] + ARC_HANDLE * (y - p[1]),
                    ]
                };
                let (a, b) = (toward(start), toward(end));
                self.verb(PathVerb::CurveTo, &[a[0], a[1], b[0], b[1], end[0], end[1]]);
            }
        }
        self.verb(PathVerb::ClosePath, &[]);
    }

    fn verb(&mut self, verb: PathVerb, coordinates: &[f64]) {
        self.verbs[self.verb_len] = verb as u8;
        self.verb_len += 1;
        self.points[self.point_len..self.point_len + coordinates.len()]
            .copy_from_slice(coordinates);
        self.point_len += coordinates.len();
    }

    /// [`PathVerb`]s, as bytes.
    pub fn verbs(&self) -> &[u8] {
        &self.verbs[..self.verb_len]
    }

    /// The verbs' coordinates.
    pub fn points(&self) -> &[f64] {
        &self.points[..self.point_len]
    }
}

/// One shadow's density as an 8-bit mask, for a vector writer to embed as
/// an image's soft mask (D-99): what Chrome does when it prints a shadow.
///
/// The mask is the shadow before the box clips it. The writer draws it
/// under its own clip — outside the box for an outer shadow, inside it for
/// an inset one — and in the shadow's colour, so the box's edge stays a
/// vector path.
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowMask {
    /// The local-space rectangle the mask covers.
    pub rect: Rect,
    pub width: u32,
    pub height: u32,
    /// `width × height` densities, row by row, 0 none and 255 full.
    pub alpha: Vec<u8>,
}

/// Renders `shadow` to a mask at `scale` pixels per local unit (D-99).
///
/// The mask covers everywhere the shadow can be seen, its corners on whole
/// mask pixels from the extent's top-left. Each pixel holds the density at
/// its centre, blurred at no less than [`BoxShadow::MIN_DEVICE_SIGMA`] mask
/// pixels; of a shadow with no blur, how much of the pixel it covers (D-120). `None` for a scale that is not finite and positive, or a mask
/// of more than `max_pixels`.
pub fn shadow_mask(shadow: &BoxShadow, scale: f64, max_pixels: usize) -> Option<ShadowMask> {
    if !(scale.is_finite() && scale > 0.0) || !shadow.is_valid() {
        return None;
    }
    let sigma = shadow.render_sigma(Affine::scale(scale))?;
    let extent = shadow.extent(sigma);
    let width = (extent.width() * scale).ceil().max(0.0);
    let height = (extent.height() * scale).ceil().max(0.0);
    // False for NaN too.
    let fits = width * height <= max_pixels as f64;
    if !fits {
        return None;
    }
    let (width, height) = (width as u32, height as u32);
    let rect = Rect::new(
        extent.x0,
        extent.y0,
        extent.x0 + width as f64 / scale,
        extent.y0 + height as f64 / scale,
    );
    if shadow.is_sharp() {
        let alpha = sharp_mask(shadow, extent, scale, (width, height))?;
        return Some(ShadowMask {
            rect,
            width,
            height,
            alpha,
        });
    }
    let shape = ShadowShape::new(shadow, sigma);
    // Local space to mask pixels: axis-aligned, so tabulated.
    let to_mask = Affine::new([
        scale,
        0.0,
        0.0,
        scale,
        -extent.x0 * scale,
        -extent.y0 * scale,
    ]);
    let mut tables = ShadowTables::new();
    let grid = shape.grid(to_mask, (0, 0, width, height), &mut tables);
    let inverse = to_mask.inverse()?;
    let mut alpha = Vec::with_capacity(width as usize * height as usize);
    let mut sums = [0.0f32; RUN];
    for row in 0..height {
        for column in (0..width).step_by(RUN) {
            let sums = &mut sums[..RUN.min((width - column) as usize)];
            let tabled = grid.is_some_and(|grid| grid.inside(column, row, sums));
            alpha.extend(sums.iter().zip(column..).map(|(&sum, column)| {
                let density = if tabled {
                    shape.density_from(f64::from(sum))
                } else {
                    let centre = Point::new(column as f64 + 0.5, row as f64 + 0.5);
                    shape.density(inverse.transform_point(centre))
                };
                (density * 255.0 + 0.5) as u8
            }));
        }
    }
    Some(ShadowMask {
        rect,
        width,
        height,
        alpha,
    })
}

/// [`shadow_mask`]'s pixels for a shadow with no blur: its shape's coverage,
/// or for an inset one what its hole leaves.
fn sharp_mask(
    shadow: &BoxShadow,
    extent: Rect,
    scale: f64,
    (width, height): (u32, u32),
) -> Option<Vec<u8>> {
    let size = width as usize * height as usize;
    let mut alpha = alloc::vec![0u8; size];
    if let Some((shape, radii)) = shadow.shadow_shape() {
        let mut outline = ShadowOutline::empty();
        outline.rounded(shape, radii, true);
        let to_mask =
            Affine::translate(Vec2::new(-extent.x0, -extent.y0)).then(Affine::scale(scale));
        let mut flattener = Flattener::new();
        flattener.add_path(
            outline.verbs(),
            outline.points(),
            to_mask,
            DEFAULT_TOLERANCE,
        );
        let (right, bottom) = (width as f32, height as f32);
        let mut segments = Vec::new();
        clip_segments(flattener.segments(), 0.0, 0.0, right, bottom, &mut segments);
        let mut binner = Binner::new();
        let surface = SurfaceSize::new(width, height);
        let bins = binner.bin(&segments, TileGeometry::default(), surface);
        let mut striper = Striper::new();
        striper
            .generate(&bins, FillRule::NonZero)
            .write_coverage(0, 0, width, height, &mut alpha);
    }
    if shadow.inset {
        alpha.iter_mut().for_each(|v| *v = 255 - *v);
    }
    Some(alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use otf_2d_engine_geom::RectRadii;

    fn shadow(blur: f64) -> BoxShadow {
        BoxShadow {
            blur,
            ..BoxShadow::new(Rect::new(0.0, 0.0, 100.0, 60.0), RectRadii::uniform(12.0))
        }
    }

    #[test]
    fn erf_matches_known_values() {
        for (x, want) in [
            (0.0, 0.0),
            (0.5, 0.520_499_877_8),
            (1.0, 0.842_700_792_9),
            (2.0, 0.995_322_265_0),
            (-1.0, -0.842_700_792_9),
            (4.0, 0.999_999_984_6),
        ] {
            assert!((erf(x) - want).abs() < 2e-7, "erf({x}) = {}", erf(x));
        }
    }

    /// What the slices add up to, worked out the long way: the runs of
    /// thousands of thin rows, each blurred exactly.
    fn summed(shadow: &BoxShadow, p: Point) -> f64 {
        const ROWS: usize = 6000;
        let sigma = shadow.sigma();
        let k = 1.0 / (sigma * core::f64::consts::SQRT_2);
        let (rect, radii) = shadow.shadow_shape().unwrap();
        let step = rect.height() / ROWS as f64;
        (0..ROWS)
            .map(|i| {
                let top = rect.y0 + i as f64 * step;
                let (l, r) = run(rect, radii, top + 0.5 * step);
                let across = 0.5 * (erf((p.x - l) * k) - erf((p.x - r) * k));
                let down = 0.5 * (erf((top + step - p.y) * k) - erf((top - p.y) * k));
                across * down
            })
            .sum()
    }

    #[test]
    fn elliptical_corners_blur_as_their_rows_summed() {
        let boxes = [
            // `border-radius: 50%` of a wide, a tall and a small box.
            (Rect::new(0.0, 0.0, 260.0, 110.0), [130.0, 55.0]),
            (Rect::new(0.0, 0.0, 800.0, 100.0), [400.0, 50.0]),
            (Rect::new(0.0, 0.0, 120.0, 600.0), [60.0, 300.0]),
            (Rect::new(0.0, 0.0, 18.0, 6.0), [9.0, 3.0]),
        ];
        for (rect, [rx, ry]) in boxes {
            for blur in [3.0, 8.0, 40.0] {
                for spread in [0.0, 5.0, -2.0] {
                    let shadow = BoxShadow {
                        blur,
                        spread,
                        ..BoxShadow::new(rect, CornerRadii::uniform(Vec2::new(rx, ry)))
                    };
                    let shape = ShadowShape::new(&shadow, shadow.sigma());
                    // Along the corner, and to each side of it.
                    for i in 0..=12 {
                        let theta = f64::from(i) * core::f64::consts::FRAC_PI_2 / 12.0;
                        for off in [-1.0, 0.0, 1.0] {
                            let out = off * shadow.sigma() + spread;
                            let p = Point::new(
                                rx - (rx + out) * theta.cos(),
                                ry - (ry + out) * theta.sin(),
                            );
                            let (found, want) = (shape.density(p), summed(&shadow, p));
                            assert!(
                                (found - want).abs() < 1.0 / 255.0,
                                "{rx}x{ry}, blur {blur}, spread {spread}: {found} for {want} at {p:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_square_box_blurs_as_the_product_of_two_edges() {
        // No corners: the density is separable, ½(erf − erf) along each axis.
        let shadow = BoxShadow {
            blur: 8.0,
            ..BoxShadow::new(Rect::new(0.0, 0.0, 40.0, 30.0), RectRadii::ZERO)
        };
        let shape = ShadowShape::new(&shadow, shadow.sigma());
        let k = 1.0 / (4.0 * core::f64::consts::SQRT_2);
        for (x, y) in [(20.0, 15.0), (0.0, 0.0), (-5.0, 33.0), (41.5, 2.25)] {
            let along = |p: f64, lo: f64, hi: f64| 0.5 * (erf((p - lo) * k) - erf((p - hi) * k));
            let want = along(x, 0.0, 40.0) * along(y, 0.0, 30.0);
            let got = shape.density(Point::new(x, y));
            // Within the error function's own accuracy.
            assert!(
                (got - want).abs() < 1e-6,
                "({x}, {y}): {got} against {want}"
            );
        }
    }

    #[test]
    fn a_rounded_box_matches_a_fine_numerical_blur() {
        // Brute force: the shape sampled on a fine grid, each sample
        // weighted by the Gaussian. The analytic density must agree far
        // inside an 8-bit step.
        let shadow = shadow(10.0);
        let shape = ShadowShape::new(&shadow, shadow.sigma());
        let (rect, radii) = shadow.shadow_shape().unwrap();
        let inside = |x: f64, y: f64| {
            let (l, r) = run(rect, radii, y);
            y >= rect.y0 && y <= rect.y1 && x >= l && x <= r
        };
        let sigma: f64 = 5.0;
        let h = 0.1;
        for p in [
            Point::new(2.0, 2.0),
            Point::new(-4.0, -4.0),
            Point::new(50.0, -6.0),
            Point::new(97.0, 58.0),
            Point::new(30.0, 30.0),
        ] {
            let mut sum = 0.0;
            let mut y = p.y - 6.0 * sigma;
            while y < p.y + 6.0 * sigma {
                let mut x = p.x - 6.0 * sigma;
                while x < p.x + 6.0 * sigma {
                    let (cx, cy) = (x + h / 2.0, y + h / 2.0);
                    if inside(cx, cy) {
                        let d2 = (cx - p.x).powi(2) + (cy - p.y).powi(2);
                        sum += (-d2 / (2.0 * sigma * sigma)).exp();
                    }
                    x += h;
                }
                y += h;
            }
            let want = sum * h * h / (2.0 * core::f64::consts::PI * sigma * sigma);
            let got = shape.density(p);
            assert!((got - want).abs() < 1.5e-3, "{p:?}: {got} against {want}");
        }
    }

    #[test]
    fn an_inset_shadow_is_one_minus_its_blurred_hole() {
        let inset = BoxShadow {
            inset: true,
            offset: Vec2::new(0.0, 2.0),
            spread: 3.0,
            ..shadow(6.0)
        };
        let outer = BoxShadow {
            inset: false,
            spread: -3.0,
            ..inset
        };
        let a = ShadowShape::new(&inset, 3.0);
        let b = ShadowShape::new(&outer, 3.0);
        for p in [
            Point::new(1.0, 1.0),
            Point::new(50.0, 30.0),
            Point::new(98.0, 5.0),
        ] {
            assert!((a.density(p) - (1.0 - b.density(p))).abs() < 1e-12);
        }
    }

    #[test]
    fn spread_to_nothing_casts_no_outer_shadow_and_a_full_inset_one() {
        let gone = BoxShadow {
            spread: -40.0,
            ..shadow(4.0)
        };
        assert_eq!(
            ShadowShape::new(&gone, 2.0).density(Point::new(50.0, 30.0)),
            0.0
        );
        let full = BoxShadow {
            inset: true,
            spread: 40.0,
            ..shadow(4.0)
        };
        assert_eq!(
            ShadowShape::new(&full, 2.0).density(Point::new(50.0, 30.0)),
            1.0
        );
    }

    /// Turned, skewed, stretched and mirrored, every kind of box: each density
    /// is within the lattice's bound, by a margin, of the direct one.
    #[test]
    fn a_lattices_densities_are_within_its_bound() {
        let mut tables = ShadowTables::new();
        let mut lattices = 0;
        for (i, transform) in [
            Affine::rotate(0.4),
            Affine::rotate(core::f64::consts::FRAC_PI_4),
            Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]),
            Affine::new([1.0, 0.0, 0.7, 1.0, 0.0, 0.0]),
            Affine::new([0.9, 0.5, 1.2, -0.8, 0.0, 0.0]),
            Affine::new([3.0, 0.6, -0.2, 1.1, 0.0, 0.0]),
        ]
        .into_iter()
        .enumerate()
        {
            for radii in [
                CornerRadii::ZERO,
                CornerRadii::uniform(Vec2::new(18.0, 18.0)),
                CornerRadii::uniform(Vec2::new(60.0, 40.0)),
                RectRadii::new(4.0, 40.0, 0.0, 9.0).into(),
            ] {
                for blur in [18.5, 26.0, 47.0, 90.0, 240.0] {
                    let shadow = BoxShadow {
                        blur,
                        inset: i % 2 == 1,
                        ..BoxShadow::new(Rect::new(0.0, 0.0, 120.0, 80.0), radii)
                    };
                    let transform = transform.then(Affine::translate(Vec2::new(150.3, 90.8)));
                    let shape = ShadowShape::new(&shadow, shadow.sigma());
                    let inverse = transform.inverse().unwrap();
                    let block = (7, 3, 330, 260);
                    let Some(lattice) = shape.lattice(inverse, block, &mut tables) else {
                        continue;
                    };
                    lattices += 1;
                    assert!(lattice.error() < 3e-5);
                    let mut run = [0.0; RUN];
                    for y in (3..260).step_by(5) {
                        for (x, len) in [(7, 64), (90, 13), (171, 63), (266, 64)] {
                            let run = &mut run[..len];
                            assert!(lattice.densities(x, y, run));
                            for (&found, x) in run.iter().zip(x..) {
                                let p = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                                let want = shape.density(inverse.transform_point(p));
                                assert!(
                                    (found - want).abs() < lattice.error() * 0.75,
                                    "{shadow:?} under {transform:?} at ({x}, {y}): \
                                     {found} for {want}, bound {}",
                                    lattice.error()
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(lattices > 80, "{lattices}");
    }

    #[test]
    fn a_lattice_answers_for_its_block_alone() {
        let shape = ShadowShape::new(&shadow(60.0), 30.0);
        let mut tables = ShadowTables::new();
        let turned = Affine::rotate(0.3);
        let block = (10, 20, 90, 100);
        {
            let lattice = shape.lattice(turned, block, &mut tables).unwrap();
            let mut run = [0.0; RUN];
            assert!(lattice.densities(26, 99, &mut run));
            assert!(!lattice.densities(27, 99, &mut run));
            assert!(!lattice.densities(26, 100, &mut run));
            assert!(!lattice.densities(9, 50, &mut run[..1]));
            assert!(!lattice.densities(10, 19, &mut run[..1]));
            assert!(!lattice.densities(10, 20, &mut []));
            assert!(!lattice.densities(10, 20, &mut [0.0; RUN + 1]));
        }
        // Too little to gain, nothing to draw, and points too far to tell
        // apart.
        for (transform, block) in [
            (turned, (10, 20, 16, 26)),
            (turned, (10, 20, 10, 26)),
            (
                Affine::rotate(0.3).then(Affine::translate(Vec2::new(1e12, 0.0))),
                block,
            ),
            (Affine::new([f64::NAN; 6]), block),
        ] {
            assert!(shape.lattice(transform, block, &mut tables).is_none());
        }
        let small = ShadowShape::new(&shadow(10.0), 5.0);
        assert!(small.lattice(turned, block, &mut tables).is_none());
    }

    #[test]
    fn a_mask_covers_the_extent_on_whole_pixels() {
        let shadow = BoxShadow {
            offset: Vec2::new(0.0, 4.0),
            ..shadow(10.0)
        };
        let mask = shadow_mask(&shadow, 2.0, 1 << 20).unwrap();
        assert_eq!(mask.alpha.len(), (mask.width * mask.height) as usize);
        let extent = shadow.extent(5.0);
        assert!(mask.rect.x0 == extent.x0 && mask.rect.y0 == extent.y0);
        assert!(mask.rect.x1 >= extent.x1 && mask.rect.y1 >= extent.y1);
        // Full in the middle, nothing at the corners of the extent.
        let at = |x: u32, y: u32| mask.alpha[(y * mask.width + x) as usize];
        assert_eq!(at(mask.width / 2, mask.height / 2), 255);
        assert_eq!(at(0, 0), 0);
        assert!(shadow_mask(&shadow, 2.0, 10).is_none());
        assert!(shadow_mask(&shadow, f64::NAN, 1 << 20).is_none());
    }

    #[test]
    fn the_tables_give_the_direct_density() {
        // Axis-aligned, scaled, flipped and offset: every pixel of the
        // block, outer and inset, against evaluation pixel by pixel.
        let mut tables = ShadowTables::new();
        for inset in [false, true] {
            let shadow = BoxShadow {
                inset,
                offset: Vec2::new(3.0, -2.0),
                spread: 2.0,
                ..BoxShadow {
                    radii: RectRadii::new(4.0, 20.0, 0.0, 9.0).into(),
                    ..shadow(7.0)
                }
            };
            for transform in [
                Affine::IDENTITY,
                Affine::new([1.5, 0.0, 0.0, 0.75, 10.25, -3.5]),
                Affine::new([-1.0, 0.0, 0.0, 1.0, 140.0, 0.0]),
            ] {
                let sigma = shadow.render_sigma(transform).unwrap();
                let shape = ShadowShape::new(&shadow, sigma);
                let inverse = transform.inverse().unwrap();
                let grid = shape
                    .grid(transform, (0, 0, 160, 110), &mut tables)
                    .unwrap();
                for y in 0..110 {
                    for x in 0..160 {
                        let local =
                            inverse.transform_point(Point::new(x as f64 + 0.5, y as f64 + 0.5));
                        let direct = shape.density(local);
                        let tabled = shape.density_from(grid.inside_at(x, y).unwrap());
                        assert!(
                            (direct - tabled).abs() < 2e-6,
                            "inset {inset}, {transform:?}, ({x}, {y}): {direct} against {tabled}"
                        );
                    }
                }
                assert!(grid.inside_at(160, 0).is_none());
                // A run of pixels sums exactly what each of them does, and
                // one that leaves the block sums nothing.
                let mut run = [0.0; RUN];
                for len in 1..=RUN {
                    let (x, y) = (len as u32, len as u32 % 110);
                    assert!(grid.inside(x, y, &mut run[..len]));
                    for (i, &sum) in run[..len].iter().enumerate() {
                        let one = grid.inside_at(x + i as u32, y);
                        assert_eq!(Some(f64::from(sum)), one, "({x}, {y}) + {i}");
                    }
                }
                assert!(!grid.inside(100, 0, &mut run));
                assert!(!grid.inside(0, 110, &mut run[..1]));
            }
            let rotated = Affine::rotate(0.3);
            let shape = ShadowShape::new(&shadow, 3.5);
            assert!(shape.grid(rotated, (0, 0, 10, 10), &mut tables).is_none());
        }
    }
}
