//! The YAML value tree: order-preserving, with scalar spelling kept for byte-faithful output.

use crate::scalar::{format_f32, format_f64, plain_node};
use anyhow::{bail, Result};

/// An order-preserving mapping (Unity is order-sensitive). Duplicate keys are kept.
pub type Map = Vec<(String, Node)>;

/// How a string scalar is quoted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteStyle {
    /// `'text'`, `'` doubled inside.
    Single,
    /// `"text"` with backslash escapes.
    Double,
    /// A `|` block scalar.
    Literal,
    /// A `>` block scalar.
    Folded,
}

/// A string scalar: its value plus, when parsed from text, its exact source spelling.
///
/// `raw` is only used for output while the value is untouched ([`Text::set_value`] drops
/// it), which is what makes unmodified quoted, wrapped and block scalars byte-identical.
#[derive(Clone, Debug)]
pub struct Text {
    value: String,
    style: Option<QuoteStyle>,
    raw: Option<String>,
}

impl Text {
    /// A plain string; the writer quotes it when needed.
    pub fn new(value: impl Into<String>) -> Text {
        Text {
            value: value.into(),
            style: None,
            raw: None,
        }
    }

    /// A string with a requested quoting style (`Literal` is honoured, `Folded` falls back
    /// to automatic quoting when written).
    pub fn with_style(value: impl Into<String>, style: QuoteStyle) -> Text {
        Text {
            value: value.into(),
            style: Some(style),
            raw: None,
        }
    }

    /// A parsed string that remembers its source spelling.
    pub(crate) fn from_source(value: String, style: Option<QuoteStyle>, raw: String) -> Text {
        Text {
            value,
            style,
            raw: Some(raw),
        }
    }

    /// The decoded string.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The quoting style, `None` for plain scalars.
    pub fn style(&self) -> Option<QuoteStyle> {
        self.style
    }

    /// The exact source lexeme (continuation lines relative to the parent indent), if parsed.
    pub fn raw(&self) -> Option<&str> {
        self.raw.as_deref()
    }

    /// Replace the value; the source spelling is forgotten.
    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.raw = None;
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Text) -> bool {
        self.value == other.value && self.style == other.style
    }
}

/// A numeric scalar kept as its source text (`0.33333334`, `0xFF`, `-12`, `Infinity`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Number {
    text: String,
}

impl Number {
    /// Wrap literal text (it must read as a number; not checked).
    pub fn from_text(text: impl Into<String>) -> Number {
        Number { text: text.into() }
    }

    /// The literal text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// As a signed integer; `0x` literals are read as 64-bit patterns.
    pub fn as_i64(&self) -> Option<i64> {
        match self.text.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16).ok().map(|u| u as i64),
            None => self.text.parse().ok(),
        }
    }

    /// As an unsigned integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self.text.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16).ok(),
            None => self.text.parse().ok(),
        }
    }

    /// As a double (`Infinity`, `-Infinity` and `NaN` included).
    pub fn as_f64(&self) -> Option<f64> {
        match self.text.as_str() {
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            "NaN" => Some(f64::NAN),
            t => t.parse().ok().or_else(|| self.as_i64().map(|i| i as f64)),
        }
    }
}

/// One YAML node.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// An empty value, written `key: `.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// An integer literal.
    Int(Number),
    /// A float literal.
    Float(Number),
    /// A string scalar.
    Str(Text),
    /// A flow mapping on one line: `{fileID: 0}`.
    Flow(Map),
    /// A non-empty flow sequence on one line: `[1, 2]`.
    FlowSeq(Vec<Node>),
    /// A block sequence; when empty it is written `[]`.
    Seq(Vec<Node>),
    /// A block mapping; when empty it is written `{}`.
    Map(Map),
}

impl Node {
    /// A string scalar (quoted by the writer when needed).
    pub fn str(s: impl Into<String>) -> Node {
        Node::Str(Text::new(s))
    }

    /// A signed integer.
    pub fn int(v: i64) -> Node {
        Node::Int(Number::from_text(v.to_string()))
    }

    /// An unsigned integer.
    pub fn uint(v: u64) -> Node {
        Node::Int(Number::from_text(v.to_string()))
    }

    /// An `f32` in Unity's spelling.
    pub fn float(v: f32) -> Node {
        Node::Float(Number::from_text(format_f32(v)))
    }

    /// An `f64` in Unity's spelling.
    pub fn double(v: f64) -> Node {
        Node::Float(Number::from_text(format_f64(v)))
    }

    /// A boolean scalar `true` / `false`. (Unity itself writes booleans as `0` / `1`.)
    pub fn bool(v: bool) -> Node {
        Node::Bool(v)
    }

