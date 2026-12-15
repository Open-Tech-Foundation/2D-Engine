//! The CSS `font` shorthand (Doc 05 DQ-2): what Canvas 2D's `ctx.font` and a
//! JS caller's text style write, such as `italic bold 16px/1.5 Inter,
//! sans-serif`.

use core::str::FromStr;

use otf_fonts_core::{Family, Generic};

use crate::css::SyntaxError;
use crate::model::{FontSpec, FontStyle};

/// A parsed CSS `font` value: the font, and the line height it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct CssFont {
    /// Families, size, weight, style and stretch.
    pub font: FontSpec,
    /// The line height after the size (`16px/1.5`), as a multiple of the
    /// size, what [`TextBox::line_height`](crate::TextBox::line_height)
    /// takes. `None` when it is absent or `normal`.
    pub line_height: Option<f32>,
}

impl FromStr for CssFont {
    type Err = SyntaxError;

    fn from_str(text: &str) -> Result<CssFont, SyntaxError> {
        parse_font(text)
    }
}

/// Parses the CSS `font` shorthand:
/// `[style || variant || weight || stretch] size[/line-height] family, …`.
///
/// - style: `normal`, `italic`, `oblique` with an optional angle
///   (`oblique 10deg`)
/// - variant: `normal` only; `small-caps` is an error, as no font
///   synthesis for it exists here
/// - weight: `normal`, `bold`, `bolder`, `lighter` (against a regular
///   parent, as Canvas resolves them) or a number `1..=1000`
/// - stretch: `ultra-condensed` … `ultra-expanded`
/// - size: an absolute length (`px`, `pt`, `pc`, `in`, `cm`, `mm`, `q`) or
///   a keyword (`xx-small` … `xxx-large`); lengths are CSS pixels, which
///   are scene units. Relative sizes (`em`, `%`, `larger`) need a parent
///   this crate does not have, and are errors
/// - line height: `normal`, a number, a percentage or an absolute length
/// - families: quoted names, unquoted names of one or more words, and the
///   generic families (`serif`, `sans-serif`, `monospace`, `cursive`,
///   `fantasy`, `system-ui`, `emoji`, `math`)
///
/// System fonts (`caption`, `menu`, …) and the CSS-wide keywords are
/// errors. An error names the byte where the value stopped making sense.
pub fn parse_font(text: &str) -> Result<CssFont, SyntaxError> {
    let mut scan = Scan { text, at: 0 };
    let mut spec = FontSpec::new("", 1.0);
    spec.families.clear();
    let (mut style, mut weight, mut stretch) = (false, false, false);
    let mut prefixes = 0;

    // Everything up to the size: up to four keywords, in any order.
    let (size, size_at) = loop {
        scan.space();
        let at = scan.at;
        let word = scan.word();
        if word.is_empty() {
            return Err(scan.error(at, "expected a font size"));
        }
        let lower = word.to_ascii_lowercase();
        if let Some(size) = size_keyword(&lower) {
            break (size, at);
        }
        if word.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '+' || c == '-')
            && !is_number(word)
        {
            break (length(word, at)?, at);
        }
        if prefixes == 4 {
            return Err(scan.error(at, "expected a font size"));
        }
        prefixes += 1;
        match lower.as_str() {
            // `normal` sets whichever of the four is still unset.
            "normal" => {}
            "italic" if !style => {
                style = true;
                spec.style = FontStyle::Italic;
            }
            "oblique" if !style => {
                style = true;
                spec.style = FontStyle::Oblique { angle: None };
                let save = scan.at;
                scan.space();
                let angle_at = scan.at;
                let next = scan.word();
                match angle(next) {
                    Some(Ok(angle)) => spec.style = FontStyle::Oblique { angle: Some(angle) },
                    Some(Err(reason)) => return Err(scan.error(angle_at, reason)),
                    None => scan.at = save,
                }
            }
            "small-caps" => {
                return Err(scan.error(at, "`small-caps` is not supported"));
            }
            "bold" | "bolder" | "lighter" if !weight => {
                weight = true;
                spec.weight = match lower.as_str() {
                    "bold" | "bolder" => 700.0,
                    _ => 100.0,
                };
            }
            _ if !weight && is_number(word) => {
                weight = true;
                let value: f32 = word
                    .parse()
                    .map_err(|_| scan.error(at, "expected a weight"))?;
                if !(1.0..=1000.0).contains(&value) {
                    return Err(scan.error(at, "a font weight must be between 1 and 1000"));
                }
                spec.weight = value;
            }
            _ if !stretch && stretch_keyword(&lower).is_some() => {
                stretch = true;
                spec.stretch = stretch_keyword(&lower).unwrap_or(100.0);
            }
            "caption" | "icon" | "menu" | "message-box" | "small-caption" | "status-bar"
                if prefixes == 1 =>
            {
                return Err(scan.error(at, "system fonts are not supported"));
            }
            "inherit" | "initial" | "unset" | "revert" | "revert-layer" if prefixes == 1 => {
                return Err(scan.error(at, "a CSS-wide keyword needs a context"));
            }
            _ => return Err(scan.error(at, "expected a font style, weight, stretch or size")),
        }
    };
    if !(size.is_finite() && size > 0.0) {
        return Err(scan.error(size_at, "a font size must be greater than 0"));
    }
    spec.size = size;

    // An optional line height.
    let mut line_height = None;
    scan.space();
    if scan.eat('/') {
        scan.space();
        let at = scan.at;
        let word = scan.word();
        line_height = match word.to_ascii_lowercase().as_str() {
            "normal" => None,
            "" => return Err(scan.error(at, "expected a line height")),
            _ if is_number(word) => Some(number(word, at)?),
            _ => match word.strip_suffix('%') {
                Some(percent) => Some(number(percent, at)? / 100.0),
                None => Some(length(word, at)? / size),
            },
        };
        if let Some(value) = line_height
            && !(value.is_finite() && value >= 0.0)
        {
            return Err(scan.error(at, "a line height must not be negative"));
        }
    }

    // The families.
    loop {
        scan.space();
        spec.families.push(scan.family()?);
        scan.space();
        if scan.done() {
            break;
        }
        if !scan.eat(',') {
            return Err(scan.error(scan.at, "expected `,` between font families"));
        }
    }
    Ok(CssFont {
        font: spec,
        line_height,
    })
}

