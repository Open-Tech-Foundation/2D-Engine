//! SVG path data (Doc 05 DQ-1): `"M0 0 L10 10 Z"`, as in an SVG `d`
//! attribute or a Canvas `Path2D`.
//!
//! Every command of SVG 1.1 §8.3 and SVG 2: `M L H V C S Q T A Z`, absolute
//! and relative, with implicit repeats, compact numbers (`-1-2`, `.5.5`) and
//! arc flags without separators.

use core::f64::consts::TAU;

use otf_2d_engine_geom::{Path, PathBuilder, Point, Vec2};

use crate::css::{SyntaxError, read_number};

/// Parses SVG path data into a path.
///
/// An empty string is an empty path. Arcs become cubics; an arc with a zero
/// radius is a line, and radii too small to reach the end point are scaled
/// up, as SVG says (§F.6.6).
pub fn parse_path(data: &str) -> Result<Path, SyntaxError> {
    match parse_path_limited(data, usize::MAX) {
        Ok(path) => Ok(path),
        Err(PathError::Syntax(error)) => Err(error),
        Err(PathError::TooMany) => Err(SyntaxError {
            offset: data.len(),
            reason: "too many commands",
        }),
    }
}

pub(crate) enum PathError {
    Syntax(SyntaxError),
    /// More segments than the limit: stopped there rather than building a
    /// path the caller will refuse.
    TooMany,
}

impl From<SyntaxError> for PathError {
    fn from(error: SyntaxError) -> PathError {
        PathError::Syntax(error)
    }
}

/// [`parse_path`], refusing once more than `limit` segments are read.
pub(crate) fn parse_path_limited(data: &str, limit: usize) -> Result<Path, PathError> {
    let mut parser = Parser {
        bytes: data.as_bytes(),
        at: 0,
    };
    let mut builder = PathBuilder::new();
    let mut current = Point::new(0.0, 0.0);
    let mut start = current;
    // The reflected control point for `S` and `T`, and which kind set it.
    let mut last_cubic: Option<Point> = None;
    let mut last_quad: Option<Point> = None;
    let mut command: Option<u8> = None;
    let mut open = false;
    let mut segments = 0usize;

    loop {
        parser.skip_space();
        let Some(&byte) = parser.bytes.get(parser.at) else {
            break;
        };
        let letter = if byte.is_ascii_alphabetic() {
            parser.at += 1;
            byte
        } else {
            // A number repeats the last command; after a move, as a line.
            match command {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(b'Z' | b'z') | None => {
                    return Err(parser.error("expected a command").into());
                }
                Some(other) => other,
            }
        };
        if command.is_none() && !matches!(letter, b'M' | b'm') {
            return Err(SyntaxError {
                offset: parser.at - 1,
                reason: "path data must start with `M` or `m`",
            }
            .into());
        }
        segments += 1;
        if segments > limit {
            return Err(PathError::TooMany);
        }
        let relative = letter.is_ascii_lowercase();
        let base = if relative {
            current.to_vec2()
        } else {
            Vec2::new(0.0, 0.0)
        };
        let point = |parser: &mut Parser<'_>| -> Result<Point, SyntaxError> {
            let x = parser.number()?;
            let y = parser.number()?;
            Ok(Point::new(x, y) + base)
        };
        // After `Z` the next drawing command starts at the subpath's start.
        if !open && !matches!(letter, b'M' | b'm' | b'Z' | b'z') {
            builder.move_to(current);
            open = true;
        }
        let mut cubic_control = None;
        let mut quad_control = None;
        match letter.to_ascii_uppercase() {
            b'M' => {
                current = point(&mut parser)?;
                start = current;
                builder.move_to(current);
                open = true;
            }
            b'L' => {
                current = point(&mut parser)?;
                builder.line_to(current);
            }
            b'H' => {
                let x = parser.number()?;
                current = Point::new(if relative { current.x + x } else { x }, current.y);
                builder.line_to(current);
            }
            b'V' => {
                let y = parser.number()?;
                current = Point::new(current.x, if relative { current.y + y } else { y });
                builder.line_to(current);
            }
            b'C' => {
                let c1 = point(&mut parser)?;
                let c2 = point(&mut parser)?;
                current = point(&mut parser)?;
                builder.curve_to(c1, c2, current);
                cubic_control = Some(c2);
            }
            b'S' => {
                let c1 = reflect(last_cubic, current);
                let c2 = point(&mut parser)?;
                current = point(&mut parser)?;
                builder.curve_to(c1, c2, current);
                cubic_control = Some(c2);
            }
            b'Q' => {
                let c = point(&mut parser)?;
                current = point(&mut parser)?;
                builder.quad_to(c, current);
                quad_control = Some(c);
            }
            b'T' => {
                let c = reflect(last_quad, current);
                current = point(&mut parser)?;
                builder.quad_to(c, current);
                quad_control = Some(c);
            }
            b'A' => {
                let rx = parser.number()?;
                let ry = parser.number()?;
                let rotation = parser.number()?;
                let large = parser.flag()?;
                let sweep = parser.flag()?;
                let end = point(&mut parser)?;
                arc(&mut builder, current, end, (rx, ry), rotation, large, sweep);
                current = end;
            }
            b'Z' => {
                builder.close();
                current = start;
                open = false;
            }
            _ => {
                return Err(SyntaxError {
                    offset: parser.at - 1,
                    reason: "unknown path command",
                }
                .into());
            }
        }
        last_cubic = cubic_control;
        last_quad = quad_control;
        command = Some(letter);
    }
    Ok(builder.finish())
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn error(&self, reason: &'static str) -> SyntaxError {
        SyntaxError {
            offset: self.at,
            reason,
        }
    }

    fn skip_space(&mut self) {
        while matches!(
            self.bytes.get(self.at),
            Some(b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
        ) {
            self.at += 1;
        }
    }

    /// Space, then at most one comma, then space: what separates arguments.
    fn skip_separator(&mut self) {
        self.skip_space();
        if self.bytes.get(self.at) == Some(&b',') {
            self.at += 1;
            self.skip_space();
        }
    }

    fn number(&mut self) -> Result<f64, SyntaxError> {
        self.skip_separator();
        let (value, end) =
            read_number(self.bytes, self.at).ok_or_else(|| self.error("expected a number"))?;
        self.at = end;
        Ok(value)
    }

    /// An arc flag: a single `0` or `1`, which needs no separator after it.
    fn flag(&mut self) -> Result<bool, SyntaxError> {
        self.skip_separator();
        let flag = match self.bytes.get(self.at) {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err(self.error("expected an arc flag, 0 or 1")),
        };
        self.at += 1;
        Ok(flag)
    }
}

