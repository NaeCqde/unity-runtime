//! The GameObject/Transform hierarchy of a bundle or a text scene: parent/child links,
//! local and world matrices, depth, stable paths and component lookup.
//!
//! Build it with [`Scene::build`] (bundle) or [`Scene::from_objects`] (text scene); resolve
//! typed components of a node with [`Scene::component`] and friends.

mod build;
mod components;
mod text;

pub use text::TextObject;

use crate::math::{Mat4, Quat, Vec3};
use std::collections::HashMap;

/// A component attached to a node (class id and location; parse it with
/// [`Scene::component`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentRef {
    /// Unity class id.
    pub class_id: i32,
    /// Class name (`MeshRenderer`, `MonoBehaviour`, ...).
    pub class_name: String,
    /// Index of the owning SerializedFile in the bundle.
    pub file_index: usize,
    /// Path id of the component object.
    pub path_id: i64,
}

/// One node: a `GameObject` together with its `Transform`.
#[derive(Clone, Debug)]
pub struct Node {
    /// Index into [`Scene::nodes`].
    pub index: usize,
    /// Index of the owning SerializedFile in the bundle.
    pub file_index: usize,
    /// Path id of the `GameObject`.
    pub game_object_id: i64,
    /// Path id of the `Transform` (or `RectTransform`).
    pub transform_id: i64,
    /// `m_Name`.
    pub name: String,
    /// `m_IsActive`.
    pub is_active: bool,
    /// `m_Layer`.
    pub layer: u32,
    /// `m_Tag`.
    pub tag: u32,
    /// Parent node, `None` for roots.
    pub parent: Option<usize>,
    /// Children in `m_Children` order.
    pub children: Vec<usize>,
    /// Distance from the root (roots are 0).
    pub depth: usize,
    /// `m_LocalPosition`.
    pub local_position: Vec3,
    /// `m_LocalRotation`.
    pub local_rotation: Quat,
    /// `m_LocalScale`.
    pub local_scale: Vec3,
    /// Local `T * R * S` matrix.
    pub local_matrix: Mat4,
    /// Local-to-world matrix (`world(parent) × local`).
    pub world_matrix: Mat4,
    /// World position (translation of the world matrix).
    pub world_position: Vec3,
    /// Path from the root's name, e.g. `Avatar/Armature/Hips/Spine`.
    pub path: String,
    /// Unity animation path: relative to the root, which itself is `""`
    /// (e.g. `Armature/Hips/Spine`). Its CRC-32 is what animation bindings store.
    pub anim_path: String,
    /// Attached components in `m_Component` order.
    pub components: Vec<ComponentRef>,
}

/// The whole hierarchy.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// All nodes, in table order of their transforms.
    pub nodes: Vec<Node>,
    /// Root nodes, in table order.
    pub roots: Vec<usize>,
    /// Nodes not reachable from a root (broken links); empty for healthy bundles.
    pub orphans: Vec<usize>,
    by_game_object: HashMap<(usize, i64), usize>,
    by_transform: HashMap<(usize, i64), usize>,
}

impl Scene {
    /// The node of the `GameObject` `path_id` in file `file_index`.
    pub fn by_game_object(&self, file_index: usize, path_id: i64) -> Option<usize> {
        self.by_game_object.get(&(file_index, path_id)).copied()
    }

    /// The node of the `Transform` `path_id` in file `file_index`.
    pub fn by_transform(&self, file_index: usize, path_id: i64) -> Option<usize> {
        self.by_transform.get(&(file_index, path_id)).copied()
    }

    /// Every node named `name`.
    pub fn find_by_name(&self, name: &str) -> Vec<usize> {
        self.nodes
            .iter()
            .filter(|n| n.name == name)
            .map(|n| n.index)
            .collect()
    }

    /// The first node whose [`Node::path`] or [`Node::anim_path`] equals `path`.
    pub fn find_by_path(&self, path: &str) -> Option<usize> {
        self.nodes
            .iter()
            .find(|n| n.path == path || (!n.anim_path.is_empty() && n.anim_path == path))
            .map(|n| n.index)
    }

    /// `(depth, node count)` pairs in ascending depth order.
    pub fn depth_histogram(&self) -> Vec<(usize, usize)> {
        let mut counts: std::collections::BTreeMap<usize, usize> = Default::default();
        for n in &self.nodes {
            *counts.entry(n.depth).or_default() += 1;
        }
        counts.into_iter().collect()
    }

    /// `crc32(anim_path) → anim_path` for every non-root node: resolves the `path` hashes
    /// of animation bindings.
    pub fn path_hashes(&self) -> HashMap<u32, String> {
        self.nodes
            .iter()
            .filter(|n| !n.anim_path.is_empty())
            .map(|n| (crate::hash::crc32(&n.anim_path), n.anim_path.clone()))
            .collect()
    }

    /// Nodes of the subtree under `root` (including it), parents before children.
    pub fn descendants(&self, root: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.nodes[i].children.iter().rev());
        }
        out
    }
}
