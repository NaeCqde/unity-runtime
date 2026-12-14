//! Writing an edited document by splicing: replace the edited value's own text, keep the rest.
//!
//! A whole-document re-emit cannot be trusted to leave an untouched byte alone: the same
//! document holds flow maps our emitter would wrap (a 92-column `- target: {fileID: …, guid:
//! …, type: 3}` Unity kept on one line) and scalars it would re-quote. So an edit replaces the
//! byte range the parser recorded for the value ([`unity_asset_yaml::Span`]) and nothing else.
//!
//! When the new value cannot be written inside the old range — a block collection where a
//! scalar or a flow collection was, or a flow collection long enough for the emitter to wrap
//! — the emitter re-renders the smallest thing that can carry a block value: the enclosing
//! mapping entry (`key: value`) or sequence item (`- value`). [`Spliced`] reports that.

use crate::path::{FieldPath, Step};
use unity_asset_yaml::{Node, Span};

/// How an edited document was written back.
#[derive(Clone, Debug)]
pub struct Spliced {
    /// The document's text.
    pub text: String,
    /// Bytes of the original text the emitter re-rendered (0 when only values were spliced).
    pub bytes_re_rendered: usize,
    /// The field paths the emitter re-rendered, in document order (empty: value spans only).
    pub re_rendered: Vec<String>,
}

/// One replacement of a byte range of the original text.
struct Edit {
    start: usize,
    end: usize,
    text: String,
    /// True when the emitter wrote this range (a splice into a recorded span otherwise).
    re_rendered: bool,
    path: FieldPath,
}

/// A byte range to replace and what to write in front of the value.
struct Region {
    start: usize,
    end: usize,
    prefix: &'static str,
}

/// Write `edited` over `source`, whose nodes are `base` and whose spans are `spans`.
///
/// `None` means no byte of the document could be spliced: the caller re-emits the document.
pub(crate) fn write(source: &str, base: &Node, spans: &Span, edited: &Node) -> Option<Spliced> {
    if !spans.is_known() {
        return None;
    }
    let paths = changed_paths(base, edited);
    if paths.is_empty() {
        return Some(Spliced {
            text: source.to_owned(),
            bytes_re_rendered: 0,
            re_rendered: Vec::new(),
        });
    }
    let mut edits = Vec::with_capacity(paths.len());
    for path in &paths {
        edits.push(edit_for(source, base, spans, edited, path)?);
    }
    edits.sort_by_key(|e| e.start);
    if edits
        .windows(2)
        .any(|pair| pair[0].end > pair[1].start || pair[0].start == pair[1].start)
    {
        return None;
    }
    let mut text = source.to_owned();
    for edit in edits.iter().rev() {
        if edit.end > source.len()
            || !source.is_char_boundary(edit.start)
            || !source.is_char_boundary(edit.end)
        {
            return None;
        }
        text.replace_range(edit.start..edit.end, &edit.text);
    }
    let mut bytes_re_rendered = 0;
    let mut re_rendered = Vec::new();
    for edit in &edits {
        if edit.re_rendered {
            bytes_re_rendered += edit.end - edit.start;
            re_rendered.push(edit.path.to_string());
        }
    }
    Some(Spliced {
        text,
        bytes_re_rendered,
        re_rendered,
    })
}

/// The replacement of one changed path: its own value's span, or the enclosing entry.
fn edit_for(
    source: &str,
    base: &Node,
    spans: &Span,
    edited: &Node,
    path: &FieldPath,
) -> Option<Edit> {
    let steps = path.steps();
    let (last, parents) = steps.split_last()?;
    let parent = follow(spans, parents)?;
    let value = match last {
        Step::Field(key) => parent.get(key)?,
        Step::Index(at) => parent.at(*at)?,
    };
    let old = node_at(base, steps)?;
    let new = node_at(edited, steps)?;
    if let Some(text) = inline_text(new) {
        let region = value_region(source, parent, last, value)?;
        // An empty value's span is the blank run behind its `:` or `-`: the space is ours.
        let prefix = if matches!(old, Node::Null) {
            " "
        } else {
            region.prefix
        };
        return Some(Edit {
            start: region.start,
            end: region.end,
            text: format!("{prefix}{text}"),
            re_rendered: false,
            path: path.clone(),
        });
    }
    let region = entry_region(parent, last, value)?;
    let text = emit_entry(source, last, new, region.start)?;
    Some(Edit {
        start: region.start,
        end: region.end,
        text,
        re_rendered: true,
        path: path.clone(),
    })
}

