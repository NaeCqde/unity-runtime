//! Flow collections: `{a: 1, b: [x, y]}` and `[1, 2]`, possibly spread over lines.

use crate::error::{ParseError, Res};
use crate::node::{Node, QuoteStyle, Text};
use crate::quoted::{decode_quoted, quote_end};
use crate::scalar::plain_node;
use crate::span::{MapEntry, Parsed, SeqEntry, Span};

/// Maximum nesting of flow collections (guards the recursion against hostile input).
const MAX_DEPTH: usize = 128;

/// Maps offsets in the joined flow text back to `(line, column)` of the input, and to the
/// byte offset in the text the lines came from.
#[derive(Default)]
pub(crate) struct Locator {
    /// `(joined offset, line number, byte column, byte offset in the source)`.
    starts: Vec<(usize, usize, usize, usize)>,
}

impl Locator {
    /// Text at `offset` of the joined string begins at `line`, byte column `col` (0-based),
    /// which is byte `abs` of the source.
    pub fn push(&mut self, offset: usize, line: usize, col: usize, abs: usize) {
        self.starts.push((offset, line, col, abs));
    }

    fn segment(&self, offset: usize) -> (usize, usize, usize, usize) {
        self.starts
            .iter()
            .rev()
            .find(|(o, _, _, _)| *o <= offset)
            .copied()
            .unwrap_or((0, 1, 0, 0))
    }

    fn at(&self, offset: usize) -> (usize, usize) {
        let (o, l, c, _) = self.segment(offset);
        (l, c + (offset - o) + 1)
    }

    /// The byte offset in the source of `offset` in the joined text.
    fn abs(&self, offset: usize) -> usize {
        let (o, _, _, abs) = self.segment(offset);
        abs + (offset - o)
    }
}

/// Bracket/quote state used to find where a multi-line flow collection ends.
#[derive(Default)]
pub(crate) struct Scan {
    depth: usize,
    quote: Option<u8>,
    escaped: bool,
    prev: u8,
}

impl Scan {
    /// Feed one line; returns true once the outermost collection has closed.
    pub fn feed(&mut self, line: &str) -> bool {
        for &b in line.as_bytes() {
            if let Some(q) = self.quote {
                if q == b'"' && self.escaped {
                    self.escaped = false;
                } else if q == b'"' && b == b'\\' {
                    self.escaped = true;
                } else if b == q {
                    self.quote = None;
                }
            } else {
                match b {
                    b'"' | b'\'' if matches!(self.prev, b'{' | b'[' | b',' | b':') => {
                        self.quote = Some(b);
                    }
                    b'{' | b'[' => self.depth += 1,
                    b'}' | b']' => {
                        self.depth = self.depth.saturating_sub(1);
                        if self.depth == 0 {
                            return true;
                        }
                    }
                    _ => {}
                }
                if b != b' ' && b != b'\t' {
                    self.prev = b;
                }
            }
        }
        false
    }
}

struct Flow<'a> {
    s: &'a str,
    i: usize,
    loc: &'a Locator,
}

/// Parse the flow collection at the start of `src`; returns the node with its span, and the
/// offset just past it.
pub(crate) fn parse_flow(src: &str, loc: &Locator) -> Res<(Parsed, usize)> {
    let mut f = Flow { s: src, i: 0, loc };
    let node = f.value(0)?;
    Ok((node, f.i))
}

