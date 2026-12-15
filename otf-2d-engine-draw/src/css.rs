//! CSS colour syntax (Doc 05 DQ-2): what a JS caller writes for a fill.
//!
//! `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()`, `hsl()`/`hsla()`
//! in both the comma and the space syntax, CSS Color 4 `oklab()` and
//! `oklch()` (Tailwind v4's palette), the named colours and `transparent`,
//! and CSS Color 5 `device-cmyk()` for print. Canvas 2D's `fillStyle` takes
//! the same strings.

use core::fmt;
use core::str::FromStr;

use otf_2d_engine_color::{Cmyk, Color, alpha8_to_f32, srgb_to_linear, srgb8_to_linear};

use crate::model::Ink;

/// Where a string stopped making sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxError {
    /// Byte offset into the string.
    pub offset: usize,
    /// What was wrong there.
    pub reason: &'static str,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.reason, self.offset)
    }
}

impl std::error::Error for SyntaxError {}

/// Parses a CSS colour. `device-cmyk()` gives [`Ink::Cmyk`]; everything else
/// gives [`Ink::Rgb`] in sRGB.
///
/// Out-of-range components are clamped, as CSS clamps them. An `oklab()` or
/// `oklch()` colour outside the sRGB gamut is not: it keeps its linear sRGB
/// components outside `0..=1` (extended sRGB, D-87), and a pixel is clamped
/// only when it is written to an 8-bit target. `currentcolor` and the system colours need a context this crate does not
/// have, and are errors.
pub fn parse_color(text: &str) -> Result<Ink, SyntaxError> {
    let start = text.len() - text.trim_start().len();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(SyntaxError {
            offset: start,
            reason: "expected a colour",
        });
    }
    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex(hex, start + 1).map(Ink::Rgb);
    }
    if let Some(open) = trimmed.find('(') {
        let name = trimmed[..open].trim_end().to_ascii_lowercase();
        let Some(body) = trimmed[open + 1..].strip_suffix(')') else {
            return Err(SyntaxError {
                offset: start + trimmed.len(),
                reason: "expected `)`",
            });
        };
        let components = if name == "device-cmyk" { 4 } else { 3 };
        let args = Args::parse(body, start + open + 1, components)?;
        return match name.as_str() {
            "rgb" | "rgba" => rgb(&args).map(Ink::Rgb),
            "hsl" | "hsla" => hsl(&args).map(Ink::Rgb),
            "oklab" => oklab(&args).map(Ink::Rgb),
            "oklch" => oklch(&args).map(Ink::Rgb),
            "device-cmyk" => cmyk(&args).map(Ink::Cmyk),
            _ => Err(SyntaxError {
                offset: start,
                reason: "unknown colour function",
            }),
        };
    }
    let name = trimmed.to_ascii_lowercase();
    if name == "transparent" {
        return Ok(Ink::Rgb(Color::TRANSPARENT));
    }
    match NAMED.binary_search_by(|(known, _)| (*known).cmp(name.as_str())) {
        Ok(index) => {
            let rgb = NAMED[index].1;
            Ok(Ink::Rgb(Color::from_srgb8(
                (rgb >> 16) as u8,
                (rgb >> 8) as u8,
                rgb as u8,
                255,
            )))
        }
        Err(_) => Err(SyntaxError {
            offset: start,
            reason: "unknown colour name",
        }),
    }
}

impl FromStr for Ink {
    type Err = SyntaxError;

    fn from_str(text: &str) -> Result<Ink, SyntaxError> {
        parse_color(text)
    }
}

fn parse_hex(hex: &str, offset: usize) -> Result<Color, SyntaxError> {
    let mut digits = [0u8; 8];
    for (index, byte) in hex.bytes().enumerate() {
        let value = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => {
                return Err(SyntaxError {
                    offset: offset + index,
                    reason: "expected a hex digit",
                });
            }
        };
        if index < 8 {
            digits[index] = value;
        }
    }
    let pair = |i: usize| digits[i] * 16 + digits[i + 1];
    let single = |i: usize| digits[i] * 17;
    let (r, g, b, a) = match hex.len() {
        3 => (single(0), single(1), single(2), 255),
        4 => (single(0), single(1), single(2), single(3)),
        6 => (pair(0), pair(2), pair(4), 255),
        8 => (pair(0), pair(2), pair(4), pair(6)),
        _ => {
            return Err(SyntaxError {
                offset,
                reason: "expected 3, 4, 6 or 8 hex digits",
            });
        }
    };
    Ok(Color::from_srgb8(r, g, b, a))
}

