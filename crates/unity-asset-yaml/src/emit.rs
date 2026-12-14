//! The writer: Unity's block layout, one flow mapping per line, LF only.

use crate::document::{UnityDocument, HEADER};
use crate::node::{Map, Node, QuoteStyle, Text};
use crate::scalar::encode_str;

/// Write documents with the `%YAML` / `%TAG` header and `--- !u!<class> &<id>` framing.
pub fn to_string(docs: &[UnityDocument]) -> String {
    let mut out = String::from(HEADER);
    for d in docs {
        out.push_str(&format!("--- !u!{} &{}", d.class_id, d.file_id));
        if d.stripped {
            out.push_str(" stripped");
        }
        out.push('\n');
        entry(&mut out, 0, &d.r#type, &d.body);
    }
    out
}

/// Write one node as a complete block (a mapping or sequence) at `indent`.
pub fn node_to_string(node: &Node, indent: usize) -> String {
    let mut out = String::new();
    match node {
        Node::Map(m) if !m.is_empty() => map(&mut out, indent, m, false),
        Node::Seq(s) if !s.is_empty() => seq(&mut out, indent, s, false),
        other => {
            inline(&mut out, indent, other);
            out.push('\n');
        }
    }
    out
}

fn pad(out: &mut String, n: usize) {
    out.extend(std::iter::repeat_n(' ', n));
}

fn key_text(key: &str, in_flow: bool) -> String {
    encode_str(key, in_flow, true)
}

fn entry(out: &mut String, indent: usize, key: &str, v: &Node) {
    out.push_str(&key_text(key, false));
    out.push(':');
    match v {
        Node::Map(m) if !m.is_empty() => {
            out.push('\n');
            map(out, indent + 2, m, false);
        }
        Node::Seq(s) if !s.is_empty() => {
            out.push('\n');
            seq(out, indent, s, false);
        }
        _ => {
            out.push(' ');
            inline(out, indent, v);
            out.push('\n');
        }
    }
}

fn map(out: &mut String, indent: usize, m: &Map, first_inline: bool) {
    for (i, (k, v)) in m.iter().enumerate() {
        if !(first_inline && i == 0) {
            pad(out, indent);
        }
        entry(out, indent, k, v);
    }
}

fn seq(out: &mut String, indent: usize, items: &[Node], first_inline: bool) {
    for (i, item) in items.iter().enumerate() {
        if !(first_inline && i == 0) {
            pad(out, indent);
        }
        out.push('-');
        out.push(' ');
        match item {
            Node::Map(m) if !m.is_empty() => map(out, indent + 2, m, true),
            Node::Seq(s) if !s.is_empty() => seq(out, indent + 2, s, true),
            _ => {
                inline(out, indent, item);
                out.push('\n');
            }
        }
    }
}

/// A raw lexeme: continuation lines get the container indent back.
fn write_raw(out: &mut String, raw: &str, base: usize) {
    for (i, line) in raw.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            if !line.is_empty() {
                pad(out, base);
            }
        }
        out.push_str(line);
    }
}

fn write_literal(out: &mut String, value: &str, base: usize) {
    let chomp = if !value.ends_with('\n') {
        "-"
    } else if value.ends_with("\n\n") {
        "+"
    } else {
        ""
    };
    let text = value.strip_suffix('\n').unwrap_or(value);
    out.push('|');
    if text.starts_with(' ') {
        out.push('2');
    }
    out.push_str(chomp);
    for line in text.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            pad(out, base + 2);
            out.push_str(line);
        }
    }
}

fn string(out: &mut String, t: &Text, base: usize) {
    match (t.raw(), t.style()) {
        (Some(raw), _) => write_raw(out, raw, base),
        (None, Some(QuoteStyle::Literal)) => write_literal(out, t.value(), base),
        // Unity writes an empty string as an empty value (`m_Name: `), never as `''`.
        (None, None) if t.value().is_empty() => {}
        _ => out.push_str(&encode_str(t.value(), false, false)),
    }
}

/// A value on the same line as its key or dash (block collections excluded).
fn inline(out: &mut String, indent: usize, v: &Node) {
    match v {
        Node::Str(t) => string(out, t, indent),
        Node::Map(m) if m.is_empty() => out.push_str("{}"),
        Node::Seq(s) if s.is_empty() => out.push_str("[]"),
        Node::Null | Node::Bool(_) | Node::Int(_) | Node::Float(_) => flow(out, v, indent + 2),
        other => flow(out, other, indent + 2),
    }
}

/// Columns a flow collection is wrapped at, libyaml's default `best_width`.
const FLOW_WIDTH: usize = 80;

/// Separator between flow items: `, `, or a line break once the line is too wide.
///
/// Whether a writer wraps is its own choice and both spellings are in the wild: libyaml-backed
/// output breaks at the comma that lands past column [`FLOW_WIDTH`] (`m_Mesh: {fileID: …,
/// guid: …,` then `      type: 3}` in a real 2022 export), while Unity's own writer keeps a
/// 92-column `- target: {fileID: …, guid: …, type: 3}` on one line. This reproduces the first
/// and re-spells the second; a document nothing edits is written from its own text and is
/// unaffected.
fn flow_comma(out: &mut String, indent: usize) {
    out.push(',');
    if column(out) > FLOW_WIDTH {
        out.push('\n');
        pad(out, indent);
    } else {
        out.push(' ');
    }
}

/// The column the next character would be written at.
fn column(out: &str) -> usize {
    out.chars().rev().take_while(|c| *c != '\n').count()
}

fn flow(out: &mut String, v: &Node, indent: usize) {
    match v {
        Node::Null => {}
        Node::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Node::Int(n) | Node::Float(n) => out.push_str(n.text()),
        Node::Str(t) => match (t.raw(), t.style()) {
            (Some(raw), Some(s))
                if !raw.contains('\n') && matches!(s, QuoteStyle::Single | QuoteStyle::Double) =>
            {
                out.push_str(raw);
            }
            _ => out.push_str(&encode_str(t.value(), true, false)),
        },
        Node::Flow(m) | Node::Map(m) => {
            out.push('{');
            for (i, (k, val)) in m.iter().enumerate() {
                if i > 0 {
                    flow_comma(out, indent);
                }
                out.push_str(&key_text(k, true));
                out.push_str(": ");
                flow(out, val, indent + 2);
            }
            out.push('}');
        }
        Node::FlowSeq(s) | Node::Seq(s) => {
            out.push('[');
            for (i, val) in s.iter().enumerate() {
                if i > 0 {
                    flow_comma(out, indent);
                }
                flow(out, val, indent + 2);
            }
            out.push(']');
        }
    }
}
