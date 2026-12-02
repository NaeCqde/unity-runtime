//! Splitting the input into lines with their indentation.

/// One physical line of the input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line<'a> {
    /// 1-based line number.
    pub no: usize,
    /// Number of leading spaces of the *logical* line (see [`Line::col`]).
    pub indent: usize,
    /// Byte column at which `text` starts in the physical line.
    pub col: usize,
    /// Byte offset of `full` in the text [`split`] was given.
    pub start: usize,
    /// The whole physical line without its line terminator.
    pub full: &'a str,
    /// The logical content: the line without indentation. After a `- ` sequence
    /// marker the parser rewrites a line so `text` starts after the marker.
    pub text: &'a str,
}

impl Line<'_> {
    /// True for empty and whitespace-only lines.
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// True for a full-line comment.
    pub fn is_comment(&self) -> bool {
        self.text.starts_with('#')
    }

    /// True for `---` document markers.
    pub fn is_doc_start(&self) -> bool {
        is_doc_start(self.full)
    }
}

/// True when a physical line starts a YAML document.
pub(crate) fn is_doc_start(full: &str) -> bool {
    full == "---" || full.starts_with("--- ") || full.starts_with("---\t")
}

/// Split `src` on `\n` (a trailing `\r` is dropped, so CRLF input parses too).
pub(crate) fn split(src: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut pieces = src.split('\n').peekable();
    let mut no = 0;
    let mut start = 0;
    while let Some(piece) = pieces.next() {
        no += 1;
        if pieces.peek().is_none() && piece.is_empty() {
            break;
        }
        let full = piece.strip_suffix('\r').unwrap_or(piece);
        let text = full.trim_start_matches(' ');
        let indent = full.len() - text.len();
        out.push(Line {
            no,
            indent,
            col: indent,
            start,
            full,
            text,
        });
        start += piece.len() + 1;
    }
    out
}