/// One argument of a colour function.
#[derive(Clone, Copy)]
struct Arg {
    value: f64,
    unit: Unit,
    offset: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Number,
    Percent,
    Degrees,
    /// `none`: a missing component, which counts as zero.
    None,
}

/// A colour function's arguments: the components, then the alpha if any.
struct Args {
    components: Vec<Arg>,
    alpha: Option<Arg>,
    /// Written in the legacy comma syntax, which CSS Color 4 gives only
    /// `rgb()` and `hsl()`.
    legacy: bool,
    /// Just inside the `(`, for errors about the count.
    offset: usize,
}

impl Args {
    /// Reads either `a, b, c[, alpha]` or `a b c[ / alpha]`, for a function
    /// of `components` components.
    fn parse(body: &str, offset: usize, components: usize) -> Result<Args, SyntaxError> {
        let bytes = body.as_bytes();
        let mut values = Vec::new();
        let mut commas = 0;
        let mut slash = None;
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => i += 1,
                b',' => {
                    commas += 1;
                    i += 1;
                }
                b'/' => {
                    if slash.is_some() {
                        return Err(SyntaxError {
                            offset: offset + i,
                            reason: "a second `/`",
                        });
                    }
                    slash = Some(values.len());
                    i += 1;
                }
                _ => {
                    let (arg, end) = read_arg(body, i, offset)?;
                    values.push(arg);
                    i = end;
                }
            }
            if values.len() > 5 {
                return Err(SyntaxError {
                    offset: offset + i,
                    reason: "too many components",
                });
            }
        }
        let error = |reason| Err(SyntaxError { offset, reason });
        if commas > 0 {
            // The legacy syntax: every value comma-separated, no slash.
            if slash.is_some() || commas + 1 != values.len() {
                return error("mixes `,` with spaces or `/`");
            }
            let alpha = (values.len() == components + 1).then(|| values.pop());
            return Ok(Args {
                components: values,
                alpha: alpha.flatten(),
                legacy: true,
                offset,
            });
        }
        match slash {
            Some(at) if at + 1 == values.len() => {
                let alpha = values.pop();
                Ok(Args {
                    components: values,
                    alpha,
                    legacy: false,
                    offset,
                })
            }
            Some(_) => error("expected one alpha after `/`"),
            None => Ok(Args {
                components: values,
                alpha: None,
                legacy: false,
                offset,
            }),
        }
    }

    fn expect<const N: usize>(&self) -> Result<[Arg; N], SyntaxError> {
        <[Arg; N]>::try_from(self.components.as_slice()).map_err(|_| SyntaxError {
            offset: self.offset,
            reason: if N == 3 {
                "expected 3 components"
            } else {
                "expected 4 components"
            },
        })
    }

    /// The alpha in `0..=1`: a number or a percentage; 1 if absent.
    fn alpha(&self) -> Result<f32, SyntaxError> {
        match self.alpha {
            None => Ok(1.0),
            Some(arg) => Ok(fraction(arg, 1.0)? as f32),
        }
    }
}

