//! `unity-toolkit asset set`: the `--value` text turned into the node to write (a literal).
//!
//! The kind of the field decides the reading (`int`, `float`, `string`, `bool`, a reference, a
//! whole struct or array from a flow literal); a value that cannot be read as that kind is a
//! refusal with a reason, never a guess.

use anyhow::{anyhow, bail, Result};
use unity_asset::{FieldPath, Kind};
use unity_asset_yaml::{Node, Number};

/// The node to write for `value`, according to the current node and the requested kind.
pub(super) fn plan(path: &FieldPath, current: &Node, kind: &str, value: &str) -> Result<Node> {
    let kind = if kind.eq_ignore_ascii_case("auto") {
        Kind::of_node(current)
    } else {
        Kind::parse_target(kind).ok_or_else(|| {
            anyhow!("unknown --kind {kind:?}: use auto, int, float, string or bool")
        })?
    };
    match kind {
        Kind::Ref => reference(path, current, value),
        Kind::Bytes => bail!(
            "cannot set `{path}`: it is a byte blob, which the text dialect only spells as a \
             hexadecimal string (that would read back as a string)"
        ),
        Kind::Object | Kind::Array => container(path, current, kind, value),
        Kind::Bool => bool_node(current, value),
        Kind::Int => Ok(Node::int(parse_int(value)?)),
        Kind::UInt => value
            .trim()
            .parse::<u64>()
            .map(Node::uint)
            .map_err(|_| anyhow!("cannot write `{value}` as an unsigned int")),
        Kind::Float => float_node(value),
        Kind::String => Ok(Node::str(value)),
        Kind::Empty => Ok(Node::plain(value)),
    }
}

/// A whole struct or array, from a flow literal (`{x: 0, y: 0}`, `[{fileID: 0}]`).
fn container(path: &FieldPath, current: &Node, kind: Kind, value: &str) -> Result<Node> {
    let what = if kind == Kind::Object {
        "a struct"
    } else {
        "an array"
    };
    if !(value.starts_with('{') || value.starts_with('[')) {
        bail!(
            "cannot set `{path}`: it is {what}; pass a flow literal such as `{}`",
            example(current)
        );
    }
    let node = flow(value)?;
    let matches = match kind {
        Kind::Object => node.as_map().is_some(),
        _ => node.as_seq().is_some(),
    };
    if !matches {
        bail!("cannot set `{path}`: it is {what}, but `{value}` is not");
    }
    Ok(node)
}

/// `value` as the YAML node it spells (a flow collection, a scalar, ...).
fn flow(value: &str) -> Result<Node> {
    let wrapped = format!("{}--- !u!1 &1\nX: {value}\n", unity_asset_yaml::HEADER);
    parse_value(&wrapped, value)
}

/// `value` in block form: the same members one per line (`fileID: 1`).
fn block(value: &str) -> Result<Node> {
    let body: String = value.lines().map(|line| format!("  {line}\n")).collect();
    let wrapped = format!("{}--- !u!1 &1\nX:\n{body}", unity_asset_yaml::HEADER);
    parse_value(&wrapped, value)
}

fn parse_value(wrapped: &str, what: &str) -> Result<Node> {
    let docs = unity_asset_yaml::parse(wrapped)
        .map_err(|e| anyhow!("cannot read `{what}` as a YAML value: {e}"))?;
    // A document's top-level key is its `Type:`; the body is the value under the key.
    match docs.first() {
        Some(doc) if doc.r#type == "X" => Ok(doc.body.clone()),
        _ => Err(anyhow!("cannot read `{what}` as a YAML value")),
    }
}

/// How a reference may be written, for the error messages.
const REFERENCE_FORM: &str =
    "`{fileID: N}` or `{fileID: N, guid: <32 hex>, type: N}`, or the same members one per line";

