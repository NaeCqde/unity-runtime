//! Text assets as scene objects.
//!
//! The hierarchy, world transforms and component lists are `unity-asset-model`'s job; this module
//! only restores the few fields Unity's *text* form leaves out and the typed readers need.

use crate::TextAsset;
use unity_asset_io::Val;

/// `GameObject`, whose text form writes `m_TagString` instead of the runtime `m_Tag` index.
const GAME_OBJECT: i32 = 1;

/// Unity's built-in tag ids (custom project tags are not in the text form).
const TAGS: [&str; 7] = [
    "Untagged",
    "Respawn",
    "Finish",
    "EditorOnly",
    "MainCamera",
    "Player",
    "GameController",
];

/// One object of a text scene in the shape `unity_asset_model` reads.
#[derive(Clone, Debug)]
pub struct SceneObject {
    /// Unity class id.
    pub class_id: i32,
    /// The document's file id.
    pub file_id: i64,
    /// The class name Unity writes (`Transform`, `MeshRenderer`, ...).
    pub type_name: String,
    /// The field tree, with what the text form omits restored ([`scene_val`]).
    pub val: Val,
}

/// The index of a built-in tag name, `None` for a custom tag.
pub fn tag_index(name: &str) -> Option<u64> {
    TAGS.iter()
        .position(|t| *t == name)
        .and_then(|i| u64::try_from(i).ok())
}

/// The field tree as a scene reader expects it.
///
/// A `GameObject` without `m_Tag` gets one derived from `m_TagString` (a custom tag
/// resolves to `Untagged`, 0, because the text carries no tag table). Every other class and
/// every bundle-shaped value is returned unchanged.
pub fn scene_val(class_id: i32, val: &Val) -> Val {
    if class_id != GAME_OBJECT || val.get("m_Tag").is_some() {
        return val.clone();
    }
    let Some(fields) = val.obj() else {
        return val.clone();
    };
    let tag = val
        .get("m_TagString")
        .and_then(Val::as_str)
        .and_then(tag_index)
        .unwrap_or(0);
    let mut out = Vec::with_capacity(fields.len() + 1);
    let mut inserted = false;
    for (name, value) in fields {
        out.push((name.clone(), value.clone()));
        if name == "m_TagString" {
            out.push(("m_Tag".to_owned(), Val::UInt(tag)));
            inserted = true;
        }
    }
    if !inserted {
        out.push(("m_Tag".to_owned(), Val::UInt(tag)));
    }
    Val::Obj(out)
}

impl TextAsset {
    /// Every document of this asset as a scene object, with [`scene_val`] applied.
    pub fn scene_objects(&self) -> Vec<SceneObject> {
        self.documents()
            .iter()
            .map(|d| SceneObject {
                class_id: d.class_id(),
                file_id: d.file_id(),
                type_name: d.type_name().to_owned(),
                val: scene_val(d.class_id(), d.val()),
            })
            .collect()
    }
}
