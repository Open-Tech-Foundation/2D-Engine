//! Axis-aligned rectangles.

use crate::point::{Point, Size, Vec2};

/// An axis-aligned rectangle, stored as two corners.
///
/// A rect is *not* required to be normalised (`x0 <= x1`). Consumers hand us
/// whatever their layout produced, and silently reordering coordinates hides
/// bugs; call [`Rect::normalized`] when you need the ordering guarantee.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    /// The empty rect at the origin.
    pub const ZERO: Rect = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 0.0,
        y1: 0.0,
    };

    /// A rect that contains nothing and is the identity for [`Rect::union`].
    pub const NOTHING: Rect = Rect {
        x0: f64::INFINITY,
        y0: f64::INFINITY,
        x1: f64::NEG_INFINITY,
        y1: f64::NEG_INFINITY,
    };

    /// The unbounded rectangle: contains every point.
    ///
    /// The identity for intersection, and what an object of unknown extent
    /// reports — a glyph run before its outlines are loaded, or an image whose
    /// pixel size lives in the caller's registry. Intersecting it with a
    /// finite rect gives that rect back, so an unknown extent never makes a
    /// bound larger than the surface it is clipped to.
    pub const EVERYTHING: Rect = Rect {
        x0: f64::NEG_INFINITY,
        y0: f64::NEG_INFINITY,
        x1: f64::INFINITY,
        y1: f64::INFINITY,
    };

    #[inline]
    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    #[inline]
    pub fn from_origin_size(origin: Point, size: Size) -> Self {
        Self::new(
            origin.x,
            origin.y,
            origin.x + size.width,
            origin.y + size.height,
        )
    }

    #[inline]
    pub fn from_points(a: Point, b: Point) -> Self {
        Self::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }

    #[inline]
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    #[inline]
    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    #[inline]
    pub fn size(&self) -> Size {
        Size::new(self.width(), self.height())
    }

    #[inline]
    pub fn origin(&self) -> Point {
        Point::new(self.x0, self.y0)
    }

    #[inline]
    pub fn center(&self) -> Point {
        Point::new((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }

    /// The enclosed area, or zero for an empty rect. Checking emptiness first
    /// matters: `NOTHING` has infinite extents whose product is `+inf`, and a
    /// rect inverted on both axes has a positive product.
    #[inline]
    pub fn area(&self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.width() * self.height()
        }
    }

    /// True when the rect encloses no area, so nothing inside it can be drawn.
    #[inline]
    pub fn is_empty(&self) -> bool {
        !(self.x1 > self.x0 && self.y1 > self.y0)
    }

    #[inline]
    pub fn is_finite(&self) -> bool {
        self.x0.is_finite() && self.y0.is_finite() && self.x1.is_finite() && self.y1.is_finite()
    }

    /// Reorders the corners so `x0 <= x1` and `y0 <= y1`.
    #[inline]
    pub fn normalized(self) -> Rect {
        Rect::new(
            self.x0.min(self.x1),
            self.y0.min(self.y1),
            self.x0.max(self.x1),
            self.y0.max(self.y1),
        )
    }

    /// The smallest rect containing both. [`Rect::NOTHING`] is the identity.
    #[inline]
    pub fn union(self, other: Rect) -> Rect {
        Rect::new(
            self.x0.min(other.x0),
            self.y0.min(other.y0),
            self.x1.max(other.x1),
            self.y1.max(other.y1),
        )
    }

    /// Extends the rect to contain `p`.
    #[inline]
    pub fn union_point(self, p: Point) -> Rect {
        Rect::new(
            self.x0.min(p.x),
            self.y0.min(p.y),
            self.x1.max(p.x),
            self.y1.max(p.y),
        )
    }

    /// The overlap of two rects. May be empty; check with [`Rect::is_empty`].
    #[inline]
    pub fn intersect(self, other: Rect) -> Rect {
        Rect::new(
            self.x0.max(other.x0),
            self.y0.max(other.y0),
            self.x1.min(other.x1),
            self.y1.min(other.y1),
        )
    }

    /// True when the two rects share any area. Touching edges do not count.
    #[inline]
    pub fn intersects(self, other: Rect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// True when `other` lies entirely within `self`.
    #[inline]
    pub fn contains_rect(self, other: Rect) -> bool {
        other.x0 >= self.x0 && other.y0 >= self.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }

    /// Half-open containment: the low edges are inside, the high edges are not.
    /// This is the convention that tiles pixels without double-counting.
    #[inline]
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x0 && p.x < self.x1 && p.y >= self.y0 && p.y < self.y1
    }

    /// Grows the rect by `d` on every side; a negative `d` shrinks it.
    #[inline]
    pub fn inflate(self, d: f64) -> Rect {
        Rect::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }

    #[inline]
    pub fn translate(self, v: Vec2) -> Rect {
        Rect::new(self.x0 + v.x, self.y0 + v.y, self.x1 + v.x, self.y1 + v.y)
    }

    /// The smallest rect on integer boundaries that contains this one. Used
    /// when mapping device-space bounds onto pixels and tiles.
    #[inline]
    pub fn round_out(self) -> Rect {
        Rect::new(
            self.x0.floor(),
            self.y0.floor(),
            self.x1.ceil(),
            self.y1.ceil(),
        )
    }

    /// The largest rect on integer boundaries contained by this one.
    #[inline]
    pub fn round_in(self) -> Rect {
        Rect::new(
            self.x0.ceil(),
            self.y0.ceil(),
            self.x1.floor(),
            self.y1.floor(),
        )
    }
}

