//! Bridge between [`unity_asset_io::Val`] (the field tree of a bundle object) and Unity text
//! YAML ([`unity_asset_yaml::Node`]).
//!
//! * [`val_to_node`] writes a `Val` the way Unity's YAML serializer lays it out.
//! * [`node_to_val`] reads YAML back, inferring the `Val` variants from the spelling (a
//!   `{fileID: …}` mapping is the reference Unity wrote, not a bundle pointer).
//! * [`node_to_val_like`] reads YAML back using the original `Val` as a *type template*,
//!   which restores everything the text form loses (`bool` vs `int`, `f32` vs `f64`,
//!   `u64` vs `i64`, byte blobs, and the `PPtr` struct, whose text spelling is a reference).
//!   `Val → Node → text → Node → Val` is then the identity.
//! * [`object_document`], [`write_asset`] and [`read_asset`] frame one object as a
//!   Unity YAML document.
//!
//! # How a `Val` is spelled
//!
//! | `Val` | YAML |
//! |---|---|
//! | `Bool` | `1` / `0` (as Unity writes it) |
//! | `Int`, `UInt` | integer literal |
//! | `F32`, `F64` | shortest round-trip float; `Infinity`, `-Infinity`, `NaN` |
//! | `Str` | plain, single- or double-quoted as needed; empty → `key: ` |
//! | `Bytes` | lower-case hex string (`m_IndexBuffer: 0001...`; empty → `key: `) |
//! | `Typeless` | two sibling keys: `<name>: <byte count>` then `_typelessdata: <hex>` (`m_DataSize`, `image data`) |
//! | `Arr` | block sequence, `[]` when empty |
//! | `Obj` | block mapping; `x/y/z/w`, `r/g/b/a` or `x/y/width/height` structs of scalars as one-line flow; a struct with a `fileID` member as a one-line reference (`{fileID: 1}`, `{fileID: 1, guid: …, type: 2}`) |
//! | `PPtr` (`m_FileID`, `m_PathID`, a bundle value) | `{fileID: <path id>}`; a non-zero file index adds `m_FileID: <n>` |
//!
//! A text reference has **one** representation on the way in: a struct whose members are the
//! keys the text spells (`fileID`, `guid`, `type`), so `{fileID: 9}` and
//! `{fileID: 9, guid: …, type: 3}` are both references and neither turns into the bundle's
//! `{m_FileID, m_PathID}` pair. [`unity_asset_io::Val::pptr`] reads both spellings as the pair, which
//! is how the scene and model layer keeps resolving text pointers.
//!
//! Differences from a Unity-written file: no field is added or renamed (Unity adds
//! `m_ObjectHideFlags`, `serializedVersion`, `m_CorrespondingSourceObject` ... only when
//! the type tree lacks them; a bundle's type tree already has them), and cross-file
//! `PPtr`s keep their file index instead of a `guid`, because a bundle has no GUIDs.

mod from_node;
mod to_node;

pub use from_node::{node_to_val, node_to_val_like};
pub use to_node::{reference, val_to_node, val_to_node_with, PPtrHook, TYPELESS_KEY};

use anyhow::{anyhow, Result};
use unity_asset_io::class_ids::class_name;
use unity_asset_io::Val;
use unity_asset_yaml::UnityDocument;

/// Frame one bundle object as a Unity YAML document (`--- !u!<class> &<path id>`).
///
/// `val` must be a struct value (a `Val::Obj`); the class name comes from the class-id
/// table, `Object` for ids it does not know.
pub fn object_document(class_id: i32, path_id: i64, val: &Val) -> UnityDocument {
    let ty = class_name(class_id).unwrap_or("Object");
    UnityDocument::new(class_id, path_id, ty, val_to_node(val))
}

/// Write one document with the Unity header.
pub fn write_asset(doc: &UnityDocument) -> String {
    unity_asset_yaml::to_string(std::slice::from_ref(doc))
}

/// Read the first document of a Unity text asset as a `Val`.
pub fn read_asset(text: &str) -> Result<Val> {
    let docs = unity_asset_yaml::parse(text)?;
    let doc = docs
        .first()
        .ok_or_else(|| anyhow!("the asset contains no documents"))?;
    Ok(node_to_val(&doc.body))
}

/// Read the first document using `template` for the variants (see [`node_to_val_like`]).
pub fn read_asset_like(text: &str, template: &Val) -> Result<Val> {
    let docs = unity_asset_yaml::parse(text)?;
    let doc = docs
        .first()
        .ok_or_else(|| anyhow!("the asset contains no documents"))?;
    Ok(node_to_val_like(&doc.body, template))
}

/// Strict equality of two values: same variants, floats compared by bits (`NaN == NaN`).
pub fn identical(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::F32(x), Val::F32(y)) => x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()),
        (Val::F64(x), Val::F64(y)) => x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()),
        (Val::Arr(x), Val::Arr(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| identical(p, q))
        }
        (Val::Obj(x), Val::Obj(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((n, p), (m, q))| n == m && identical(p, q))
        }
        (x, y) => x == y,
    }
}
