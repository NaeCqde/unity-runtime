//! `unity set`: change one field of one text document and write the file back.
//!
//! The edit goes into the document's parsed nodes, not into its field tree, so the document is
//! re-emitted with the spelling Unity wrote (`{fileID: 0}` stays one line, an integer stays an
//! integer): only the edited line changes. Every other document of the file is echoed from the
//! chunk it came from, so it cannot change at all.
//!
//! The kinds the command line can write are the ones the text dialect spells without guessing:
//! `int`, `float`, `string`, `bool`, a whole struct or array from a flow literal, and a
//! reference (`{fileID: 1, guid: …, type: 2}`), which is written as the one-line flow map Unity
//! spells. Everything else fails with a reason instead of being coerced: a byte blob has no
//! scalar form, and an integral float literal would read back as an int.

use crate::classes;
use crate::input::Input;
use crate::output::print_json;
use crate::select;
use crate::value;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use unity_asset::{lookup, node_get, node_set, FieldPath, Kind, TextDocument};
use unity_yaml::{Node, Number};

/// The arguments of `unity set`.
pub struct Args<'a> {
    /// The text asset to read.
    pub file: &'a Path,
    /// The document's path id, when the file holds more than one.
    pub path_id: Option<i64>,
    /// The document's class (id or name).
    pub class: Option<&'a str>,
    /// The field path to replace.
    pub field: &'a str,
    /// The value, as text.
    pub value: &'a str,
    /// `auto` (keep the field's kind) or one of `int`, `float`, `string`, `bool`.
    pub kind: &'a str,
    /// The file to write.
    pub out: Option<&'a Path>,
    /// Write over the input file.
    pub in_place: bool,
    /// Overwrite an existing `--out` file.
    pub force: bool,
    /// Print one JSON document.
    pub json: bool,
}

/// Run `unity set`.
pub fn run(args: Args<'_>) -> Result<()> {
    let target = destination(&args)?;
    let input = Input::open(args.file)?;
    let class = args
        .class
        .map(|name| classes::resolve(&input, name))
        .transpose()?;
    let (_, mut asset) = input.into_asset()?;
    let path = FieldPath::parse(args.field)?;
    let at = select::document_with_field(&asset, args.file, args.path_id, class, &path)?;
    let label = select::label(&asset.documents()[at]);
    let before: Vec<String> = asset
        .documents()
        .iter()
        .map(TextDocument::to_text)
        .collect();
    let old = lookup(asset.documents()[at].val(), &path)
        .map_err(|e| anyhow!("{label}: {e}"))?
        .clone();
    let mut doc = asset.documents()[at].to_document();
    let replacement = match node_get(&doc.body, &path) {
        Some(current) => plan(&path, current, args.kind, args.value)?,
        None => return Err(not_in_text(&doc.body, &path, &label)),
    };
    if !node_set(&mut doc.body, &path, replacement) {
        bail!("{label}: `{path}` cannot be written: the field tree and the text disagree");
    }
    asset.documents_mut()[at].set_document(doc);
    let after: Vec<String> = asset
        .documents()
        .iter()
        .map(TextDocument::to_text)
        .collect();
    let documents_changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    let new = lookup(asset.documents()[at].val(), &path)
        .map_err(|e| anyhow!("{label}: the edit removed `{path}`: {e}"))?
        .clone();
    let changed = !new.identical(&old);
    let text = asset.to_text();
    std::fs::write(&target, &text).with_context(|| format!("writing {}", target.display()))?;
    if args.json {
        return print_json(&json!({
            "pathId": asset.documents()[at].file_id(),
            "class": asset.documents()[at].type_name(),
            "field": path.to_string(),
            "old": value::to_json(&old),
            "new": value::to_json(&new),
            "changed": changed,
            "bytes": text.len(),
            "documentsChanged": documents_changed,
        }));
    }
    println!(
        "{label} {}: {} -> {}",
        path,
        value::show(&old),
        value::show(&new)
    );
    println!(
        "wrote {} ({} bytes, {} of {} document(s) changed{})",
        target.display(),
        text.len(),
        documents_changed,
        before.len(),
        if changed { "" } else { ", value unchanged" }
    );
    Ok(())
}

/// The file to write, after the refusal rules of `--out` and `--in-place`.
fn destination(args: &Args) -> Result<PathBuf> {
    match (args.out, args.in_place) {
        (Some(out), false) => {
            if out.exists() && !args.force {
                bail!("{} exists: pass --force to overwrite it", out.display());
            }
            Ok(out.to_path_buf())
        }
        (None, true) => {
            let meta = std::fs::metadata(args.file)
                .with_context(|| format!("reading {}", args.file.display()))?;
            if meta.permissions().readonly() {
                bail!(
                    "{} is read-only: pass --out <file> instead of --in-place",
                    args.file.display()
                );
            }
            Ok(args.file.to_path_buf())
        }
        (None, false) => bail!(
            "pass --out <file> to write a new file, or --in-place to rewrite {}",
            args.file.display()
        ),
        (Some(_), true) => bail!("pass exactly one of --out <file> and --in-place"),
    }
}

/// The error for a path the field tree has but the text does not spell the same way.
///
/// The two trees disagree for the keys the text rewrites (`_typelessdata` is folded into the
/// blob field, `m_TagString` replaces the runtime `m_Tag`); saying which path it was beats
/// "missing".
fn not_in_text(body: &Node, path: &FieldPath, label: &str) -> anyhow::Error {
    let steps = path.steps();
    let parent = FieldPath::from_steps(steps[..steps.len().saturating_sub(1)].to_vec());
    if let Some(node) = node_get(body, &parent) {
        return anyhow!(
            "{label}: cannot set `{path}`: the text spells `{}` as `{}`, whose members are not \
             the field tree's",
            parent,
            one_line(node)
        );
    }
    anyhow!("{label}: `{path}` is in the field tree but not in the text (the two disagree)")
}

/// The node to write for `value`, according to the current node and the requested kind.
fn plan(path: &FieldPath, current: &Node, kind: &str, value: &str) -> Result<Node> {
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
    let wrapped = format!("{}--- !u!1 &1\nX: {value}\n", unity_yaml::HEADER);
    parse_value(&wrapped, value)
}

/// `value` in block form: the same members one per line (`fileID: 1`).
fn block(value: &str) -> Result<Node> {
    let body: String = value.lines().map(|line| format!("  {line}\n")).collect();
    let wrapped = format!("{}--- !u!1 &1\nX:\n{body}", unity_yaml::HEADER);
    parse_value(&wrapped, value)
}

fn parse_value(wrapped: &str, what: &str) -> Result<Node> {
    let docs = unity_yaml::parse(wrapped)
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
    unity_yaml_bridge::reference(entries).ok_or_else(|| {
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
fn one_line(node: &Node) -> String {
    unity_yaml::node_to_string(node, 0)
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
