//! `Node` → `Val`, with or without a template.

use crate::to_node::TYPELESS_KEY;
use unity_asset_io::Val;
use unity_asset_yaml::{format_f32, Node};

/// Read a node, inferring the `Val` variants from the spelling: integers become `Int`
/// (`UInt` above `i64::MAX`), floats `F32` when the text is the shortest `f32` spelling
/// and `F64` otherwise, a `{fileID: P}` / `{fileID, guid, type}` mapping a reference (one
/// value whose members are its keys, as Unity spells it), and strings `Str`.
///
/// A template ([`node_to_val_like`]) only decides how nested values are typed; the mapping
/// itself is read from its own spelling, so a text asset and a bundle agree on it.
pub fn node_to_val(n: &Node) -> Val {
    match n {
        Node::Null => Val::Str(String::new()),
        Node::Bool(b) => Val::Bool(*b),
        Node::Int(num) => match num.as_i64() {
            Some(i) => Val::Int(i),
            None => num
                .as_u64()
                .map_or_else(|| Val::Str(num.text().to_owned()), Val::UInt),
        },
        Node::Float(num) => {
            let f = num.as_f64().unwrap_or(f64::NAN);
            let narrow = f as f32;
            if f.is_nan() || f.is_infinite() || format_f32(narrow) == num.text() {
                Val::F32(narrow)
            } else {
                Val::F64(f)
            }
        }
        Node::Str(t) => Val::Str(t.value().to_owned()),
        Node::Seq(items) | Node::FlowSeq(items) => {
            Val::Arr(items.iter().map(node_to_val).collect())
        }
        Node::Map(m) | Node::Flow(m) => map_to_val(m, None),
    }
}

/// Read a node using `template` (the original value) to decide each variant.
///
/// Where the node and the template disagree structurally (a field only one has) the
/// part without a template falls back to [`node_to_val`].
pub fn node_to_val_like(n: &Node, template: &Val) -> Val {
    match template {
        Val::Bool(_) => Val::Bool(n.as_i64().is_some_and(|i| i != 0) || n.as_bool() == Some(true)),
        Val::Int(_) => n.as_i64().map_or_else(|| node_to_val(n), Val::Int),
        Val::UInt(_) => n.as_u64().map_or_else(|| node_to_val(n), Val::UInt),
        Val::F32(_) => n.as_f32().map_or_else(|| node_to_val(n), Val::F32),
        Val::F64(_) => n.as_f64().map_or_else(|| node_to_val(n), Val::F64),
        Val::Str(_) => Val::Str(n.scalar_text().unwrap_or_default().to_owned()),
        Val::Bytes(_) => match unhex(n.scalar_text().unwrap_or_default()) {
            Some(b) => Val::Bytes(b),
            None => node_to_val(n),
        },
        Val::Typeless(_) => match unhex(n.scalar_text().unwrap_or_default()) {
            Some(b) => Val::Typeless(b),
            None => node_to_val(n),
        },
        Val::Arr(tmpl) => match n.as_seq() {
            Some(items) => Val::Arr(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| match tmpl.get(i).or(tmpl.first()) {
                        Some(t) => node_to_val_like(item, t),
                        None => node_to_val(item),
                    })
                    .collect(),
            ),
            None => node_to_val(n),
        },
        Val::Obj(_) => match n {
            Node::Map(m) | Node::Flow(m) => map_to_val(m, Some(template)),
            _ => node_to_val(n),
        },
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    s.as_bytes()
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

fn map_to_val(m: &[(String, Node)], template: Option<&Val>) -> Val {
    // A bundle `PPtr` template restores the bundle layout `{m_FileID, m_PathID}` from the
    // text's reference, which is the only way the text can spell a pointer. Without such a
    // template the mapping is read exactly as it is written: a `{fileID}` / `{fileID, guid,
    // type}` reference is one value whose members are the keys, so it reads back the same.
    if template.is_some_and(is_bundle_pptr) {
        if let Some(pair) = bundle_pptr(m) {
            return pair;
        }
    }
    let mut out: Vec<(String, Val)> = Vec::with_capacity(m.len());
    for (k, v) in m {
        // `<name>: <size>` + `_typelessdata: <hex>` fold back into one `Typeless` field.
        if k == TYPELESS_KEY {
            if let (Some(prev), Some(bytes)) = (
                out.last_mut(),
                v.scalar_text()
                    .map(str::to_owned)
                    .as_deref()
                    .and_then(unhex),
            ) {
                if prev.1.as_i64().is_some_and(|n| n as usize == bytes.len()) {
                    prev.1 = Val::Typeless(bytes);
                    continue;
                }
            }
        }
        let val = match template.and_then(|t| t.get(k)) {
            // The size key of a `TypelessData` field: a plain integer until the payload key;
            // size 0 has no payload key at all.
            Some(Val::Typeless(_)) if v.as_i64() == Some(0) => Val::Typeless(Vec::new()),
            Some(Val::Typeless(_)) | None => node_to_val(v),
            Some(t) => node_to_val_like(v, t),
        };
        out.push((k.clone(), val));
    }
    Val::Obj(out)
}

/// `{fileID: P}` / `{fileID: P, m_FileID: F}` → the bundle `PPtr` `{m_FileID, m_PathID}`.
///
/// Only used with a bundle template: the text's reference is the pointer that template holds
/// (a `{fileID, guid, type}` reference names a GUID, not a file index, so it stays a struct).
fn bundle_pptr(m: &[(String, Node)]) -> Option<Val> {
    let find = |k: &str| m.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let path = find("fileID")?;
    if m.iter().any(|(k, _)| k != "fileID" && k != "m_FileID") {
        return None;
    }
    let file = find("m_FileID").and_then(Node::as_i64).unwrap_or(0);
    let path = path.as_i64()?;
    Some(Val::Obj(vec![
        ("m_FileID".to_owned(), Val::Int(file)),
        ("m_PathID".to_owned(), Val::Int(path)),
    ]))
}

/// True for the bundle layout of a pointer: exactly `{m_FileID, m_PathID}`.
fn is_bundle_pptr(value: &Val) -> bool {
    value
        .obj()
        .is_some_and(|f| f.len() == 2 && f[0].0 == "m_FileID" && f[1].0 == "m_PathID")
}