/// Per-corner radii for a rounded rectangle.
///
/// Corner order is clockwise from the top left in a y-down coordinate system,
/// matching CSS `border-radius`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RectRadii {
    pub top_left: f64,
    pub top_right: f64,
    pub bottom_right: f64,
    pub bottom_left: f64,
}

impl RectRadii {
    pub const ZERO: RectRadii = RectRadii::uniform(0.0);

    #[inline]
    pub const fn new(top_left: f64, top_right: f64, bottom_right: f64, bottom_left: f64) -> Self {
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    #[inline]
    pub const fn uniform(r: f64) -> Self {
        Self::new(r, r, r, r)
    }

    #[inline]
    pub fn is_zero(&self) -> bool {
        self.top_left <= 0.0
            && self.top_right <= 0.0
            && self.bottom_right <= 0.0
            && self.bottom_left <= 0.0
    }

    #[inline]
    pub fn is_finite(&self) -> bool {
        self.top_left.is_finite()
            && self.top_right.is_finite()
            && self.bottom_right.is_finite()
            && self.bottom_left.is_finite()
    }

    /// Clamps radii into `rect` the way CSS does: negatives become zero, then
    /// if any edge's two radii overshoot that edge, every radius is scaled by
    /// the same factor so the corners stay circular rather than distorting.
    pub fn clamped_to(self, rect: Rect) -> RectRadii {
        let rect = rect.normalized();
        let (w, h) = (rect.width(), rect.height());
        let mut r = RectRadii::new(
            self.top_left.max(0.0),
            self.top_right.max(0.0),
            self.bottom_right.max(0.0),
            self.bottom_left.max(0.0),
        );

        let mut scale: f64 = 1.0;
        let mut limit = |sum: f64, extent: f64| {
            if sum > 0.0 && sum > extent {
                scale = scale.min(extent / sum);
            }
        };
        limit(r.top_left + r.top_right, w);
        limit(r.bottom_left + r.bottom_right, w);
        limit(r.top_left + r.bottom_left, h);
        limit(r.top_right + r.bottom_right, h);

        if scale < 1.0 {
            r = RectRadii::new(
                r.top_left * scale,
                r.top_right * scale,
                r.bottom_right * scale,
                r.bottom_left * scale,
            );
        }
        r
    }
}

impl From<f64> for RectRadii {
    #[inline]
    fn from(r: f64) -> Self {
        RectRadii::uniform(r)
    }
}

/// Corner radii that may be elliptical: how far each corner's curve reaches
/// across (`x`) and down (`y`), as CSS's `border-radius: 40px / 20px`.
///
/// A corner with either radius zero is square, as in CSS.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CornerRadii {
    pub top_left: Vec2,
    pub top_right: Vec2,
    pub bottom_right: Vec2,
    pub bottom_left: Vec2,
}

impl CornerRadii {
    pub const ZERO: CornerRadii = CornerRadii::uniform(Vec2::new(0.0, 0.0));

