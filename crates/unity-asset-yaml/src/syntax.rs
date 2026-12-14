//! Line-level syntax helpers of the block parser: sequence dashes, comments, plain-scalar
//! ends and `key: value` splitting.

use crate::error::{ParseError, Res};
use crate::node::QuoteStyle;
use crate::quoted::{decode_quoted, quote_end};

pub(crate) fn is_seq_entry(t: &str) -> bool {
    t == "-" || t.starts_with("- ") || t.trim_end() == "-"
}

pub(crate) fn is_comment_or_empty(rest: &str) -> bool {
    let t = rest.trim();
    t.is_empty() || t.starts_with('#')
}

/// Cut a plain scalar at a trailing ` #comment` and trailing blanks.
pub(crate) fn strip_plain(s: &str) -> (&str, bool) {
    let b = s.as_bytes();
    for i in 1..b.len() {
        if b[i] == b'#' && (b[i - 1] == b' ' || b[i - 1] == b'\t') {
            return (s[..i].trim_end(), true);
        }
    }
    (s.trim_end(), false)
}

/// Split `key: rest` and return the decoded key and the offset where `rest` starts.
pub(crate) fn split_key(text: &str) -> Res<Option<(String, usize)>> {
    let Some(&first) = text.as_bytes().first() else {
        return Ok(None);
    };
    let is_value_end = |c: Option<&u8>| matches!(c, None | Some(b' ' | b'\t'));
    let rest_off = |colon: usize| {
        let after = &text[colon + 1..];
        colon + 1 + (after.len() - after.trim_start_matches([' ', '\t']).len())
    };
    match first {
        b'"' | b'\'' => {
            let style = if first == b'"' {
                QuoteStyle::Double
            } else {
                QuoteStyle::Single
            };
            let Some(end) = quote_end(text, 1, style) else {
                return Ok(None);
            };
            if text.as_bytes().get(end) != Some(&b':')
                || !is_value_end(text.as_bytes().get(end + 1))
            {
                return Ok(None);
            }
            let key = decode_quoted(&text[..end]).map_err(|(o, m)| ParseError::new(0, o + 1, m))?;
            Ok(Some((key, rest_off(end))))
        }
        b'{' | b'[' | b'#' | b'|' | b'>' | b'&' | b'*' | b'!' | b'%' | b'@' | b'`' => Ok(None),
        _ => {
            let b = text.as_bytes();
            for i in 0..b.len() {
                if b[i] == b'#' && i > 0 && (b[i - 1] == b' ' || b[i - 1] == b'\t') {
                    return Ok(None);
                }
                if b[i] == b':' && is_value_end(b.get(i + 1)) {
                    let key = text[..i].trim_end();
                    return Ok((!key.is_empty()).then(|| (key.to_owned(), rest_off(i))));
                }
            }
            Ok(None)
        }
    }
}
