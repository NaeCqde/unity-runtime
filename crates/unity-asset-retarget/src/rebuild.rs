//! Best-effort re-encoding for the classes the rule table declares unconvertible.
//!
//! The Shader type tree is the layout of one compiled shader: it is restructured between
//! 2019.4 and 2022.3 and no value mapping exists. The target version still refuses a type
//! table entry written in the other version's blob format, so the object must be written
//! again against the target tree. [`conform`] builds the target tree's value shape and
//! copies every field whose path and value kind survived; everything else becomes the
//! zero value. The result parses, but the shader itself is not usable — the caller warns.

use unity_asset_io::{Node, TypeTree, Val};

/// A value of `tree`'s shape that keeps what `old` can contribute.
pub fn conform(tree: &TypeTree, old: &Val) -> Val {
    match tree.nodes().first() {
        Some(root) => build(tree, root, old),
        None => Val::Obj(Vec::new()),
    }
}

fn build(tree: &TypeTree, node: &Node, old: &Val) -> Val {
    if is_leaf_type(&node.typ) {
        return copy_leaf(node, old).unwrap_or_else(|| zero(node, old));
    }
    if let Some(found) = copy_leaf(node, old) {
        return found;
    }
    let Some(first) = node.children.first().and_then(|&i| tree.node(i)) else {
        return zero(node, old);
    };
    if first.typ == "Array" {
        return build_array(tree, node, first, old);
    }
    let mut fields = Vec::with_capacity(node.children.len());
    for &child in &node.children {
        let Some(child_node) = tree.node(child) else {
            continue;
        };
        let previous = field(old, &child_node.name);
        let value = match previous {
            Some(v) => build(tree, child_node, v),
            None => build(tree, child_node, &Val::Obj(Vec::new())),
        };
        fields.push((child_node.name.clone(), value));
    }
    Val::Obj(fields)
}

/// An array node: keep the old elements when there are exactly as many of them.
fn build_array(tree: &TypeTree, node: &Node, array: &Node, old: &Val) -> Val {
    let Some(&elem) = array.children.get(1) else {
        return Val::Arr(Vec::new());
    };
    let Some(element) = tree.node(elem) else {
        return Val::Arr(Vec::new());
    };
    match old {
        Val::Bytes(bytes) => Val::Bytes(bytes.clone()),
        Val::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(build(tree, element, item));
            }
            let _ = node;
            Val::Arr(out)
        }
        _ => Val::Arr(Vec::new()),
    }
}

/// Whether the node is stored as one value, even when the tree hangs the characters of a
/// `string` under it as a `char` array (which is how Unity spells a string).
fn is_leaf_type(typ: &str) -> bool {
    matches!(
        typ,
        "SInt8"
            | "char"
            | "UInt8"
            | "short"
            | "SInt16"
            | "unsigned short"
            | "UInt16"
            | "int"
            | "SInt32"
            | "unsigned int"
            | "UInt32"
            | "Type*"
            | "long long"
            | "SInt64"
            | "unsigned long long"
            | "UInt64"
            | "FileSize"
            | "float"
            | "double"
            | "bool"
            | "string"
            | "TypelessData"
    )
}

/// A primitive leaf whose old value has the same kind.
fn copy_leaf(node: &Node, old: &Val) -> Option<Val> {
    let same = matches!(
        (node.typ.as_str(), old),
        (
            "int" | "SInt32" | "SInt8" | "SInt16" | "SInt64",
            Val::Int(_)
        ) | (
            "unsigned int"
                | "UInt8"
                | "char"
                | "UInt16"
                | "unsigned short"
                | "UInt32"
                | "UInt64"
                | "unsigned long long"
                | "Type*"
                | "FileSize",
            Val::UInt(_)
        ) | ("float", Val::F32(_))
            | ("double", Val::F64(_))
            | ("bool", Val::Bool(_))
            | ("string", Val::Str(_))
    );
    if same {
        return Some(old.clone());
    }
    if node.typ == "TypelessData" {
        if let Val::Typeless(bytes) = old {
            return Some(Val::Typeless(bytes.clone()));
        }
    }
    None
}

/// The zero value of a leaf node.
fn zero(node: &Node, old: &Val) -> Val {
    match node.typ.as_str() {
        "int" | "SInt32" | "SInt8" | "SInt16" | "SInt64" => Val::Int(0),
        "unsigned int" | "UInt8" | "char" | "UInt16" | "unsigned short" | "UInt32" | "UInt64"
        | "unsigned long long" | "Type*" | "FileSize" => Val::UInt(0),
        "float" => Val::F32(0.0),
        "double" => Val::F64(0.0),
        "bool" => Val::Bool(false),
        "string" => Val::Str(String::new()),
        "TypelessData" => Val::Typeless(Vec::new()),
        _ => match old {
            Val::Bytes(b) => Val::Bytes(b.clone()),
            _ => Val::Obj(Vec::new()),
        },
    }
}

/// The field `name` of a struct value.
fn field<'a>(value: &'a Val, name: &str) -> Option<&'a Val> {
    match value {
        Val::Obj(fields) => fields
            .iter()
            .find_map(|(n, v)| if n == name { Some(v) } else { None }),
        _ => None,
    }
}