/// A reference value, written the way Unity spells one.
///
/// A reference is `{fileID}`, `{fileID, guid, type}` or `{fileID, guid, type, …}` — one value,
/// not a struct with members — so it is written as a single flow map with `fileID` first,
/// whatever order the value used (`--value 'guid: …, fileID: 1'` still writes Unity's order).
fn reference(path: &FieldPath, current: &Node, value: &str) -> Result<Node> {
    // `{…}` and `[…]` are flow; a value that names members one per line is the block form.
    let first = value.trim_start().chars().next();
    let block_form = !matches!(first, Some('{' | '[')) && value.contains(':');
    let parsed = if block_form {
        block(value)?
    } else {
        flow(value)?
    };
    let Some(entries) = parsed.as_map() else {
        bail!(
            "cannot set `{path}`: it is the reference `{}`, so the value must be a reference too \
             ({REFERENCE_FORM})",
            one_line(current)
        );
    };
    let member = |name: &str| entries.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    let Some(file) = member("fileID") else {
        bail!(
            "cannot set `{path}`: the value has no `fileID`, which every reference names \
             ({REFERENCE_FORM})"
        );
    };
    if file.as_i64().is_none() {
        bail!(
            "cannot set `{path}`: `fileID` must be an integer, not `{}`",
            one_line(file)
        );
    }
    if let Some(guid) = member("guid") {
        let text = guid.scalar_text().unwrap_or_default();
        if !is_guid(text) {
            bail!("cannot set `{path}`: `guid` must be 32 hexadecimal digits, not `{text}`");
        }
    }
    if let Some(kind) = member("type") {
        if kind.as_i64().is_none() {
            bail!(
                "cannot set `{path}`: `type` must be an integer, not `{}`",
                one_line(kind)
            );
        }
    }
    unity_asset_yaml_bridge::reference(entries).ok_or_else(|| {
        anyhow!(
            "cannot set `{path}`: `{}` is not a reference",
            one_line(&parsed)
        )
    })
}

/// 32 hexadecimal digits, Unity's spelling of a GUID.
fn is_guid(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// An integer literal (a float spelling with no fraction is accepted: `4.0` is `4`).
fn parse_int(value: &str) -> Result<i64> {
    let text = value.trim();
    if let Ok(int) = text.parse::<i64>() {
        return Ok(int);
    }
    if text == "true" || text == "false" {
        bail!(
            "cannot write `{text}` as an int: the text dialect spells booleans 0 and 1, so a bool \
             field is an int field here; pass 1 or 0 (or --kind bool)"
        );
    }
    match text.parse::<f64>() {
        Ok(f) if f.fract() == 0.0 && f.is_finite() && f.abs() < 9.2e18 => Ok(f as i64),
        Ok(_) => bail!("cannot write `{text}` as an int: it has a fractional part"),
        Err(_) => bail!("cannot write `{text}` as an int: it is not a number"),
    }
}

/// A float literal, kept exactly as written: an integral spelling would read back as an int.
fn float_node(value: &str) -> Result<Node> {
    let text = value.trim();
    let special = matches!(text, "Infinity" | "-Infinity" | "NaN");
    if !special && text.parse::<f64>().is_err() {
        bail!("cannot write `{text}` as a float: it is not a number");
    }
    let fractional = text.contains('.') || text.contains('e') || text.contains('E') || special;
    if !fractional {
        bail!(
            "cannot write `{text}` as a float: the text dialect would read it back as an int; \
             write `{text}.0`"
        );
    }
    Ok(Node::Float(Number::from_text(text)))
}

/// `true`/`false`, spelled `1`/`0` when the field is spelled that way (Unity's form).
fn bool_node(current: &Node, value: &str) -> Result<Node> {
    let flag = match value.trim() {
        "true" | "1" => true,
        "false" | "0" => false,
        other => bail!("cannot write `{other}` as a bool: pass true, false, 1 or 0"),
    };
    Ok(match current {
        Node::Bool(_) => Node::bool(flag),
        _ => Node::int(i64::from(flag)),
    })
}

/// A node on one line, however the emitter would wrap it.
pub(super) fn one_line(node: &Node) -> String {
    unity_asset_yaml::node_to_string(node, 0)
        .trim()
        .replace('\n', " ")
}

/// The shape of `node`, as an example of the literal [`container`] wants.
fn example(node: &Node) -> String {
    match node {
        Node::Map(map) | Node::Flow(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, item)| format!("{key}: {}", sample(item)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Node::Seq(items) | Node::FlowSeq(items) => {
            format!(
                "[{}]",
                items.iter().map(sample).collect::<Vec<_>>().join(", ")
            )
        }
        other => sample(other),
    }
}

/// A one-line stand-in for one value, for an example literal.
fn sample(node: &Node) -> String {
    match node {
        Node::Null => "\"\"".to_owned(),
        Node::Bool(_) | Node::Int(_) | Node::Float(_) => "0".to_owned(),
        Node::Str(_) => "\"text\"".to_owned(),
        Node::Seq(_) | Node::FlowSeq(_) => "[]".to_owned(),
        Node::Map(map) | Node::Flow(map) => {
            if map.iter().any(|(key, _)| key == "fileID") {
                "{fileID: 0}".to_owned()
            } else {
                "{...}".to_owned()
            }
        }
    }
}
