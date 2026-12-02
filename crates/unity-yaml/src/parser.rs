//! The block-structure parser: mappings, sequences and the scalar forms below them.
//!
//! Every parse function returns the node together with the [`Span`] of its own text, so a
//! writer can replace one value and leave the rest of the document's bytes alone.

use crate::error::{ParseError, Res};
use crate::flow::{parse_flow, Locator, Scan};
use crate::lines::Line;
use crate::node::{Map, Node, QuoteStyle, Text};
use crate::quoted::{block_value, decode_quoted, quote_end};
use crate::scalar::plain_node;
use crate::span::{MapEntry, Parsed, SeqEntry, Span};
use crate::syntax::{is_comment_or_empty, is_seq_entry, split_key, strip_plain};

/// Maximum block nesting (guards the recursion against hostile input).
const MAX_DEPTH: usize = 256;

/// Parser over the lines of one document.
pub(crate) struct Parser<'a> {
    lines: Vec<Line<'a>>,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    /// Parser over the lines of one document body.
    pub fn new(lines: Vec<Line<'a>>) -> Parser<'a> {
        Parser {
            lines,
            pos: 0,
            depth: 0,
        }
    }

    fn err(line: &Line<'_>, off: usize, msg: impl Into<String>) -> ParseError {
        ParseError::new(line.no, line.col + off + 1, msg)
    }

    fn skip_trivia(&mut self) {
        while self
            .lines
            .get(self.pos)
            .is_some_and(|l| l.is_blank() || l.is_comment())
        {
            self.pos += 1;
        }
    }

    /// One past the last content byte of the line last consumed.
    fn last_end(&self) -> usize {
        self.pos
            .checked_sub(1)
            .and_then(|i| self.lines.get(i))
            .map_or(0, |l| l.start + l.full.trim_end().len())
    }

    /// Parse the whole body as one block node; `None` when it is empty.
    pub fn parse_root(&mut self) -> Res<Option<Parsed>> {
        self.skip_trivia();
        if self.pos >= self.lines.len() {
            return Ok(None);
        }
        let parsed = self.parse_block()?;
        self.skip_trivia();
        if let Some(l) = self.lines.get(self.pos) {
            return Err(Self::err(l, 0, "unexpected content (bad indentation?)"));
        }
        Ok(Some(parsed))
    }

    fn parse_block(&mut self) -> Res<Parsed> {
        let line = self.lines[self.pos];
        if line.text.starts_with('\t') {
            return Err(Self::err(&line, 0, "tabs are not allowed for indentation"));
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Self::err(&line, 0, "document nested too deeply"));
        }
        let parsed = if is_seq_entry(line.text) {
            self.parse_seq(line.indent)
        } else if self.key_of(&line)?.is_some() {
            self.parse_map(line.indent)
        } else {
            Err(Self::err(
                &line,
                0,
                "expected a mapping entry ('key: value') or a sequence entry ('- ')",
            ))
        };
        self.depth -= 1;
        parsed
    }

    fn key_of(&self, line: &Line<'a>) -> Res<Option<(String, usize)>> {
        split_key(line.text).map_err(|e| Self::err(line, e.column - 1, e.message))
    }

    fn parse_map(&mut self, indent: usize) -> Res<Parsed> {
        let mut entries = Map::new();
        let mut spans = Vec::new();
        loop {
            self.skip_trivia();
            let Some(line) = self.lines.get(self.pos).copied() else {
                break;
            };
            if line.indent < indent || (line.indent == indent && is_seq_entry(line.text)) {
                break;
            }
            if line.indent > indent {
                return Err(Self::err(&line, 0, "unexpected indentation"));
            }
            let Some((key, off)) = self.key_of(&line)? else {
                return Err(Self::err(&line, 0, "expected 'key: value'"));
            };
            let key_start = line.start + line.col;
            // The key's own text ends at the `:` that closes it.
            let key_end = key_start + line.text[..off].trim_end().len().saturating_sub(1);
            let value = self.parse_value(indent, &line.text[off..], off, true)?;
            entries.push((key.clone(), value.node));
            spans.push(MapEntry {
                key,
                key_start,
                key_end,
                value: value.span,
            });
        }
        let start = spans.first().map_or(0, |e| e.key_start);
        let end = self.last_end();
        Ok(Parsed {
            node: Node::Map(entries),
            span: Span::map(start, end, spans),
        })
    }

    fn parse_seq(&mut self, indent: usize) -> Res<Parsed> {
        let mut items = Vec::new();
        let mut spans = Vec::new();
        loop {
            self.skip_trivia();
            let Some(line) = self.lines.get(self.pos).copied() else {
                break;
            };
            if line.indent < indent || (line.indent == indent && !is_seq_entry(line.text)) {
                break;
            }
            if line.indent > indent {
                return Err(Self::err(&line, 0, "unexpected indentation"));
            }
            let dash = line.start + line.col;
            let after = &line.text[1..];
            let off = 1 + after.len() - after.trim_start_matches(' ').len();
            let rest = &line.text[off..];
            let virt = Line {
                indent: indent + off,
                col: line.col + off,
                text: rest,
                ..line
            };
            let item = if is_comment_or_empty(rest) {
                self.parse_child(indent, false)?
            } else if is_seq_entry(rest) || self.key_of(&virt)?.is_some() {
                self.lines[self.pos] = virt;
                self.parse_block()?
            } else {
                self.parse_value(indent, rest, off, false)?
            };
            items.push(item.node);
            spans.push(SeqEntry {
                dash: Some(dash),
                value: item.span,
            });
        }
        let start = spans.first().and_then(|e| e.dash).unwrap_or(0);
        let end = self.last_end();
        Ok(Parsed {
            node: Node::Seq(items),
            span: Span::seq(start, end, spans),
        })
    }

    /// The value on the following lines (after `key:` or `-` with nothing behind it).
    fn parse_child(&mut self, parent: usize, in_map: bool) -> Res<Parsed> {
        // An empty value: the span is the blank run behind the `:` or the `-`.
        let here = self.lines[self.pos];
        let span = Span::scalar(
            here.start + here.full.trim_end().len(),
            here.start + here.full.len(),
        );
        self.pos += 1;
        self.skip_trivia();
        match self.lines.get(self.pos) {
            Some(n) if n.indent > parent => self.parse_block(),
            Some(n) if in_map && n.indent == parent && is_seq_entry(n.text) => {
                self.parse_seq(parent)
            }
            _ => Ok(Parsed {
                node: Node::Null,
                span,
            }),
        }
    }

    /// Parse the value starting at `rest` (offset `off` in the current line's text).
    /// `parent` is the indent of the owning mapping, or of the `-` of a sequence item.
    fn parse_value(
        &mut self,
        parent: usize,
        rest: &'a str,
        off: usize,
        in_map: bool,
    ) -> Res<Parsed> {
        if is_comment_or_empty(rest) {
            return self.parse_child(parent, in_map);
        }
        let line = self.lines[self.pos];
        match rest.as_bytes()[0] {
            b'{' | b'[' => self.parse_flow_value(rest, off),
            b'"' | b'\'' => self.parse_quoted(parent, rest, off),
            b'|' | b'>' => self.parse_block_scalar(parent, rest, off),
            b'&' | b'*' | b'!' | b'@' | b'`' | b'%' => Err(Self::err(
                &line,
                off,
                "anchors, aliases, tags and reserved indicators are not supported",
            )),
            _ => Ok(self.parse_plain(parent, rest, off)),
        }
    }

    fn parse_flow_value(&mut self, rest: &'a str, off: usize) -> Res<Parsed> {
        let first = self.lines[self.pos];
        let mut joined = rest.to_owned();
        let mut loc = Locator::default();
        loc.push(0, first.no, first.col + off, first.start + first.col + off);
        let mut scan = Scan::default();
        let mut closed = scan.feed(rest);
        while !closed {
            self.pos += 1;
            let Some(l) = self.lines.get(self.pos).copied() else {
                return Err(Self::err(&first, off, "unterminated flow collection"));
            };
            joined.push('\n');
            loc.push(joined.len(), l.no, 0, l.start);
            joined.push_str(l.full);
            closed = scan.feed(l.full);
        }
        let (parsed, end) = parse_flow(&joined, &loc)?;
        let tail = &joined[end..];
        if !is_comment_or_empty(tail) {
            let last = self.lines[self.pos];
            return Err(ParseError::new(
                last.no,
                last.full.len().saturating_sub(tail.len()) + 1,
                "unexpected text after flow collection",
            ));
        }
        self.pos += 1;
        Ok(parsed)
    }

    /// Continuation lines (more indented than `parent`, blank lines included) following
    /// the current line; consumes them and returns their text.
    fn continuation(&mut self, parent: usize, stop_at_comment: bool) -> Vec<Line<'a>> {
        let mut out = Vec::new();
        let mut k = self.pos + 1;
        let mut last = self.pos;
        while let Some(l) = self.lines.get(k).copied() {
            let ok = if l.is_blank() {
                true
            } else {
                l.indent > parent && !(stop_at_comment && l.is_comment())
            };
            if !ok {
                break;
            }
            out.push(l);
            if !l.is_blank() {
                last = k;
            }
            k += 1;
        }
        out.truncate(last - self.pos);
        self.pos = last + 1;
        out
    }

    fn parse_plain(&mut self, parent: usize, rest: &'a str, off: usize) -> Parsed {
        let line = self.lines[self.pos];
        let start = line.start + line.col + off;
        let (first, commented) = strip_plain(rest);
        if commented {
            self.pos += 1;
            return Parsed {
                node: plain_node(first),
                span: Span::scalar(start, start + first.len()),
            };
        }
        let lines = self.continuation(parent, true);
        if lines.is_empty() {
            return Parsed {
                node: plain_node(first),
                span: Span::scalar(start, start + first.len()),
            };
        }
        let mut value = first.to_owned();
        let mut raw = rest.trim_end().to_owned();
        let mut blanks = 0;
        let mut stopped = false;
        for l in &lines {
            raw.push('\n');
            raw.push_str(&l.full[parent.min(l.indent)..]);
            if l.is_blank() || stopped {
                blanks += usize::from(l.is_blank());
                continue;
            }
            let (t, c) = strip_plain(l.text);
            stopped = c;
            if blanks == 0 {
                value.push(' ');
            } else {
                value.extend(std::iter::repeat_n('\n', blanks));
            }
            blanks = 0;
            value.push_str(t);
        }
        Parsed {
            node: Node::Str(Text::from_source(value, None, raw)),
            span: Span::scalar(start, self.last_end()),
        }
    }

    fn parse_quoted(&mut self, parent: usize, rest: &'a str, off: usize) -> Res<Parsed> {
        let first = self.lines[self.pos];
        let start = first.start + first.col + off;
        let style = if rest.starts_with('"') {
            QuoteStyle::Double
        } else {
            QuoteStyle::Single
        };
        let mut lexeme = String::new();
        let mut raw = String::new();
        let mut end = quote_end(rest, 1, style);
        let mut tail_line = first;
        let mut tail = rest;
        if let Some(e) = end {
            lexeme.push_str(&rest[..e]);
            raw.push_str(&rest[..e]);
            tail = &rest[e..];
        } else {
            lexeme.push_str(rest);
            raw.push_str(rest);
        }
        while end.is_none() {
            self.pos += 1;
            let Some(l) = self.lines.get(self.pos).copied() else {
                return Err(Self::err(&first, off, "unterminated quoted scalar"));
            };
            let ds = parent.min(l.indent);
            lexeme.push('\n');
            raw.push('\n');
            end = quote_end(l.full, 0, style);
            match end {
                Some(e) => {
                    lexeme.push_str(&l.full[..e]);
                    raw.push_str(&l.full[ds..e]);
                    tail_line = l;
                    tail = &l.full[e..];
                }
                None => {
                    lexeme.push_str(l.full);
                    raw.push_str(&l.full[ds..]);
                }
            }
        }
        let value = decode_quoted(&lexeme).map_err(|(o, m)| Self::err(&first, off + o, m))?;
        if !is_comment_or_empty(tail) {
            return Err(Self::err(
                &tail_line,
                tail_line.full.len() - tail.len() - tail_line.col,
                "unexpected text after quoted scalar",
            ));
        }
        let end = tail_line.start + tail_line.full.len() - tail.len();
        self.pos += 1;
        Ok(Parsed {
            node: Node::Str(Text::from_source(value, Some(style), raw)),
            span: Span::scalar(start, end),
        })
    }

    fn parse_block_scalar(&mut self, parent: usize, rest: &'a str, off: usize) -> Res<Parsed> {
        let first = self.lines[self.pos];
        let start = first.start + first.col + off;
        let header = rest.trim_end();
        let (head, _) = strip_plain(header);
        let literal = head.starts_with('|');
        let mut chomp = None;
        let mut explicit = None;
        for c in head[1..].chars() {
            match c {
                '+' | '-' if chomp.is_none() => chomp = Some(c),
                '1'..='9' if explicit.is_none() => explicit = c.to_digit(10).map(|d| d as usize),
                _ => return Err(Self::err(&first, 0, "invalid block scalar header")),
            }
        }
        let body = self.continuation_block(parent);
        let content_indent = match explicit {
            Some(d) => parent + d,
            None => body
                .iter()
                .find(|l| !l.is_blank())
                .map_or(parent + 1, |l| l.indent),
        };
        let mut dedented = Vec::new();
        let mut raw = header.to_owned();
        for l in &body {
            if !l.is_blank() && l.indent < content_indent {
                return Err(Self::err(l, 0, "bad indentation of a block scalar line"));
            }
            let cut = content_indent.min(l.indent);
            dedented.push(&l.full[cut..]);
            raw.push('\n');
            raw.push_str(&l.full[parent.min(l.indent)..]);
        }
        let value = block_value(&dedented, literal, chomp);
        let style = if literal {
            QuoteStyle::Literal
        } else {
            QuoteStyle::Folded
        };
        let end = self.last_end();
        Ok(Parsed {
            node: Node::Str(Text::from_source(value, Some(style), raw)),
            span: Span::scalar(start, end),
        })
    }

    /// Lines belonging to a block scalar: blank or indented deeper than `parent`.
    fn continuation_block(&mut self, parent: usize) -> Vec<Line<'a>> {
        let mut out = Vec::new();
        let mut k = self.pos + 1;
        while let Some(l) = self.lines.get(k).copied() {
            if l.is_blank() || l.indent > parent {
                out.push(l);
                k += 1;
            } else {
                break;
            }
        }
        self.pos = k;
        out
    }
}
