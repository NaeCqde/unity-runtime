//! The rule table: one file per measured class, keyed by class id. A rule is written once
//! (2019 → 2022) and applied in either direction, see [`crate::rule`].

mod animation_clip;
mod material;
mod mesh;
mod render_texture;
mod renderer;
mod shader;
mod sprite;
mod texture2d;
mod transform;
pub mod unity6;
mod yaml_only;

use crate::rule::{ClassRules, Op, Rule, YamlOnly};
pub use shader::{Unconvertible, IDENTICAL, UNCONVERTIBLE};

/// Every class the table converts, ordered by class id.
pub const ALL: &[ClassRules] = &[
    transform::TRANSFORM,
    material::MATERIAL,
    mesh_renderer(),
    texture2d::TEXTURE2D,
    mesh::MESH,
    animation_clip::ANIMATION_CLIP,
    render_texture::RENDER_TEXTURE,
    skinned(),
    sprite::SPRITE,
];

const fn mesh_renderer() -> ClassRules {
    renderer::MESH_RENDERER
}

const fn skinned() -> ClassRules {
    renderer::SKINNED_MESH_RENDERER
}

/// The name of `class_id` for reports: the table's name, else Unity's class name.
pub fn name_or(class_id: i32) -> &'static str {
    for_class(class_id)
        .map(|c| c.name)
        .or_else(|| unconvertible(class_id).map(|u| u.name))
        .or_else(|| unity_asset_io::class_ids::class_name(class_id))
        .unwrap_or("(unmeasured)")
}

/// The rules of `class_id`, if the table converts it.
pub fn for_class(class_id: i32) -> Option<&'static ClassRules> {
    ALL.iter().find(|c| c.class_id == class_id)
}

/// Class ids with rules (and embedded type-tree snapshots).
pub fn converted_classes() -> Vec<i32> {
    ALL.iter().map(|c| c.class_id).collect()
}

/// Every class whose type tree was measured in both versions (converted, unconvertible and
/// identical): the classes [`crate::trees`] carries snapshots for.
pub fn measured_classes() -> Vec<i32> {
    let mut ids = converted_classes();
    ids.extend(UNCONVERTIBLE.iter().map(|u| u.class_id));
    ids.extend(IDENTICAL.iter().map(|(id, _)| *id));
    ids.sort_unstable();
    ids
}

/// The unconvertible-class entry for `class_id`.
pub fn unconvertible(class_id: i32) -> Option<&'static Unconvertible> {
    UNCONVERTIBLE.iter().find(|u| u.class_id == class_id)
}

/// Whether the table knows `class_id` at all (converted, unconvertible or identical).
pub fn is_measured(class_id: i32) -> bool {
    for_class(class_id).is_some()
        || unconvertible(class_id).is_some()
        || IDENTICAL.iter().any(|(id, _)| *id == class_id)
}

/// YAML-only differences, for the report and README.
pub fn yaml_only() -> &'static [YamlOnly] {
    yaml_only::YAML_ONLY
}

/// Every rule of the table with its class, in table order.
pub fn all_rules() -> impl Iterator<Item = (&'static ClassRules, &'static Rule)> {
    ALL.iter().flat_map(|c| c.rules.iter().map(move |r| (c, r)))
}

/// The leaf name of a rule path (`a/b/c` → `c`; the root path `""` → `""`).
pub fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `op` changes values (as opposed to only the node version).
pub fn is_value_op(op: &Op) -> bool {
    !matches!(op, Op::NodeVersion { .. })
}
