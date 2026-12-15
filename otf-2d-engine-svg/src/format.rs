//! Text the writer emits: numbers in one fixed form, escaped XML, base64.
//!
//! Everything here is a pure function of its input, so the same scene always
//! gives the same bytes.

use core::fmt::Write as _;

/// Decimal places for coordinates. A ten-thousandth of a unit is far below
/// anything visible at any sane scale, and printing a fixed count is what
/// keeps the output stable.
pub(crate) const COORD_PLACES: usize = 4;

/// Decimal places for transform coefficients, which multiply coordinates.
pub(crate) const MATRIX_PLACES: usize = 6;

/// Writes `value` with at most `places` decimals: trailing zeros and a
/// trailing point dropped, `-0` written as `0`. The caller has checked that
/// `value` is finite.
pub(crate) fn number(out: &mut String, value: f64, places: usize) {
    let start = out.len();
    let _ = write!(out, "{value:.places$}");
    if out[start..].contains('.') {
        let trimmed = out[start..]
            .trim_end_matches('0')
            .trim_end_matches('.')
            .len();
        out.truncate(start + trimmed);
    }
    if &out[start..] == "-0" {
        out.truncate(start);
        out.push('0');
    }
}

/// A number as its own string, for attribute values built in one go.
pub(crate) fn num(value: f64, places: usize) -> String {
    let mut out = String::new();
    number(&mut out, value, places);
    out
}

/// True for a character XML 1.0 allows in a document at all. The rest
/// cannot even be written as character references.
pub(crate) fn is_xml_char(c: char) -> bool {
    matches!(c,
        '\u{9}' | '\u{A}' | '\u{D}'
        | '\u{20}'..='\u{D7FF}'
        | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}')
}

/// Appends `text` escaped for an attribute value in double quotes, or for
/// element content: both quotes, `&`, `<` and `>` become references, and
/// tab, newline and carriage return become character references so an
/// attribute keeps them. The caller has checked [`is_xml_char`].
pub(crate) fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// Appends `bytes` as standard base64 with padding (RFC 4648 §4).
pub(crate) fn base64(out: &mut String, bytes: &[u8]) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.reserve(bytes.len().div_ceil(3) * 4);
    let (chunks, rest) = bytes.as_chunks::<3>();
    for &[a, b, c] in chunks {
        let n = u32::from(a) << 16 | u32::from(b) << 8 | u32::from(c);
        for shift in [18, 12, 6, 0] {
            out.push(char::from(ALPHABET[(n >> shift & 63) as usize]));
        }
    }
    match *rest {
        [a] => {
            let n = u32::from(a) << 16;
            out.push(char::from(ALPHABET[(n >> 18 & 63) as usize]));
            out.push(char::from(ALPHABET[(n >> 12 & 63) as usize]));
            out.push_str("==");
        }
        [a, b] => {
            let n = u32::from(a) << 16 | u32::from(b) << 8;
            out.push(char::from(ALPHABET[(n >> 18 & 63) as usize]));
            out.push(char::from(ALPHABET[(n >> 12 & 63) as usize]));
            out.push(char::from(ALPHABET[(n >> 6 & 63) as usize]));
            out.push('=');
        }
        _ => {}
    }
}

/// True when `id` is an XML name the writer accepts for an element ID:
/// a letter or `_` first, then letters, digits, `-`, `_` or `.`. Colons are
/// left out because they mean a namespace prefix.
pub(crate) fn is_name(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_one_spelling() {
        let cases = [
            (0.0, "0"),
            (-0.0, "0"),
            (-0.00001, "0"),
            (1.0, "1"),
            (1.5, "1.5"),
            (-2.25, "-2.25"),
            (1.0 / 3.0, "0.3333"),
            (123456.0, "123456"),
            (0.00005, "0.0001"),
        ];
        for (value, text) in cases {
            assert_eq!(num(value, COORD_PLACES), text, "{value}");
        }
        assert_eq!(num(0.1234567, MATRIX_PLACES), "0.123457");
    }

    #[test]
    fn escaping_leaves_no_markup() {
        let mut out = String::new();
        escape(&mut out, "<a href=\"x\" onload='y'>&\t\n\r</a>");
        assert_eq!(
            out,
            "&lt;a href=&quot;x&quot; onload=&apos;y&apos;&gt;&amp;&#9;&#10;&#13;&lt;/a&gt;"
        );
    }

    #[test]
    fn base64_matches_rfc_4648() {
        for (input, output) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            let mut out = String::new();
            base64(&mut out, input.as_bytes());
            assert_eq!(out, output, "{input}");
        }
        let mut out = String::new();
        base64(&mut out, &[0xff, 0xfe, 0xfd]);
        assert_eq!(out, "//79");
    }

    #[test]
    fn names_are_checked() {
        for good in ["a", "_x", "card-1", "title.main", "été"] {
            assert!(is_name(good), "{good}");
        }
        for bad in ["", "1a", "-a", "a b", "a:b", "a\"", "a<"] {
            assert!(!is_name(bad), "{bad}");
        }
    }

    #[test]
    fn xml_chars_exclude_controls() {
        assert!(is_xml_char('\n') && is_xml_char('é') && is_xml_char('😀'));
        assert!(!is_xml_char('\u{0}') && !is_xml_char('\u{1b}') && !is_xml_char('\u{FFFE}'));
    }
}
