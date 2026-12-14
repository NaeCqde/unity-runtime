//! Plain-scalar classification and the encoding rules for newly built scalars.
//!
//! Parsed scalars keep their original spelling (see [`crate::node::Text`] and
//! [`crate::node::Number`]); the functions here only matter for values built in code.

use crate::node::{Node, Number, Text};

/// What a plain (unquoted) scalar reads as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Int,
    Float,
    Bool,
    Str,
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Classify the text of a plain scalar.
pub(crate) fn classify(t: &str) -> Kind {
    match t {
        "" => return Kind::Str,
        "true" | "false" => return Kind::Bool,
        "Infinity" | "-Infinity" | "NaN" => return Kind::Float,
        _ => {}
    }
    if let Some(h) = t.strip_prefix("0x") {
        let hex = !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit());
        return if hex { Kind::Int } else { Kind::Str };
    }
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    if all_digits(body) {
        return Kind::Int;
    }
    if is_decimal_float(body) {
        Kind::Float
    } else {
        Kind::Str
    }
}

/// `digits [. digits] [e[+-]digits]` with a `.` or an exponent and at least one mantissa digit.
fn is_decimal_float(s: &str) -> bool {
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    if let Some(e) = exp {
        let digits = e.strip_prefix(['-', '+']).unwrap_or(e);
        if !all_digits(digits) {
            return false;
        }
    }
    let (int, frac) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    let digits_ok = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if !digits_ok(int) || !frac.is_none_or(digits_ok) {
        return false;
    }
    let has_digit = !int.is_empty() || frac.is_some_and(|f| !f.is_empty());
    has_digit && (frac.is_some() || exp.is_some())
}

/// Build the node a plain scalar with this exact text reads as.
pub(crate) fn plain_node(t: &str) -> Node {
    match classify(t) {
        Kind::Int => Node::Int(Number::from_text(t)),
        Kind::Float => Node::Float(Number::from_text(t)),
        Kind::Bool => Node::Bool(t == "true"),
        Kind::Str => Node::Str(Text::new(t)),
    }
}

/// Shortest decimal digits and decimal exponent of a finite non-zero `{:e}` rendering.
fn digits_exp(sci: &str) -> (bool, String, i32) {
    let (neg, rest) = match sci.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, sci),
    };
    let (mant, exp) = rest.split_once('e').unwrap_or((rest, "0"));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    (neg, digits, exp.parse().unwrap_or(0))
}

/// Lay out `digits`×10^`exp` like C's `%g` with `precision` significant digits.
fn layout(neg: bool, digits: &str, exp: i32, precision: i32) -> String {
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    let n = digits.len() as i32;
    if exp < -4 || exp >= precision {
        out.push_str(&digits[..1]);
        if n > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    } else if exp >= 0 {
        if n <= exp + 1 {
            out.push_str(digits);
            out.extend(std::iter::repeat_n('0', (exp + 1 - n) as usize));
        } else {
            out.push_str(&digits[..(exp + 1) as usize]);
            out.push('.');
            out.push_str(&digits[(exp + 1) as usize..]);
        }
    } else {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-exp - 1) as usize));
        out.push_str(digits);
    }
    out
}

/// Unity's spelling of an `f32`: shortest round-trip digits, `1` for `1.0`, `%g`-style
/// exponents (`1e-05`), `Infinity` / `-Infinity` / `NaN`.
pub fn format_f32(v: f32) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Infinity" } else { "Infinity" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let (neg, digits, exp) = digits_exp(&format!("{v:e}"));
    layout(neg, &digits, exp, 9)
}

/// The `f64` counterpart of [`format_f32`] (17 significant digits before exponent form).
pub fn format_f64(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Infinity" } else { "Infinity" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let (neg, digits, exp) = digits_exp(&format!("{v:e}"));
    layout(neg, &digits, exp, 17)
}

fn is_special_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{85}')
}

/// May `s` be written unquoted and read back as the same string?
pub(crate) fn plain_ok(s: &str, in_flow: bool, allow_number_like: bool) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if !allow_number_like && (classify(s) != Kind::Str || matches!(s, "~" | "null" | "Null")) {
        return false;
    }
    if "[]{},#&*!|>'\"%@`".contains(first) {
        return false;
    }
    let second = s[first.len_utf8()..].chars().next();
    if matches!(first, '-' | '?' | ':') && second.is_none_or(|c| c == ' ' || c == '\t') {
        return false;
    }
    if s.starts_with([' ', '\t']) || s.ends_with([' ', '\t']) || s.chars().any(is_special_char) {
        return false;
    }
    if s.contains(": ") || s.contains(":\t") || s.ends_with(':') || s.contains(" #") {
        return false;
    }
    !(in_flow && s.contains([',', '[', ']', '{', '}']))
}

/// Quote `s` with double quotes and YAML escapes.
pub(crate) fn encode_double(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if is_special_char(c) => {
                let u = c as u32;
                if u <= 0xff {
                    out.push_str(&format!("\\x{u:02X}"));
                } else if u <= 0xffff {
                    out.push_str(&format!("\\u{u:04X}"));
                } else {
                    out.push_str(&format!("\\U{u:08X}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Spell a string for output: plain when safe, else single-quoted, else double-quoted.
pub(crate) fn encode_str(s: &str, in_flow: bool, allow_number_like: bool) -> String {
    if plain_ok(s, in_flow, allow_number_like) {
        s.to_owned()
    } else if s.chars().any(is_special_char) {
        encode_double(s)
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::{classify, encode_str, format_f32, format_f64, Kind};

    #[test]
    fn classifies() {
        assert_eq!(classify("12"), Kind::Int);
        assert_eq!(classify("-12"), Kind::Int);
        assert_eq!(classify("0xFF"), Kind::Int);
        assert_eq!(classify("0.5"), Kind::Float);
        assert_eq!(classify("-1e-05"), Kind::Float);
        assert_eq!(classify("Infinity"), Kind::Float);
        assert_eq!(classify("1.2.3"), Kind::Str);
        assert_eq!(classify("e5"), Kind::Str);
        assert_eq!(classify("."), Kind::Str);
        assert_eq!(classify("true"), Kind::Bool);
        assert_eq!(classify("abc"), Kind::Str);
    }

    #[test]
    fn formats_floats_like_unity() {
        assert_eq!(format_f32(1.0), "1");
        assert_eq!(format_f32(0.33333334), "0.33333334");
        assert_eq!(format_f32(-6.0378227e-7), "-6.0378227e-07");
        assert_eq!(format_f32(1e-5), "1e-05");
        assert_eq!(format_f32(123456.0), "123456");
        assert_eq!(format_f32(1e9), "1e+09");
        assert_eq!(format_f32(f32::INFINITY), "Infinity");
        assert_eq!(format_f64(0.1), "0.1");
        assert_eq!(format_f64(-0.0), "-0");
    }

    #[test]
    fn encodes_strings() {
        assert_eq!(encode_str("abc", false, false), "abc");
        assert_eq!(encode_str("12", false, false), "'12'");
        assert_eq!(encode_str("", false, false), "''");
        assert_eq!(encode_str("a: b", false, false), "'a: b'");
        assert_eq!(encode_str("it's: x", false, false), "'it''s: x'");
        assert_eq!(encode_str("a\nb", false, false), "\"a\\nb\"");
        assert_eq!(encode_str("a,b", true, false), "'a,b'");
        assert_eq!(encode_str("a,b", false, false), "a,b");
    }
}