/// A number with no unit, as CSS writes one.
fn is_number(word: &str) -> bool {
    !word.is_empty()
        && word.parse::<f32>().is_ok()
        && !word.contains(|c: char| c.is_ascii_alphabetic())
}

fn number(word: &str, at: usize) -> Result<f32, SyntaxError> {
    if !is_number(word) {
        return Err(SyntaxError {
            offset: at,
            reason: "expected a number",
        });
    }
    word.parse().map_err(|_| SyntaxError {
        offset: at,
        reason: "expected a number",
    })
}

/// An absolute CSS length, in CSS pixels.
fn length(word: &str, at: usize) -> Result<f32, SyntaxError> {
    let split = word
        .find(|c: char| c.is_ascii_alphabetic() || c == '%')
        .unwrap_or(word.len());
    let (value, unit) = word.split_at(split);
    let value = number(value, at)?;
    let per = match unit.to_ascii_lowercase().as_str() {
        "px" => 1.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "" if value == 0.0 => 0.0,
        "" => {
            return Err(SyntaxError {
                offset: at + split,
                reason: "a length needs a unit",
            });
        }
        "%" | "em" | "rem" | "ex" | "ch" | "cap" | "ic" | "lh" | "rlh" | "vw" | "vh" | "vmin"
        | "vmax" => {
            return Err(SyntaxError {
                offset: at + split,
                reason: "a relative length needs a context this crate does not have",
            });
        }
        _ => {
            return Err(SyntaxError {
                offset: at + split,
                reason: "unknown unit",
            });
        }
    };
    Ok(value * per)
}

