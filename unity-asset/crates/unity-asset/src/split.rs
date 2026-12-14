//! Splitting a text asset into its header, its documents and the newlines between them.
//!
//! Unity writes the `%YAML`/`%TAG` header lines once, then one `--- !u!<class> &<id>` marker
//! per object. Whether documents are separated by a blank line is not uniform — a prefab and
//! an asset put one there, a scene writes the next marker right after the previous field — so
//! the separation is kept as data instead of being assumed. Keeping the original chunk of
//! every document is what makes an untouched asset reproducible byte for byte.

/// One text asset cut at its document markers; [`Split::join`] rebuilds the input exactly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// Everything up to the first marker (the two `%` directive lines, plus any newline
    /// before the first marker).
    pub header: String,
    /// One chunk per document: the marker and the fields, ending with a single `\n`.
    pub documents: Vec<String>,
    /// The newlines before each chunk; entry 0 is empty (the header holds them).
    pub separators: Vec<String>,
    /// Newlines after the last document (normally empty; a file may end with a blank line).
    pub tail: String,
}

impl Split {
    /// Rebuild the text: header, then every separator and chunk, then the tail.
    pub fn join(&self) -> String {
        let mut out = self.header.clone();
        for (i, doc) in self.documents.iter().enumerate() {
            if let Some(sep) = self.separators.get(i) {
                out.push_str(sep);
            }
            out.push_str(doc);
        }
        out.push_str(&self.tail);
        out
    }

    /// The chunk of one document, for a reader that wants the original spelling.
    pub fn document(&self, index: usize) -> Option<&str> {
        self.documents.get(index).map(String::as_str)
    }
}

/// Cut a text asset at its `--- ` markers; `split(text).join() == text` always holds.
///
/// A file without markers (importer `.meta`, empty file) has no documents and the whole text
/// as `header`.
pub fn split(text: &str) -> Split {
    let mut starts = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("--- ") {
            starts.push(offset);
        }
        offset += line.len();
    }
    let Some(&first) = starts.first() else {
        return Split {
            header: text.to_owned(),
            ..Split::default()
        };
    };
    let mut split = Split {
        header: text[..first].to_owned(),
        ..Split::default()
    };
    let mut previous_end = first;
    for (i, start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(text.len());
        let chunk = &text[*start..end];
        let trimmed = chunk.trim_end_matches('\n');
        // Keep exactly one terminating newline with the chunk; the rest is separation.
        let body_end = if trimmed.len() == chunk.len() {
            chunk.len()
        } else {
            trimmed.len() + 1
        };
        split.separators.push(text[previous_end..*start].to_owned());
        previous_end = *start + body_end;
        split.documents.push(chunk[..body_end].to_owned());
        split.tail = chunk[body_end..].to_owned();
    }
    split
}