/// Reads a number with an optional `%` or angle unit, or `none`.
fn read_arg(body: &str, start: usize, offset: usize) -> Result<(Arg, usize), SyntaxError> {
    let bytes = body.as_bytes();
    // Bytes, not a `str` slice: four bytes on may fall inside a character.
    if bytes
        .get(start..start.saturating_add(4))
        .is_some_and(|word| word.eq_ignore_ascii_case(b"none"))
    {
        return Ok((
            Arg {
                value: 0.0,
                unit: Unit::None,
                offset: offset + start,
            },
            start + 4,
        ));
    }
    let Some((value, mut end)) = read_number(bytes, start) else {
        return Err(SyntaxError {
            offset: offset + start,
            reason: "expected a number",
        });
    };
    let mut unit = Unit::Number;
    let mut value = value;
    if bytes.get(end) == Some(&b'%') {
        unit = Unit::Percent;
        end += 1;
    } else {
        let rest = &body[end..];
        let word_len = rest.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        if word_len > 0 {
            let factor = match rest[..word_len].to_ascii_lowercase().as_str() {
                "deg" => 1.0,
                "grad" => 0.9,
                "rad" => 180.0 / core::f64::consts::PI,
                "turn" => 360.0,
                _ => {
                    return Err(SyntaxError {
                        offset: offset + end,
                        reason: "unknown unit",
                    });
                }
            };
            value *= factor;
            unit = Unit::Degrees;
            end += word_len;
        }
    }
    Ok((
        Arg {
            value,
            unit,
            offset: offset + start,
        },
        end,
    ))
}

/// Reads a CSS or SVG number at `start`: sign, digits, a fraction and an
/// exponent. `None` when there is no number there.
pub(crate) fn read_number(bytes: &[u8], start: usize) -> Option<(f64, usize)> {
    let mut i = start;
    if matches!(bytes.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits_start = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    let mut digits = i - digits_start;
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            while bytes.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            i = j;
        }
    }
    let text = core::str::from_utf8(&bytes[start..i]).ok()?;
    let value: f64 = text.parse().ok()?;
    value.is_finite().then_some((value, i))
}

/// A component as a fraction of `full`, clamped to `0..=1`: a number out of
/// `full`, or a percentage.
fn fraction(arg: Arg, full: f64) -> Result<f64, SyntaxError> {
    let value = match arg.unit {
        Unit::Number => arg.value / full,
        Unit::Percent => arg.value / 100.0,
        Unit::None => 0.0,
        Unit::Degrees => {
            return Err(SyntaxError {
                offset: arg.offset,
                reason: "an angle where a number or percentage belongs",
            });
        }
    };
    Ok(value.clamp(0.0, 1.0))
}

/// sRGB components in `0..=1` and straight alpha to a colour. A component
/// that is a whole byte goes through the 8-bit path, so `rgb(100% 0% 0%)`
/// and `#f00` are the same colour exactly.
fn srgb_color(r: f64, g: f64, b: f64, alpha: f32) -> Color {
    let linear = |c: f64| {
        let byte = c * 255.0;
        if (byte - byte.round()).abs() < 1e-6 {
            srgb8_to_linear(byte.round() as u8)
        } else {
            srgb_to_linear(c as f32)
        }
    };
    Color::from_rgba_f32(linear(r), linear(g), linear(b), snap_alpha(alpha))
}

/// An alpha that is a whole byte becomes that byte's value exactly, so
/// `/ 0.2` and a hex `33` agree.
fn snap_alpha(alpha: f32) -> f32 {
    let alpha_byte = alpha * 255.0;
    if (alpha_byte - alpha_byte.round()).abs() < 1e-4 {
        alpha8_to_f32(alpha_byte.round() as u8)
    } else {
        alpha
    }
}

fn rgb(args: &Args) -> Result<Color, SyntaxError> {
    let [r, g, b] = args.expect()?;
    Ok(srgb_color(
        fraction(r, 255.0)?,
        fraction(g, 255.0)?,
        fraction(b, 255.0)?,
        args.alpha()?,
    ))
}

