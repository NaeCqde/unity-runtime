//! Re-lay a bundle object out the way Unity 2022.3 writes the same class as text YAML.
//!
//! A bundle's type tree is the *runtime* layout: it lacks the editor header
//! (`m_ObjectHideFlags`, `m_CorrespondingSourceObject`, ...), the `serializedVersion`
//! markers and a few editor-only fields, and it carries runtime-only fields (baked lightmap
//! indices) the editor format does not have. Unity matches YAML keys by name, but a
//! `Mesh` whose `m_VertexData` has no `serializedVersion` or whose `TypelessData` is spelled
//! wrongly loads empty, so the exporter writes the editor layout instead.
//!
//! A class is described by a [`Field`] list taken from Unity-authored reference assets
//! (`refmesh.asset`, `refprefab.prefab`): [`reshape`] builds the struct in that order, takes
//! each value from the bundle object by name, supplies Unity's defaults for editor-only
//! fields and reports the bundle fields the layout has no place for.

mod objects;
mod pod;
mod specs;

pub use pod::pack_arrays;

use unity_asset_io::Val;

/// A default value for a field the bundle does not carry.
#[derive(Clone, Copy, Debug)]
pub enum Def {
    /// An integer (also `bool` fields, which Unity writes `0`/`1`).
    Int(i64),
    /// A float.
    Float(f32),
    /// A string; the empty string is written `key: `.
    Str(&'static str),
    /// A null `PPtr` (`{fileID: 0}`).
    Null,
    /// `{x: 0, y: 0, z: 0}`.
    Zero3,
}

impl Def {
    fn val(self) -> Val {
        match self {
            Def::Int(i) => Val::Int(i),
            Def::Float(f) => Val::F32(f),
            Def::Str(s) => Val::Str(s.to_owned()),
            Def::Null => Val::Obj(vec![
                ("m_FileID".to_owned(), Val::Int(0)),
                ("m_PathID".to_owned(), Val::Int(0)),
            ]),
            Def::Zero3 => Val::Obj(
                ["x", "y", "z"]
                    .map(|k| (k.to_owned(), Val::F32(0.0)))
                    .to_vec(),
            ),
        }
    }
}

/// One entry of a class layout, in Unity's key order.
#[derive(Clone, Copy, Debug)]
pub enum Field {
    /// The four editor header fields every Unity-authored object starts with.
    Header,
    /// The bundle's value; the key is left out when the bundle has none.
    Src(&'static str),
    /// The bundle's value, else the default.
    Or(&'static str, Def),
    /// Always this value (`serializedVersion` markers: the bundle's own number, if any,
    /// belongs to another Unity version).
    Const(&'static str, Def),
    /// A nested struct laid out by the list.
    Sub(&'static str, &'static [Field]),
    /// A list of structs, each laid out by the list.
    Each(&'static str, &'static [Field]),
    /// A value computed from the whole struct being laid out.
    Make(&'static str, fn(&Val) -> Val),
    /// A bundle field that a [`Field::Make`] folds into its result: not reported as dropped.
    Folded(&'static str),
}

impl Field {
    fn name(&self) -> Option<&'static str> {
        match *self {
            Field::Header => None,
            Field::Src(n)
            | Field::Or(n, _)
            | Field::Const(n, _)
            | Field::Sub(n, _)
            | Field::Each(n, _)
            | Field::Make(n, _)
            | Field::Folded(n) => Some(n),
        }
    }
}

/// The layout of `class_id`, when the exporter knows it.
pub fn layout(class_id: i32) -> Option<&'static [Field]> {
    specs::layout(class_id)
}

/// Lay `val` (the fields of one bundle object) out by `fields`. Bundle fields without a
/// place in the layout are appended to `dropped` as dotted paths (`m_LightmapIndex`).
pub fn reshape(val: &Val, fields: &[Field], dropped: &mut Vec<String>) -> Val {
    let empty = Val::Obj(Vec::new());
    let src = if val.obj().is_some() { val } else { &empty };
    let mut out: Vec<(String, Val)> = Vec::with_capacity(fields.len() + 4);
    for f in fields {
        match *f {
            Field::Header => {
                let flags = src.get("m_ObjectHideFlags").cloned();
                out.push(("m_ObjectHideFlags".to_owned(), flags.unwrap_or(Val::Int(0))));
                for k in [
                    "m_CorrespondingSourceObject",
                    "m_PrefabInstance",
                    "m_PrefabAsset",
                ] {
                    out.push((k.to_owned(), Def::Null.val()));
                }
            }
            Field::Src(n) => {
                if let Some(v) = src.get(n) {
                    out.push((n.to_owned(), v.clone()));
                }
            }
            Field::Or(n, d) => {
                out.push((n.to_owned(), src.get(n).cloned().unwrap_or_else(|| d.val())));
            }
            Field::Const(n, d) => out.push((n.to_owned(), d.val())),
            Field::Sub(n, sub) => {
                let inner = src.get(n).unwrap_or(&empty);
                let mut inner_dropped = Vec::new();
                out.push((n.to_owned(), reshape(inner, sub, &mut inner_dropped)));
                dropped.extend(inner_dropped.into_iter().map(|d| format!("{n}.{d}")));
            }
            Field::Each(n, sub) => {
                if let Some(Val::Arr(items)) = src.get(n) {
                    let mut shaped = Vec::with_capacity(items.len());
                    for item in items {
                        let mut inner_dropped = Vec::new();
                        shaped.push(reshape(item, sub, &mut inner_dropped));
                        dropped.extend(inner_dropped.into_iter().map(|d| format!("{n}[].{d}")));
                    }
                    out.push((n.to_owned(), Val::Arr(shaped)));
                } else if let Some(v) = src.get(n) {
                    out.push((n.to_owned(), v.clone()));
                }
            }
            Field::Make(n, make) => out.push((n.to_owned(), make(src))),
            Field::Folded(_) => {}
        }
    }
    if let Some(own) = src.obj() {
        for (k, _) in own {
            let header =
                k == "m_ObjectHideFlags" && fields.iter().any(|f| matches!(f, Field::Header));
            if !header && !fields.iter().any(|f| f.name() == Some(k.as_str())) {
                dropped.push(k.clone());
            }
        }
    }
    Val::Obj(out)
}
