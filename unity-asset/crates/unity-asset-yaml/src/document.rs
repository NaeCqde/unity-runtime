//! Unity documents: `--- !u!<class> &<fileId>` framing around one `Type:` mapping.

use crate::error::{ParseError, Res};
use crate::lines::{self, Line};
use crate::node::Node;
use crate::parser::Parser;
use crate::span::Span;
use anyhow::Result;

/// The two directive lines every Unity text asset starts with.
pub const HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";

/// One object of a Unity text asset.
#[derive(Clone, Debug)]
pub struct UnityDocument {
    /// Unity class id from `!u!<id>` (1 = GameObject, 4 = Transform, ...).
    pub class_id: i32,
    /// The object's file id from `&<id>` (may be negative).
    pub file_id: i64,
    /// The class name, the single top-level key (`GameObject`).
    pub r#type: String,
    /// True when the header carries `stripped` (prefab-instance placeholder objects).
    pub stripped: bool,
    /// The value under the type key: normally a block mapping of the fields.
    pub body: Node,
    /// Where every node of `body` sits in the document's own text (see [`Span`]).
    spans: Span,
}

impl PartialEq for UnityDocument {
    /// Equality of the fields only: spans are where the text put them, not what it says, so a
    /// document built in code equals the same document parsed from text.
    fn eq(&self, other: &Self) -> bool {
        self.class_id == other.class_id
            && self.file_id == other.file_id
            && self.r#type == other.r#type
            && self.stripped == other.stripped
            && self.body == other.body
    }
}

impl UnityDocument {
    /// A regular (non-stripped) document.
    pub fn new(class_id: i32, file_id: i64, r#type: impl Into<String>, body: Node) -> Self {
        UnityDocument {
            class_id,
            file_id,
            r#type: r#type.into(),
            stripped: false,
            body,
            spans: Span::unknown(),
        }
    }

    /// Where each node of [`UnityDocument::body`] sits in this document's own text.
    pub fn spans(&self) -> &Span {
        &self.spans
    }
}

fn parse_header(line: &Line<'_>) -> Res<(i32, i64, bool)> {
    let at = |off: usize, msg: String| ParseError::new(line.no, off + 1, msg);
    let rest = &line.full[3..];
    let mut tokens = rest.split_whitespace().map(|t| {
        let off = t.as_ptr() as usize - line.full.as_ptr() as usize;
        (t, off)
    });
    let bad = || at(3, "expected '--- !u!<class id> &<file id>'".to_owned());
    let (tag, tag_off) = tokens.next().ok_or_else(bad)?;
    let class_id = tag
        .strip_prefix("!u!")
        .and_then(|c| c.parse::<i32>().ok())
        .ok_or_else(|| {
            at(
                tag_off,
                format!("bad tag '{tag}', expected '!u!<class id>'"),
            )
        })?;
    let (anchor, anchor_off) = tokens.next().ok_or_else(bad)?;
    let file_id = anchor
        .strip_prefix('&')
        .and_then(|c| c.parse::<i64>().ok())
        .ok_or_else(|| {
            at(
                anchor_off,
                format!("bad anchor '{anchor}', expected '&<file id>'"),
            )
        })?;
    let stripped = match tokens.next() {
        None => false,
        Some(("stripped", _)) => true,
        Some((t, off)) => return Err(at(off, format!("unexpected '{t}' in document header"))),
    };
    if let Some((t, off)) = tokens.next() {
        return Err(at(off, format!("unexpected '{t}' in document header")));
    }
    Ok((class_id, file_id, stripped))
}

fn check_directive(line: &Line<'_>) -> Res<()> {
    let ok = line.full.starts_with("%YAML ") || line.full.starts_with("%TAG ");
    if ok {
        Ok(())
    } else {
        Err(ParseError::new(line.no, 1, "unknown directive"))
    }
}

fn parse_body(lines: &[Line<'_>], header: &Line<'_>, h: (i32, i64, bool)) -> Res<UnityDocument> {
    let mut parser = Parser::new(lines.to_vec());
    let Some(mut root) = parser.parse_root()? else {
        return Err(ParseError::new(header.no, 1, "document has no content"));
    };
    // Spans come out of the parser in whole-text offsets; a document's spans address its own
    // chunk, which starts at its `---` header line.
    root.span.rebase(header.start);
    let Node::Map(mut entries) = root.node else {
        return Err(ParseError::new(
            header.no + 1,
            1,
            "a Unity document must be a mapping with one `Type:` key",
        ));
    };
    if entries.len() != 1 {
        return Err(ParseError::new(
            header.no + 1,
            1,
            format!(
                "expected exactly one top-level key, found {}",
                entries.len()
            ),
        ));
    }
    let (r#type, body) = entries.remove(0);
    let spans = root
        .span
        .get(&r#type)
        .cloned()
        .unwrap_or_else(Span::unknown);
    Ok(UnityDocument {
        class_id: h.0,
        file_id: h.1,
        r#type,
        stripped: h.2,
        body,
        spans,
    })
}

/// Parse a Unity text asset into its documents (an empty or directive-only text gives
/// an empty vector).
pub fn parse(text: &str) -> Result<Vec<UnityDocument>> {
    let all = lines::split(text);
    let mut i = 0;
    while let Some(l) = all.get(i) {
        if l.is_doc_start() {
            break;
        }
        if l.full.starts_with('%') {
            check_directive(l)?;
        } else if !(l.is_blank() || l.is_comment()) {
            return Err(ParseError::new(
                l.no,
                l.col + 1,
                "expected a '%YAML' directive or a '---' document header",
            )
            .into());
        }
        i += 1;
    }
    let mut docs = Vec::new();
    while i < all.len() {
        let header = all[i];
        let h = parse_header(&header)?;
        let start = i + 1;
        let mut end = start;
        while end < all.len() && !all[end].is_doc_start() {
            end += 1;
        }
        docs.push(parse_body(&all[start..end], &header, h)?);
        i = end;
    }
    Ok(docs)
}