fn hsl(args: &Args) -> Result<Color, SyntaxError> {
    let [h, s, l] = args.expect()?;
    let hue = match h.unit {
        Unit::Number | Unit::Degrees => h.value,
        Unit::None => 0.0,
        Unit::Percent => {
            return Err(SyntaxError {
                offset: h.offset,
                reason: "a hue is a number or an angle",
            });
        }
    };
    // Saturation and lightness are percentages; the modern syntax also
    // takes plain numbers, meaning the same.
    let percent = |arg: &Arg| match arg.unit {
        Unit::Number => Ok((arg.value / 100.0).clamp(0.0, 1.0)),
        _ => fraction(*arg, 100.0),
    };
    let (s, l) = (percent(&s)?, percent(&l)?);
    // CSS Color 4 §7.1.
    let hue = hue.rem_euclid(360.0);
    let channel = |n: f64| {
        let k = (n + hue / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Ok(srgb_color(
        channel(0.0),
        channel(8.0),
        channel(4.0),
        args.alpha()?,
    ))
}

/// `oklab()` and `oklch()` have only the space syntax.
fn modern(args: &Args) -> Result<(), SyntaxError> {
    if args.legacy {
        Err(SyntaxError {
            offset: args.offset,
            reason: "takes no commas",
        })
    } else {
        Ok(())
    }
}

/// A number or a percentage where 100% is `full`; `none` is zero.
fn scaled(arg: Arg, full: f64) -> Result<f64, SyntaxError> {
    match arg.unit {
        Unit::Number => Ok(arg.value),
        Unit::Percent => Ok(arg.value / 100.0 * full),
        Unit::None => Ok(0.0),
        Unit::Degrees => Err(SyntaxError {
            offset: arg.offset,
            reason: "an angle where a number or percentage belongs",
        }),
    }
}

/// Oklab lightness: a number in `0..=1` or a percentage, clamped.
fn lightness(arg: Arg) -> Result<f64, SyntaxError> {
    Ok(scaled(arg, 1.0)?.clamp(0.0, 1.0))
}

/// Oklab to linear-light sRGB, by Björn Ottosson's matrices (CSS Color 4
/// §8.2). Out-of-gamut results stay outside `0..=1`; a result too large for
/// an `f32` is an error at `offset`.
fn oklab_color(l: f64, a: f64, b: f64, alpha: f32, offset: usize) -> Result<Color, SyntaxError> {
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3;
    let (r, g, b) = (r as f32, g as f32, b as f32);
    if !(r.is_finite() && g.is_finite() && b.is_finite()) {
        return Err(SyntaxError {
            offset,
            reason: "a colour too far outside any gamut",
        });
    }
    Ok(Color::from_rgba_f32(r, g, b, snap_alpha(alpha)))
}

/// `oklab(L a b [/ alpha])`: `L` in `0..=1` or a percentage; `a` and `b`
/// numbers, or percentages where 100% is 0.4.
fn oklab(args: &Args) -> Result<Color, SyntaxError> {
    modern(args)?;
    let [l, a, b] = args.expect()?;
    oklab_color(
        lightness(l)?,
        scaled(a, 0.4)?,
        scaled(b, 0.4)?,
        args.alpha()?,
        args.offset,
    )
}

/// `oklch(L C H [/ alpha])`: `L` as in `oklab()`; `C` a number, or a
/// percentage where 100% is 0.4, clamped at zero; `H` a number of degrees or
/// an angle.
fn oklch(args: &Args) -> Result<Color, SyntaxError> {
    modern(args)?;
    let [l, c, h] = args.expect()?;
    let chroma = scaled(c, 0.4)?.max(0.0);
    let hue = match h.unit {
        Unit::Number | Unit::Degrees => h.value,
        Unit::None => 0.0,
        Unit::Percent => {
            return Err(SyntaxError {
                offset: h.offset,
                reason: "a hue is a number or an angle",
            });
        }
    };
    let (sin, cos) = hue.rem_euclid(360.0).to_radians().sin_cos();
    oklab_color(
        lightness(l)?,
        chroma * cos,
        chroma * sin,
        args.alpha()?,
        args.offset,
    )
}

fn cmyk(args: &Args) -> Result<Cmyk, SyntaxError> {
    let [c, m, y, k] = args.expect()?;
    let mut color = Cmyk::new(
        fraction(c, 1.0)? as f32,
        fraction(m, 1.0)? as f32,
        fraction(y, 1.0)? as f32,
        fraction(k, 1.0)? as f32,
    );
    color.a = args.alpha()?;
    Ok(color)
}

/// CSS named colours, sorted for a binary search, as `0xRRGGBB`.
static NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_named_colours_are_sorted_and_unique() {
        assert!(NAMED.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}
