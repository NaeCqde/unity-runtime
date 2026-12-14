//! `Val` → `Node`.

use unity_asset_io::Val;
use unity_asset_yaml::Node;

const XYZW: [&str; 4] = ["x", "y", "z", "w"];
const RGBA: [&str; 4] = ["r", "g", "b", "a"];
const RECT: [&str; 4] = ["x", "y", "width", "height"];

/// The members of a reference, in the order Unity writes them.
const REFERENCE: [&str; 3] = ["fileID", "guid", "type"];

/// Receives `(m_FileID, m_PathID)` of every `PPtr` and returns the node to write for it.
pub type PPtrHook<'a> = &'a mut dyn FnMut(i64, i64) -> Node;

/// Convert a bundle value to the node Unity's YAML serializer would produce.
pub fn val_to_node(v: &Val) -> Node {
    val_to_node_with(v, &mut |file, path| build_pptr(file, &Val::Int(path)))
}

/// Like [`val_to_node`], but every `PPtr` is spelled by `hook`; this is how an exporter
/// rewrites `{fileID}` into `{fileID, guid, type}` once it knows the target asset.
pub fn val_to_node_with(v: &Val, hook: PPtrHook<'_>) -> Node {
    match v {
        Val::Bool(b) => Node::int(i64::from(*b)),
        Val::Int(i) => Node::int(*i),
        Val::UInt(u) => Node::uint(*u),
        Val::F32(f) => Node::float(*f),
        Val::F64(f) => Node::double(*f),
        Val::Str(s) if s.is_empty() => Node::Null,
        Val::Str(s) => Node::str(s.as_str()),
        Val::Bytes(b) => Node::plain(&hex(b)),
        // Only reachable outside a struct (a bare element); inside a struct the size and the
        // payload are two sibling keys, see `obj_to_node`.
        Val::Typeless(b) => Node::plain(&hex(b)),
        Val::Arr(a) => Node::Seq(a.iter().map(|x| val_to_node_with(x, hook)).collect()),
        Val::Obj(fields) => obj_to_node(fields, hook),
    }
}

/// Name of the sibling key that carries the payload of a `TypelessData` field.
pub const TYPELESS_KEY: &str = "_typelessdata";

/// Unity writes `TypelessData` as `<name>: <byte count>` followed, at the same indentation,
/// by `_typelessdata: <hex>`. An empty payload writes the size (`0`) alone, with no
/// `_typelessdata` line.
fn push_typeless(entries: &mut Vec<(String, Node)>, name: &str, data: &[u8]) {
    entries.push((name.to_owned(), Node::uint(data.len() as u64)));
    if !data.is_empty() {
        entries.push((TYPELESS_KEY.to_owned(), Node::plain(&hex(data))));
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    s
}

fn obj_to_node(fields: &[(String, Val)], hook: PPtrHook<'_>) -> Node {
    if let Some((file, path)) = pptr(fields) {
        return hook(file, path);
    }
    let mut entries: Vec<(String, Node)> = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        if let Val::Typeless(data) = v {
            push_typeless(&mut entries, k, data);
        } else {
            entries.push((k.clone(), val_to_node_with(v, hook)));
        }
    }
    if is_flow_struct(fields) {
        Node::flow_from(entries)
    } else if let Some(reference) = reference(&entries) {
        reference
    } else {
        Node::map_from(entries)
    }
}

/// A reference (`{fileID: 1}`, `{fileID: 1, guid: …, type: 2}`) as the one-line flow map Unity
/// writes, its members in Unity's order (`fileID`, `guid`, `type`, then anything else).
///
/// `None` when `entries` has no `fileID` member, which is what makes it a reference: a
/// mapping without one is an ordinary struct. The field tree may hold the members in any
/// order (a `set` value is parsed from user text), so they are reordered here.
pub fn reference(entries: &[(String, Node)]) -> Option<Node> {
    entries.iter().find(|(key, _)| key == "fileID")?;
    let take = |name: &str| {
        entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(key, node)| (key.clone(), node.clone()))
    };
    let mut ordered: Vec<(String, Node)> = Vec::with_capacity(entries.len());
    for name in REFERENCE {
        ordered.extend(take(name));
    }
    ordered.extend(
        entries
            .iter()
            .filter(|(key, _)| !REFERENCE.contains(&key.as_str()))
            .cloned(),
    );
    Some(Node::flow_from(ordered))
}

/// `{m_FileID, m_PathID}` → `{fileID: path}`; a file index other than 0 is kept as an
/// extra `m_FileID` entry (a bundle has no GUID to name the other file with).
fn pptr(fields: &[(String, Val)]) -> Option<(i64, i64)> {
    let [(a, f), (b, p)] = fields else {
        return None;
    };
    (a == "m_FileID" && b == "m_PathID").then(|| (f.as_i64().unwrap_or(0), p.as_i64().unwrap_or(0)))
}

fn build_pptr(file: i64, path: &Val) -> Node {
    let mut entries = vec![("fileID".to_owned(), val_to_node(path))];
    if file != 0 {
        entries.push(("m_FileID".to_owned(), Node::int(file)));
    }
    Node::flow_from(entries)
}

fn is_flow_struct(fields: &[(String, Val)]) -> bool {
    let names = |set: &[&str]| {
        fields.len() <= set.len()
            && fields.len() >= 2
            && fields.iter().zip(set).all(|((n, _), s)| n == s)
    };
    let numeric = fields
        .iter()
        .all(|(_, v)| matches!(v, Val::F32(_) | Val::F64(_) | Val::Int(_) | Val::UInt(_)));
    numeric && (names(&XYZW) || names(&RGBA) || names(&RECT))
}
