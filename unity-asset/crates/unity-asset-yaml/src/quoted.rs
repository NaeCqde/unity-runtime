//! Decoding of quoted and block scalars.

use crate::node::QuoteStyle;

/// A decoding problem: byte offset inside the lexeme and the message.
pub(crate) type QErr = (usize, String);

/// Index just past the closing quote when scanning `s` from byte `from`, or `None` when
/// the quote does not close in `s` (a quoted scalar may continue on the next line).
pub(crate) fn quote_end(s: &str, from: usize, style: QuoteStyle) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        match (style, b[i]) {
            (QuoteStyle::Double, b'\\') => i += 2,
            (QuoteStyle::Double, b'"') => return Some(i + 1),
            (QuoteStyle::Single, b'\'') => {
                if b.get(i + 1) == Some(&b'\'') {
                    i += 2;
                } else {
                    return Some(i + 1);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Fold a line break at the cursor of `it`: surrounding blanks go, one break becomes a
/// space, `n` blank lines become `n - 1` newlines.
fn fold(out: &mut String, keep: usize, it: &mut std::iter::Peekable<std::str::CharIndices<'_>>) {
    while out.len() > keep && out.ends_with([' ', '\t']) {
        out.pop();
    }
    let mut breaks = 1;
    while let Some(&(_, c)) = it.peek() {
        match c {
            ' ' | '\t' => {
                it.next();
            }
            '\n' => {
                breaks += 1;
                it.next();
            }
            _ => break,
        }
    }
    if breaks == 1 {
        out.push(' ');
    } else {
        out.extend(std::iter::repeat_n('\n', breaks - 1));
    }
}

fn hex_escape(
    it: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    digits: usize,
    at: usize,
) -> Result<char, QErr> {
    let mut v = 0u32;
    for _ in 0..digits {
        let d = it
            .next()
            .and_then(|(_, c)| c.to_digit(16))
            .ok_or((at, "invalid hexadecimal escape".to_owned()))?;
        v = v * 16 + d;
    }
    char::from_u32(v).ok_or((at, format!("escape U+{v:X} is not a character")))
}

/// Decode a complete quoted lexeme (opening and closing quote included).
pub(crate) fn decode_quoted(lexeme: &str) -> Result<String, QErr> {
    let style = if lexeme.starts_with('"') {
        QuoteStyle::Double
    } else {
        QuoteStyle::Single
    };
    let inner = lexeme
        .get(1..lexeme.len().saturating_sub(1))
        .ok_or((0, "empty quoted scalar".to_owned()))?;
    let mut out = String::with_capacity(inner.len());
    let mut keep = 0;
    let mut it = inner.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        match (style, c) {
            (QuoteStyle::Single, '\'') => {
                it.next();
                out.push('\'');
            }
            (_, '\n') => fold(&mut out, keep, &mut it),
            (QuoteStyle::Double, '\\') => {
                let at = i + 1;
                let Some((_, e)) = it.next() else {
                    return Err((at, "dangling backslash".to_owned()));
                };
                let ch = match e {
                    '0' => '\0',
                    'a' => '\u{7}',
                    'b' => '\u{8}',
                    't' | '\t' => '\t',
                    'n' => '\n',
                    'v' => '\u{b}',
                    'f' => '\u{c}',
                    'r' => '\r',
                    'e' => '\u{1b}',
                    ' ' | '"' | '/' | '\\' => e,
                    'N' => '\u{85}',
                    '_' => '\u{a0}',
                    'L' => '\u{2028}',
                    'P' => '\u{2029}',
                    'x' => hex_escape(&mut it, 2, at)?,
                    'u' => hex_escape(&mut it, 4, at)?,
                    'U' => hex_escape(&mut it, 8, at)?,
                    '\n' => {
                        while it.next_if(|&(_, w)| w == ' ' || w == '\t').is_some() {}
                        continue;
                    }
                    other => return Err((at, format!("unknown escape '\\{other}'"))),
                };
                out.push(ch);
                keep = out.len();
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// The value of a block scalar from its dedented content lines (trailing blank lines
/// included as empty entries).
pub(crate) fn block_value(lines: &[&str], literal: bool, chomp: Option<char>) -> String {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let body = &lines[..end];
    let trailing = lines.len() - end;
    let mut out = String::new();
    if literal {
        out.push_str(&body.join("\n"));
    } else {
        let mut prev_more: Option<bool> = None;
        let mut blanks = 0;
        for l in body {
            if l.is_empty() {
                blanks += 1;
                continue;
            }
            let more = l.starts_with([' ', '\t']);
            match prev_more {
                Some(false) if !more && blanks == 0 => out.push(' '),
                Some(p) if p || more || blanks == 0 => {
                    out.push('\n');
                    out.extend(std::iter::repeat_n('\n', blanks));
                }
                _ => out.extend(std::iter::repeat_n('\n', blanks)),
            }
            out.push_str(l);
            prev_more = Some(more);
            blanks = 0;
        }
    }
    match chomp {
        Some('-') => {}
        Some('+') => {
            if !body.is_empty() {
                out.push('\n');
            }
            out.extend(std::iter::repeat_n('\n', trailing));
        }
        _ => {
            if !body.is_empty() {
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{block_value, decode_quoted, quote_end};
    use crate::node::QuoteStyle;

    #[test]
    fn decodes_escapes_and_folds() {
        assert_eq!(decode_quoted(r#""a\nb\u00e9\x41""#).unwrap(), "a\nbéA");
        assert_eq!(decode_quoted("'it''s'").unwrap(), "it's");
        assert_eq!(decode_quoted("\"a\n   b\"").unwrap(), "a b");
        assert_eq!(decode_quoted("\"a\n\n   b\"").unwrap(), "a\nb");
        assert_eq!(decode_quoted("\"a\\\n   b\"").unwrap(), "ab");
        assert!(decode_quoted(r#""\q""#).is_err());
        assert!(decode_quoted(r#""\u12""#).is_err());
    }

    #[test]
    fn finds_quote_ends() {
        assert_eq!(quote_end("\"ab\\\"c\" x", 1, QuoteStyle::Double), Some(7));
        assert_eq!(quote_end("'a''b' x", 1, QuoteStyle::Single), Some(6));
        assert_eq!(quote_end("\"open", 1, QuoteStyle::Double), None);
    }

    #[test]
    fn block_scalars() {
        assert_eq!(block_value(&["a", "b"], true, None), "a\nb\n");
        assert_eq!(block_value(&["a", "b"], true, Some('-')), "a\nb");
        assert_eq!(block_value(&["a", "", ""], true, Some('+')), "a\n\n\n");
        assert_eq!(block_value(&["a", "b", "", "c"], false, None), "a b\nc\n");
    }
}