/// The previous control point mirrored about `current`, or `current` when
/// the previous command was not the same kind of curve.
fn reflect(control: Option<Point>, current: Point) -> Point {
    match control {
        Some(c) => current + (current - c),
        None => current,
    }
}

/// An SVG elliptical arc from `from` to `to`, converted from endpoint to
/// centre form (SVG 1.1 §F.6.5).
fn arc(
    builder: &mut PathBuilder,
    from: Point,
    to: Point,
    radii: (f64, f64),
    rotation_degrees: f64,
    large: bool,
    sweep: bool,
) {
    let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
    if from == to {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        builder.line_to(to);
        return;
    }
    let phi = (rotation_degrees % 360.0).to_radians();
    let (sin, cos) = phi.sin_cos();
    let (dx, dy) = ((from.x - to.x) / 2.0, (from.y - to.y) / 2.0);
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    // Radii too small to span the chord grow until they just do (§F.6.6).
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let (rx2, ry2) = (rx * rx, ry * ry);
    let numerator = rx2 * ry2 - rx2 * y1 * y1 - ry2 * x1 * x1;
    let denominator = rx2 * y1 * y1 + ry2 * x1 * x1;
    let mut coefficient = (numerator / denominator).max(0.0).sqrt();
    if large == sweep {
        coefficient = -coefficient;
    }
    let cx1 = coefficient * rx * y1 / ry;
    let cy1 = -coefficient * ry * x1 / rx;
    let center = Point::new(
        cos * cx1 - sin * cy1 + (from.x + to.x) / 2.0,
        sin * cx1 + cos * cy1 + (from.y + to.y) / 2.0,
    );
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let start = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut extent = angle(
        (x1 - cx1) / rx,
        (y1 - cy1) / ry,
        (-x1 - cx1) / rx,
        (-y1 - cy1) / ry,
    );
    if !sweep && extent > 0.0 {
        extent -= TAU;
    } else if sweep && extent < 0.0 {
        extent += TAU;
    }
    if !extent.is_finite() || !center.is_finite() {
        // Degenerate beyond rescue (radii near overflow): draw the chord.
        builder.line_to(to);
        return;
    }
    builder.arc_to(center, Vec2::new(rx, ry), phi, start, extent);
}