impl Flow<'_> {
    fn err(&self, at: usize, msg: impl Into<String>) -> ParseError {
        let (l, c) = self.loc.at(at);
        ParseError::new(l, c, msg)
    }

    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }

    fn abs(&self) -> usize {
        self.loc.abs(self.i)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n')) {
            self.i += 1;
        }
    }

    /// An empty value: its span sits where the value would have been written.
    fn empty(&self) -> Parsed {
        let at = self.abs();
        Parsed {
            node: Node::Null,
            span: Span::scalar(at, at),
        }
    }

    fn value(&mut self, depth: usize) -> Res<Parsed> {
        if depth > MAX_DEPTH {
            return Err(self.err(self.i, "flow collections nested too deeply"));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.map(depth),
            Some(b'[') => self.seq(depth),
            Some(b'"' | b'\'') => self.quoted(),
            Some(b'&' | b'*' | b'!') => {
                Err(self.err(self.i, "anchors, aliases and tags are not supported"))
            }
            Some(_) => self.plain(),
            None => Err(self.err(self.i, "unexpected end of flow collection")),
        }
    }

    fn quoted(&mut self) -> Res<Parsed> {
        let start = self.i;
        let style = if self.peek() == Some(b'"') {
            QuoteStyle::Double
        } else {
            QuoteStyle::Single
        };
        let end = quote_end(self.s, start + 1, style)
            .ok_or_else(|| self.err(start, "unterminated quoted scalar"))?;
        let lexeme = &self.s[start..end];
        let value = decode_quoted(lexeme).map_err(|(o, m)| self.err(start + o, m))?;
        self.i = end;
        let text = if lexeme.contains('\n') {
            Text::with_style(value, style)
        } else {
            Text::from_source(value, Some(style), lexeme.to_owned())
        };
        let (from, to) = (self.loc.abs(start), self.loc.abs(end));
        Ok(Parsed {
            node: Node::Str(text),
            span: Span::scalar(from, to),
        })
    }

    /// A plain scalar ends at `,` `]` `}` or ` #`; key scalars also at `:`.
    fn plain_text(&mut self, key: bool) -> &str {
        let b = self.s.as_bytes();
        let start = self.i;
        let mut j = start;
        while j < b.len() {
            let c = b[j];
            let next = b.get(j + 1).copied();
            let stop = matches!(c, b',' | b']' | b'}')
                || (key
                    && c == b':'
                    && matches!(next, None | Some(b' ' | b'\t' | b'\n' | b',' | b'}' | b']')))
                || (c == b'#' && j > start && matches!(b[j - 1], b' ' | b'\t' | b'\n'));
            if stop {
                break;
            }
            j += 1;
        }
        self.i = j;
        self.s[start..j].trim()
    }

    fn plain(&mut self) -> Res<Parsed> {
        let at = self.i;
        let from = self.abs();
        let text = self.plain_text(false).to_owned();
        if text.is_empty() {
            return Err(self.err(at, "empty element in flow collection"));
        }
        let to = from + text.len();
        if text.contains('\n') {
            let folded: Vec<&str> = text.split('\n').map(str::trim).collect();
            return Ok(Parsed {
                node: Node::str(folded.join(" ")),
                span: Span::scalar(from, to),
            });
        }
        Ok(Parsed {
            node: plain_node(&text),
            span: Span::scalar(from, to),
        })
    }

    fn key(&mut self) -> Res<String> {
        self.skip_ws();
        let at = self.i;
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            return match self.quoted()?.node {
                Node::Str(t) => Ok(t.value().to_owned()),
                _ => Err(self.err(at, "invalid mapping key")),
            };
        }
        let text = self.plain_text(true).to_owned();
        if text.is_empty() {
            return Err(self.err(at, "empty mapping key in flow mapping"));
        }
        Ok(text)
    }

    fn map(&mut self, depth: usize) -> Res<Parsed> {
        let from = self.abs();
        self.i += 1;
        let mut entries = Vec::new();
        let mut spans = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                None => return Err(self.err(self.i, "unterminated flow mapping")),
                _ => {}
            }
            let key_start = self.abs();
            let key = self.key()?;
            let key_end = self.abs();
            self.skip_ws();
            let value = if self.peek() == Some(b':') {
                self.i += 1;
                self.skip_ws();
                if matches!(self.peek(), Some(b',' | b'}')) {
                    self.empty()
                } else {
                    self.value(depth + 1)?
                }
            } else {
                self.empty()
            };
            entries.push((key.clone(), value.node));
            spans.push(MapEntry {
                key,
                key_start,
                key_end,
                value: value.span,
            });
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {}
                _ => return Err(self.err(self.i, "expected ',' or '}' in flow mapping")),
            }
        }
        let to = self.abs();
        Ok(Parsed {
            node: Node::Flow(entries),
            span: Span::map(from, to, spans),
        })
    }

    fn seq(&mut self, depth: usize) -> Res<Parsed> {
        let from = self.abs();
        self.i += 1;
        let mut items = Vec::new();
        let mut spans = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                None => return Err(self.err(self.i, "unterminated flow sequence")),
                _ => {}
            }
            let item = self.value(depth + 1)?;
            items.push(item.node);
            spans.push(SeqEntry {
                dash: None,
                value: item.span,
            });
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {}
                _ => return Err(self.err(self.i, "expected ',' or ']' in flow sequence")),
            }
        }
        let to = self.abs();
        let node = if items.is_empty() {
            Node::Seq(items)
        } else {
            Node::FlowSeq(items)
        };
        Ok(Parsed {
            node,
            span: Span::seq(from, to, spans),
        })
    }
}