    #[inline]
    pub const fn new(
        top_left: Vec2,
        top_right: Vec2,
        bottom_right: Vec2,
        bottom_left: Vec2,
    ) -> Self {
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    #[inline]
    pub const fn uniform(r: Vec2) -> Self {
        Self::new(r, r, r, r)
    }

    /// The radii clockwise from the top left, each corner's `x` then `y`.
    #[inline]
    pub const fn to_array(self) -> [f64; 8] {
        [
            self.top_left.x,
            self.top_left.y,
            self.top_right.x,
            self.top_right.y,
            self.bottom_right.x,
            self.bottom_right.y,
            self.bottom_left.x,
            self.bottom_left.y,
        ]
    }

    /// The inverse of [`CornerRadii::to_array`].
    #[inline]
    pub const fn from_array(r: [f64; 8]) -> Self {
        Self::new(
            Vec2::new(r[0], r[1]),
            Vec2::new(r[2], r[3]),
            Vec2::new(r[4], r[5]),
            Vec2::new(r[6], r[7]),
        )
    }

    #[inline]
    pub fn is_finite(&self) -> bool {
        self.to_array().iter().all(|r| r.is_finite())
    }

    /// Each corner as `f` makes it.
    #[inline]
    pub fn map(self, mut f: impl FnMut(Vec2) -> Vec2) -> CornerRadii {
        CornerRadii::new(
            f(self.top_left),
            f(self.top_right),
            f(self.bottom_right),
            f(self.bottom_left),
        )
    }

    /// Clamps radii into `rect` the way CSS does: a corner with a radius of
    /// zero or less is square, then if any edge's two radii overshoot that
    /// edge, every radius is scaled by the same factor, so each corner keeps
    /// its proportions. Circular radii come out as
    /// [`RectRadii::clamped_to`]'s, to the bit.
    pub fn clamped_to(self, rect: Rect) -> CornerRadii {
        let rect = rect.normalized();
        let (w, h) = (rect.width(), rect.height());
        let r = self.map(|r| {
            if r.x > 0.0 && r.y > 0.0 {
                r
            } else {
                Vec2::new(0.0, 0.0)
            }
        });

        let mut scale: f64 = 1.0;
        let mut limit = |sum: f64, extent: f64| {
            if sum > 0.0 && sum > extent {
                scale = scale.min(extent / sum);
            }
        };
        limit(r.top_left.x + r.top_right.x, w);
        limit(r.bottom_left.x + r.bottom_right.x, w);
        limit(r.top_left.y + r.bottom_left.y, h);
        limit(r.top_right.y + r.bottom_right.y, h);

        if scale < 1.0 {
            r.map(|r| Vec2::new(r.x * scale, r.y * scale))
        } else {
            r
        }
    }
}

impl From<RectRadii> for CornerRadii {
    #[inline]
    fn from(r: RectRadii) -> Self {
        let round = |r| Vec2::new(r, r);
        CornerRadii::new(
            round(r.top_left),
            round(r.top_right),
            round(r.bottom_right),
            round(r.bottom_left),
        )
    }
}

impl From<f64> for CornerRadii {
    #[inline]
    fn from(r: f64) -> Self {
        RectRadii::uniform(r).into()
    }
}

#[cfg(test)]
mod corner_tests {
    use super::*;

    #[test]
    fn circular_corners_clamp_as_rect_radii_do() {
        for (w, h) in [(100.0, 60.0), (7.3, 91.7), (0.0, 5.0)] {
            let rect = Rect::new(1.5, -2.25, 1.5 + w, -2.25 + h);
            for radii in [
                RectRadii::uniform(4.0),
                RectRadii::uniform(77.7),
                RectRadii::new(60.1, 0.0, 3.3, 55.5),
                RectRadii::new(-4.0, 12.0, 40.0, 1e9),
            ] {
                assert_eq!(
                    CornerRadii::from(radii).clamped_to(rect),
                    CornerRadii::from(radii.clamped_to(rect)),
                    "{radii:?} in {rect:?}"
                );
            }
        }
    }

    #[test]
    fn elliptical_corners_clamp_together() {
        // `border-radius: 50%` of a wide box fits exactly.
        let rect = Rect::new(0.0, 0.0, 200.0, 50.0);
        let half = CornerRadii::uniform(Vec2::new(100.0, 25.0));
        assert_eq!(half.clamped_to(rect), half);
        // Twice too tall: every radius of every corner is halved.
        let tall = CornerRadii {
            top_left: Vec2::new(10.0, 60.0),
            bottom_left: Vec2::new(8.0, 40.0),
            top_right: Vec2::new(4.0, 2.0),
            bottom_right: Vec2::new(0.0, 30.0),
        };
        assert_eq!(
            tall.clamped_to(rect),
            CornerRadii {
                top_left: Vec2::new(5.0, 30.0),
                bottom_left: Vec2::new(4.0, 20.0),
                top_right: Vec2::new(2.0, 1.0),
                // One radius of zero squares the corner.
                bottom_right: Vec2::new(0.0, 0.0),
            }
        );
    }

    #[test]
    fn an_array_holds_the_corners_clockwise() {
        let r = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let radii = CornerRadii::from_array(r);
        assert_eq!(radii.bottom_right, Vec2::new(5.0, 6.0));
        assert_eq!(radii.to_array(), r);
        assert!(radii.is_finite());
        assert!(!CornerRadii::from(f64::NAN).is_finite());
    }
}
