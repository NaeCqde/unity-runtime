//! A [`Scene`] from the objects of a Unity *text* scene (`.unity`).
//!
//! The objects come from `unity-asset` as `(class id, file id, class name, field tree)`;
//! this module only maps the file ids of the text to the hierarchy links the bundle reader
//! resolves through a [`crate::object::Resolver`], so the node assembly is the same code
//! ([`super::build::assemble`]).

use super::build::{assemble, Raw, Target};
use super::{ComponentRef, Scene};
use crate::classes::game_object::GameObject;
use crate::classes::ids;
use crate::classes::transform::Transform;
use crate::fields::Model;
use anyhow::{Context, Result};
use std::collections::HashMap;
use unity_asset_io::Val;

/// One object of a text scene.
#[derive(Clone, Copy, Debug)]
pub struct TextObject<'a> {
    /// Unity class id.
    pub class_id: i32,
    /// The document's file id (`&<id>`), which is the `path id` inside the scene.
    pub file_id: i64,
    /// The class name Unity writes (`Transform`, `MeshRenderer`, ...).
    pub class_name: &'a str,
    /// The field tree, with what the text form omits already restored.
    pub val: &'a Val,
}

impl Scene {
    /// Build the hierarchy of a text scene from its objects, in file order.
    ///
    /// Hierarchy links of a text scene are local (`{fileID: <id>}`), so every object lives
    /// in file 0 and a `PPtr` to a missing document is a null link.
    pub fn from_objects(objects: &[TextObject<'_>]) -> Result<Scene> {
        Ok(assemble(read_raw(objects)?, |_, ptr| {
            (!ptr.is_null()).then_some(Target {
                file_index: 0,
                path_id: ptr.path_id,
            })
        }))
    }
}

fn read_raw(objects: &[TextObject<'_>]) -> Result<Vec<Raw>> {
    let index: HashMap<i64, &TextObject<'_>> = objects
        .iter()
        .map(|o| (o.file_id, o))
        .collect::<HashMap<_, _>>();
    let mut out = Vec::new();
    for obj in objects
        .iter()
        .filter(|o| o.class_id == ids::TRANSFORM || o.class_id == ids::RECT_TRANSFORM)
    {
        let transform = Transform::from_val(obj.val)
            .with_context(|| format!("transform &{} does not read as a Transform", obj.file_id))?;
        let go = index
            .get(&transform.game_object.path_id)
            .with_context(|| format!("transform &{} has no GameObject", obj.file_id))?;
        let game_object = GameObject::from_val(go.val)
            .with_context(|| format!("object &{} does not read as a GameObject", go.file_id))?;
        let components = game_object
            .components
            .iter()
            .filter_map(|c| index.get(&c.path_id).copied())
            .map(|o| ComponentRef {
                class_id: o.class_id,
                class_name: o.class_name.to_owned(),
                file_index: 0,
                path_id: o.file_id,
            })
            .collect();
        out.push(Raw {
            file_index: 0,
            transform_id: obj.file_id,
            transform,
            game_object_id: go.file_id,
            game_object,
            components,
        });
    }
    Ok(out)
}
