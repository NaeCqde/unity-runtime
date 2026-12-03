//! Byte spans of parsed nodes: where each node's own text sits in the source.
//!
//! A span lets a writer replace one value's text and leave every other byte alone, which is
//! what Unity's spelling needs: the same document can hold a 92-column flow map that our
//! emitter would wrap and a value it would re-quote, and neither may move when a different
//! field is edited.
//!
//! Offsets are byte offsets into the text [`crate::parse`] was given, rebased to the
//! document's own chunk by the document layer (see [`Span::rebase`]).

use crate::node::Node;

/// One mapping entry: where its key is written, and the value's span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    /// The decoded key.
    pub key: String,
    /// First byte of the key's own text (after the indentation).
    pub key_start: usize,
    /// One past the last byte of the key's own text (the `:` follows it).
    pub key_end: usize,
    /// The value's span.
    pub value: Span,
}

/// One sequence item: the `-` that introduces it (block sequences only), and its span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqEntry {
    /// First byte of the item's `-`, for an item of a block sequence.
    pub dash: Option<usize>,
    /// The item's span.
    pub value: Span,
}

/// What a span covers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// A node that was built in code, not parsed: no source text.
    Unknown,
    /// A scalar or a flow collection: one contiguous lexeme, children inside it.
    Scalar,
    /// A mapping (block or flow), with its entries.
    Map(Vec<MapEntry>),
    /// A sequence (block or flow), with its items.
    Seq(Vec<SeqEntry>),
}

/// The byte span of one node's own text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    start: usize,
    end: usize,
    kind: Kind,
}

impl Span {
    /// A span of a node that has no source text (built in code).
    pub fn unknown() -> Span {
        Span {
            start: 0,
            end: 0,
            kind: Kind::Unknown,
        }
    }

    /// The span of a scalar or flow lexeme.
    pub fn scalar(start: usize, end: usize) -> Span {
        Span {
            start,
            end: end.max(start),
            kind: Kind::Scalar,
        }
    }

    /// The span of a mapping: its first key through its last value.
    pub fn map(start: usize, end: usize, entries: Vec<MapEntry>) -> Span {
        Span {
            start,
            end: end.max(start),
            kind: Kind::Map(entries),
        }
    }

    /// The span of a sequence: its first item (or `-`) through its last value.
    pub fn seq(start: usize, end: usize, items: Vec<SeqEntry>) -> Span {
        Span {
            start,
            end: end.max(start),
            kind: Kind::Seq(items),
        }
    }

    /// First byte of the node's own text.
    pub fn start(&self) -> usize {
        self.start
    }

    /// One past the last byte of the node's own text.
    pub fn end(&self) -> usize {
        self.end
    }

    /// False for a node that was built in code: it has no text to splice.
    pub fn is_known(&self) -> bool {
        !matches!(self.kind, Kind::Unknown)
    }

    /// True for a node whose text is one lexeme (a scalar or a flow collection).
    pub fn is_scalar(&self) -> bool {
        matches!(self.kind, Kind::Scalar)
    }

    /// The entry of a mapping, by key.
    pub fn entry(&self, key: &str) -> Option<&MapEntry> {
        match &self.kind {
            Kind::Map(entries) => entries.iter().find(|e| e.key == key),
            _ => None,
        }
    }

    /// The value of a mapping entry, by key.
    pub fn get(&self, key: &str) -> Option<&Span> {
        self.entry(key).map(|e| &e.value)
    }

    /// The item of a sequence, by index.
    pub fn item(&self, at: usize) -> Option<&SeqEntry> {
        match &self.kind {
            Kind::Seq(items) => items.get(at),
            _ => None,
        }
    }

    /// The value of a sequence item, by index.
    pub fn at(&self, index: usize) -> Option<&Span> {
        self.item(index).map(|e| &e.value)
    }

    /// Shift every offset by `base`, so spans of a document chunk start at its own first byte.
    pub fn rebase(&mut self, base: usize) {
        self.start = self.start.saturating_sub(base);
        self.end = self.end.saturating_sub(base);
        match &mut self.kind {
            Kind::Map(entries) => {
                for entry in entries {
                    entry.key_start = entry.key_start.saturating_sub(base);
                    entry.key_end = entry.key_end.saturating_sub(base);
                    entry.value.rebase(base);
                }
            }
            Kind::Seq(items) => {
                for item in items {
                    if let Some(dash) = item.dash.as_mut() {
                        *dash = dash.saturating_sub(base);
                    }
                    item.value.rebase(base);
                }
            }
            Kind::Unknown | Kind::Scalar => {}
        }
    }

    /// The span of the node `path` names, when every step of it has one.
    pub fn follow(&self, path: &[PathStep<'_>]) -> Option<&Span> {
        let mut cur = self;
        for step in path {
            cur = match step {
                PathStep::Field(key) => cur.get(key)?,
                PathStep::Index(at) => cur.at(*at)?,
            };
        }
        Some(cur)
    }
}

/// One step of a path into a span tree.
#[derive(Clone, Copy, Debug)]
pub enum PathStep<'a> {
    /// A field of a mapping.
    Field(&'a str),
    /// An element of a sequence.
    Index(usize),
}

/// A node and the span of its own text, as the parser produces them.
pub(crate) struct Parsed {
    pub node: Node,
    pub span: Span,
}