/// The range a single-line value may be written into, and what goes in front of it.
fn value_region(source: &str, parent: &Span, step: &Step, value: &Span) -> Option<Region> {
    match step {
        Step::Field(key) => {
            let entry = parent.entry(key)?;
            let value = &entry.value;
            if begins_later(source, entry.key_end, value.start()) {
                Some(Region {
                    start: entry.key_end + 1,
                    end: value.end(),
                    prefix: " ",
                })
            } else {
                Some(Region {
                    start: value.start(),
                    end: value.end(),
                    prefix: "",
                })
            }
        }
        Step::Index(at) => {
            let item = parent.item(*at)?;
            match item.dash {
                Some(dash) => Some(Region {
                    start: dash,
                    end: value.end(),
                    prefix: "- ",
                }),
                None => Some(Region {
                    start: value.start(),
                    end: value.end(),
                    prefix: "",
                }),
            }
        }
    }
}

/// The range the enclosing entry (`key: value`, or `- value`) may be re-rendered into.
fn entry_region(parent: &Span, step: &Step, value: &Span) -> Option<Region> {
    let start = match step {
        Step::Field(key) => parent.entry(key)?.key_start,
        Step::Index(at) => {
            let item = parent.item(*at)?;
            item.dash.unwrap_or_else(|| item.value.start())
        }
    };
    Some(Region {
        start,
        end: value.end(),
        prefix: "",
    })
}

/// True when `to` starts on a line below `from`.
fn begins_later(source: &str, from: usize, to: usize) -> bool {
    source.get(from..to).is_some_and(|s| s.contains('\n'))
}

/// `key: value` or `- value` for `node`, at the indentation `start` sits at.
fn emit_entry(source: &str, step: &Step, node: &Node, start: usize) -> Option<String> {
    let indent = column(source, start)?;
    let entry = match step {
        Step::Field(key) => Node::Map(vec![(key.clone(), node.clone())]),
        Step::Index(_) => Node::Seq(vec![node.clone()]),
    };
    let text = unity_asset_yaml::node_to_string(&entry, indent);
    let pad = " ".repeat(indent);
    let text = text.strip_prefix(pad.as_str()).unwrap_or(&text);
    Some(text.trim_end_matches('\n').to_owned())
}

/// The column `pos` sits at.
fn column(source: &str, pos: usize) -> Option<usize> {
    let line_start = source.get(..pos)?.rfind('\n').map_or(0, |i| i + 1);
    Some(pos - line_start)
}

/// The node on one line, or `None` when it needs a line of its own (a block collection, a
/// wrapped flow collection, a multi-line string).
fn inline_text(node: &Node) -> Option<String> {
    let block = match node {
        Node::Map(map) => !map.is_empty(),
        Node::Seq(items) => !items.is_empty(),
        _ => false,
    };
    if block {
        return None;
    }
    let text = unity_asset_yaml::node_to_string(node, 0);
    let text = text.trim_end_matches('\n');
    (!text.contains('\n')).then(|| text.to_owned())
}

/// Every path at which `edited` differs from `base`, deepest node first.
fn changed_paths(base: &Node, edited: &Node) -> Vec<FieldPath> {
    let mut out = Vec::new();
    walk(base, edited, &mut Vec::new(), &mut out);
    out
}

fn walk(base: &Node, edited: &Node, path: &mut Vec<Step>, out: &mut Vec<FieldPath>) {
    if let (Some(a), Some(b)) = (base.as_map(), edited.as_map()) {
        if a.len() == b.len() && a.iter().zip(b).all(|((ka, _), (kb, _))| ka == kb) {
            for ((key, av), (_, bv)) in a.iter().zip(b) {
                path.push(Step::Field(key.clone()));
                walk(av, bv, path, out);
                path.pop();
            }
            return;
        }
    }
    if let (Some(a), Some(b)) = (base.as_seq(), edited.as_seq()) {
        if a.len() == b.len() {
            for (i, (av, bv)) in a.iter().zip(b).enumerate() {
                path.push(Step::Index(i));
                walk(av, bv, path, out);
                path.pop();
            }
            return;
        }
    }
    if base != edited {
        out.push(FieldPath::from_steps(path.clone()));
    }
}

/// The span `steps` name.
fn follow<'a>(spans: &'a Span, steps: &[Step]) -> Option<&'a Span> {
    let mut cur = spans;
    for step in steps {
        cur = match step {
            Step::Field(key) => cur.get(key)?,
            Step::Index(at) => cur.at(*at)?,
        };
    }
    Some(cur)
}

/// The node `steps` name.
fn node_at<'a>(node: &'a Node, steps: &[Step]) -> Option<&'a Node> {
    let mut cur = node;
    for step in steps {
        cur = match step {
            Step::Field(key) => cur.get(key)?,
            Step::Index(at) => cur.as_seq()?.get(*at)?,
        };
    }
    Some(cur)
}