    /// A scalar with this exact unquoted text, classified like the parser would
    /// (used for hex blobs, which must stay unquoted even when they look numeric).
    pub fn plain(text: &str) -> Node {
        if text.is_empty() {
            Node::Null
        } else {
            plain_node(text)
        }
    }

    /// A block mapping from `(key, value)` pairs.
    pub fn map_from<K: Into<String>>(entries: impl IntoIterator<Item = (K, Node)>) -> Node {
        Node::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// A flow mapping from `(key, value)` pairs.
    pub fn flow_from<K: Into<String>>(entries: impl IntoIterator<Item = (K, Node)>) -> Node {
        Node::Flow(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// A block sequence.
    pub fn seq_from(items: impl IntoIterator<Item = Node>) -> Node {
        Node::Seq(items.into_iter().collect())
    }

    /// `{fileID: N}`, a reference inside the same file.
    pub fn file_ref(file_id: i64) -> Node {
        Node::flow_from([("fileID", Node::int(file_id))])
    }

    /// `{fileID: N, guid: G, type: T}`, a reference to another asset.
    pub fn asset_ref(file_id: i64, guid: &str, kind: i64) -> Node {
        Node::flow_from([
            ("fileID", Node::int(file_id)),
            ("guid", Node::plain(guid)),
            ("type", Node::int(kind)),
        ])
    }

    /// The entries of a block or flow mapping.
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Node::Map(m) | Node::Flow(m) => Some(m),
            _ => None,
        }
    }

    /// Mutable entries of a block or flow mapping.
    pub fn as_map_mut(&mut self) -> Option<&mut Map> {
        match self {
            Node::Map(m) | Node::Flow(m) => Some(m),
            _ => None,
        }
    }

    /// The items of a block or flow sequence.
    pub fn as_seq(&self) -> Option<&[Node]> {
        match self {
            Node::Seq(s) | Node::FlowSeq(s) => Some(s),
            _ => None,
        }
    }

    /// The first value stored under `key` in a mapping.
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.as_map()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Mutable access to the first value stored under `key`.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Node> {
        self.as_map_mut()?
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Follow a chain of mapping keys.
    pub fn get_path(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |n, k| n.get(k))
    }

    /// The value of a string scalar (numbers and booleans are not strings: see
    /// [`Node::scalar_text`]).
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::Str(t) => Some(t.value()),
            _ => None,
        }
    }

    /// The text of any scalar: a string's value, a number's literal, `true` / `false`;
    /// `Null` is the empty string.
    pub fn scalar_text(&self) -> Option<&str> {
        match self {
            Node::Null => Some(""),
            Node::Bool(b) => Some(if *b { "true" } else { "false" }),
            Node::Int(n) | Node::Float(n) => Some(n.text()),
            Node::Str(t) => Some(t.value()),
            _ => None,
        }
    }

    /// A signed integer (booleans read as 0/1; floats only when integral).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Node::Int(n) => n.as_i64(),
            Node::Bool(b) => Some(i64::from(*b)),
            Node::Float(n) => n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64),
            _ => None,
        }
    }

    /// An unsigned integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Node::Int(n) => n.as_u64(),
            Node::Bool(b) => Some(u64::from(*b)),
            _ => None,
        }
    }

    /// A double (integers convert).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Node::Int(n) | Node::Float(n) => n.as_f64(),
            _ => None,
        }
    }

    /// A float (integers convert).
    pub fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|f| f as f32)
    }

    /// A boolean: `true`/`false` or an integer 0/1.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Node::Bool(b) => Some(*b),
            Node::Int(n) => n.as_i64().map(|i| i != 0),
            _ => None,
        }
    }

    /// True for [`Node::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Node::Null)
    }

    /// Set `key` to `value` in a mapping: an existing key keeps its position and its old
    /// value is returned; a new key is appended. A `Null` node becomes a mapping first.
    pub fn map_insert(&mut self, key: impl Into<String>, value: Node) -> Result<Option<Node>> {
        if self.is_null() {
            *self = Node::Map(Map::new());
        }
        let key = key.into();
        let Some(map) = self.as_map_mut() else {
            bail!("map_insert on a node that is not a mapping");
        };
        if let Some(slot) = map.iter_mut().find(|(k, _)| *k == key) {
            return Ok(Some(std::mem::replace(&mut slot.1, value)));
        }
        map.push((key, value));
        Ok(None)
    }

    /// Remove the first entry named `key` from a mapping and return its value.
    pub fn map_remove(&mut self, key: &str) -> Option<Node> {
        let map = self.as_map_mut()?;
        let at = map.iter().position(|(k, _)| k == key)?;
        Some(map.remove(at).1)
    }
}