/// An oblique angle, in degrees, if `word` is one.
fn angle(word: &str) -> Option<Result<f32, &'static str>> {
    let lower = word.to_ascii_lowercase();
    let (value, per) = if let Some(v) = lower.strip_suffix("deg") {
        (v, 1.0)
    } else if let Some(v) = lower.strip_suffix("grad") {
        (v, 0.9)
    } else if let Some(v) = lower.strip_suffix("rad") {
        (v, 180.0 / core::f32::consts::PI)
    } else {
        (lower.strip_suffix("turn")?, 360.0)
    };
    if !is_number(value) {
        return None;
    }
    let degrees = value.parse::<f32>().ok()? * per;
    Some(if (-90.0..=90.0).contains(&degrees) {
        Ok(degrees)
    } else {
        Err("an oblique angle must be between -90deg and 90deg")
    })
}

/// The absolute-size keywords, in CSS pixels (CSS Fonts 4 §2.5).
fn size_keyword(word: &str) -> Option<f32> {
    Some(match word {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        _ => return None,
    })
}

/// The CSS 3 width keywords, in percent of normal.
fn stretch_keyword(word: &str) -> Option<f32> {
    Some(match word {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        _ => return None,
    })
}

fn generic(word: &str) -> Option<Generic> {
    Some(match word {
        "serif" => Generic::Serif,
        "sans-serif" => Generic::SansSerif,
        "monospace" => Generic::Monospace,
        "cursive" => Generic::Cursive,
        "fantasy" => Generic::Fantasy,
        "system-ui" => Generic::SystemUi,
        "emoji" => Generic::Emoji,
        "math" => Generic::Math,
        _ => return None,
    })
}

struct Scan<'t> {
    text: &'t str,
    at: usize,
}

impl<'t> Scan<'t> {
    fn rest(&self) -> &'t str {
        self.text.get(self.at..).unwrap_or("")
    }

    fn done(&self) -> bool {
        self.rest().is_empty()
    }

    fn space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, c: char) -> bool {
        if self.rest().starts_with(c) {
            self.at += c.len_utf8();
            true
        } else {
            false
        }
    }

    /// Up to the next space, `/` or `,`.
    fn word(&mut self) -> &'t str {
        let rest = self.rest();
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '/' || c == ',')
            .unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn error(&self, offset: usize, reason: &'static str) -> SyntaxError {
        SyntaxError { offset, reason }
    }

    /// One family: a quoted string, or unquoted words joined by one space.
    fn family(&mut self) -> Result<Family, SyntaxError> {
        let at = self.at;
        let rest = self.rest();
        if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let mut name = String::new();
            let mut chars = rest.char_indices().skip(1);
            while let Some((i, c)) = chars.next() {
                if c == quote {
                    self.at += i + 1;
                    if name.trim().is_empty() {
                        return Err(self.error(at, "a font family name must not be empty"));
                    }
                    return Ok(Family::Named(name));
                }
                if c == '\\' {
                    match chars.next() {
                        Some((_, escaped)) => name.push(escaped),
                        None => break,
                    }
                } else {
                    name.push(c);
                }
            }
            return Err(self.error(self.text.len(), "unclosed quoted font family"));
        }
        let mut words: Vec<&str> = Vec::new();
        loop {
            self.space();
            let word_at = self.at;
            let word = self.word();
            if word.is_empty() {
                break;
            }
            if !word
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii())
                || word.starts_with(|c: char| c.is_ascii_digit())
                || word.starts_with("--")
            {
                return Err(self.error(word_at, "an unquoted font family must be identifiers"));
            }
            words.push(word);
        }
        match words.as_slice() {
            [] => Err(self.error(at, "expected a font family")),
            [one] => {
                let lower = one.to_ascii_lowercase();
                if let Some(generic) = generic(&lower) {
                    return Ok(Family::Generic(generic));
                }
                if matches!(
                    lower.as_str(),
                    "inherit" | "initial" | "unset" | "default" | "revert" | "revert-layer"
                ) {
                    return Err(self.error(at, "a CSS-wide keyword is not a font family"));
                }
                Ok(Family::Named((*one).to_owned()))
            }
            many => Ok(Family::Named(many.join(" "))),
        }
    }
}
