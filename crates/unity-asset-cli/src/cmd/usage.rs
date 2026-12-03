//! Which scene nodes use which mesh, material and texture (shared by `textures`,
//! `meshes` and `materials`).

use serde_json::{json, Value};
use std::collections::HashMap;
use unity_asset_model::classes::material::Material;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;

/// `(file index, path id)` of an object.
pub type Key = (usize, i64);

/// Reverse index from assets to the nodes whose renderers reach them.
#[derive(Default)]
pub struct Usage {
    /// Mesh → nodes rendering it.
    pub meshes: HashMap<Key, Vec<usize>>,
    /// Material → nodes using it.
    pub materials: HashMap<Key, Vec<usize>>,
    /// Texture → nodes whose materials reference it.
    pub textures: HashMap<Key, Vec<usize>>,
    /// Mesh → the materials (per sub-mesh slot) of the first renderer using it.
    pub mesh_materials: HashMap<Key, Vec<Option<Key>>>,
}

fn push(map: &mut HashMap<Key, Vec<usize>>, key: Key, node: usize) {
    let list = map.entry(key).or_default();
    if !list.contains(&node) {
        list.push(node);
    }
}

impl Usage {
    /// Walk every renderer of the scene.
    pub fn build(resolver: &Resolver<'_>, scene: &Scene) -> anyhow::Result<Usage> {
        let mut u = Usage::default();
        let mut tex_of: HashMap<Key, Vec<Key>> = HashMap::new();
        for n in &scene.nodes {
            let Some(r) = scene.renderer(resolver, n.index)? else {
                continue;
            };
            let mesh_ptr = match r.mesh {
                Some(m) if !m.is_null() => Some(m),
                _ => scene.mesh_filter(resolver, n.index)?.map(|f| f.mesh),
            };
            let mats: Vec<Option<Key>> = r
                .materials
                .iter()
                .map(|p| {
                    resolver
                        .resolve(n.file_index, *p)
                        .ok()
                        .map(|o| (o.file_index, o.path_id()))
                })
                .collect();
            if let Some(mk) = mesh_ptr
                .and_then(|p| resolver.resolve(n.file_index, p).ok())
                .map(|o| (o.file_index, o.path_id()))
            {
                push(&mut u.meshes, mk, n.index);
                u.mesh_materials.entry(mk).or_insert_with(|| mats.clone());
            }
            for key in mats.iter().flatten() {
                push(&mut u.materials, *key, n.index);
                if !tex_of.contains_key(key) {
                    tex_of.insert(*key, material_textures(resolver, *key));
                }
                for t in &tex_of[key] {
                    push(&mut u.textures, *t, n.index);
                }
            }
        }
        Ok(u)
    }
}

/// The texture objects referenced by the material at `key`.
fn material_textures(resolver: &Resolver<'_>, key: Key) -> Vec<Key> {
    let Some(o) = resolver.find(key.0, key.1) else {
        return Vec::new();
    };
    let Ok(m) = o.typed::<Material>() else {
        return Vec::new();
    };
    m.saved
        .tex_envs
        .iter()
        .filter(|(_, e)| !e.texture.is_null())
        .filter_map(|(_, e)| resolver.resolve(key.0, e.texture).ok())
        .map(|o| (o.file_index, o.path_id()))
        .collect()
}

/// The node paths for `nodes` as a JSON array (`null`-safe: empty when unused).
pub fn node_paths(scene: &Scene, nodes: Option<&Vec<usize>>) -> Value {
    json!(nodes
        .map(|v| v
            .iter()
            .map(|&i| scene.nodes[i].path.clone())
            .collect::<Vec<_>>())
        .unwrap_or_default())
}
