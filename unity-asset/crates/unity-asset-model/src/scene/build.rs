//! Construction of a [`Scene`] from a bundle; the assembly itself is shared with the text
//! scene reader in [`super::text`].

use super::{ComponentRef, Node, Scene};
use crate::classes::game_object::GameObject;
use crate::classes::ids;
use crate::classes::transform::Transform;
use crate::object::Resolver;
use crate::types::PPtr;
use anyhow::{Context, Result};
use std::collections::HashMap;

pub(super) struct Raw {
    pub(super) file_index: usize,
    pub(super) transform_id: i64,
    pub(super) transform: Transform,
    pub(super) game_object_id: i64,
    pub(super) game_object: GameObject,
    pub(super) components: Vec<ComponentRef>,
}

/// Where a `PPtr` points: a transform's `(file, path id)` key in the scene.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    pub(super) file_index: usize,
    pub(super) path_id: i64,
}

impl Scene {
    /// Read every `Transform`/`RectTransform` with its `GameObject` and link them up.
    pub fn build(resolver: &Resolver<'_>) -> Result<Scene> {
        let raws = read_raw(resolver)?;
        Ok(assemble(raws, |r, ptr| {
            resolver.resolve(r.file_index, ptr).ok().map(|o| Target {
                file_index: o.file_index,
                path_id: o.path_id(),
            })
        }))
    }
}

/// Turn the transforms of one file into a [`Scene`], resolving hierarchy links with
/// `target_of` (`None` for a missing or null link, which makes the node a root).
pub(super) fn assemble(raws: Vec<Raw>, target_of: impl Fn(&Raw, PPtr) -> Option<Target>) -> Scene {
    let mut scene = Scene::default();
    for (i, r) in raws.iter().enumerate() {
        scene.by_transform.insert((r.file_index, r.transform_id), i);
        scene
            .by_game_object
            .insert((r.file_index, r.game_object_id), i);
    }
    let mut node_of = |t: Target| scene.by_transform.get(&(t.file_index, t.path_id)).copied();
    let mut parents = vec![None; raws.len()];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); raws.len()];
    for (i, r) in raws.iter().enumerate() {
        parents[i] = target_of(r, r.transform.father).and_then(&mut node_of);
        for c in &r.transform.children {
            if let Some(ci) = target_of(r, *c).and_then(&mut node_of) {
                children[i].push(ci);
            }
        }
    }
    scene.nodes = raws
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let t = &r.transform;
            let local = t.local_matrix();
            Node {
                index: i,
                file_index: r.file_index,
                game_object_id: r.game_object_id,
                transform_id: r.transform_id,
                name: r.game_object.name.clone(),
                is_active: r.game_object.is_active,
                layer: r.game_object.layer,
                tag: r.game_object.tag,
                parent: parents[i],
                children: std::mem::take(&mut children[i]),
                depth: 0,
                local_position: t.local_position,
                local_rotation: t.local_rotation,
                local_scale: t.local_scale,
                local_matrix: local,
                world_matrix: local,
                world_position: local.translation(),
                path: r.game_object.name.clone(),
                anim_path: String::new(),
                components: r.components,
            }
        })
        .collect();
    scene.roots = scene
        .nodes
        .iter()
        .filter(|n| n.parent.is_none())
        .map(|n| n.index)
        .collect();
    scene.propagate();
    scene
}

impl Scene {
    /// Walk down from the roots filling depth, world matrices and paths.
    fn propagate(&mut self) {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let kids = self.nodes[i].children.clone();
            for &c in kids.iter().rev() {
                if seen[c] {
                    continue;
                }
                let (world, depth, path, anim) = {
                    let p = &self.nodes[i];
                    let child = &self.nodes[c];
                    let anim = if p.anim_path.is_empty() {
                        child.name.clone()
                    } else {
                        format!("{}/{}", p.anim_path, child.name)
                    };
                    (
                        p.world_matrix.mul(&child.local_matrix),
                        p.depth + 1,
                        format!("{}/{}", p.path, child.name),
                        anim,
                    )
                };
                let n = &mut self.nodes[c];
                n.world_position = world.translation();
                n.world_matrix = world;
                n.depth = depth;
                n.path = path;
                n.anim_path = anim;
                n.parent = Some(i);
                stack.push(c);
            }
        }
        self.orphans = (0..self.nodes.len()).filter(|&i| !seen[i]).collect();
    }
}

fn read_raw(resolver: &Resolver<'_>) -> Result<Vec<Raw>> {
    let mut out = Vec::new();
    let mut transforms = resolver.of_class(ids::TRANSFORM);
    transforms.extend(resolver.of_class(ids::RECT_TRANSFORM));
    transforms.sort_by_key(|o| (o.file_index, o.entry.byte_start));
    let mut go_cache: HashMap<(usize, i64), GameObject> = HashMap::new();
    for obj in transforms {
        let transform: Transform = obj.typed()?;
        let go_obj = resolver
            .resolve(obj.file_index, transform.game_object)
            .with_context(|| format!("transform {} has no GameObject", obj.path_id()))?;
        let key = (go_obj.file_index, go_obj.path_id());
        let game_object = match go_cache.get(&key) {
            Some(g) => g.clone(),
            None => go_obj.typed::<GameObject>()?,
        };
        let components = game_object
            .components
            .iter()
            .filter_map(|c| resolver.resolve(go_obj.file_index, *c).ok())
            .map(|o| ComponentRef {
                class_id: o.class_id(),
                class_name: o.class_name(),
                file_index: o.file_index,
                path_id: o.path_id(),
            })
            .collect();
        go_cache.insert(key, game_object.clone());
        out.push(Raw {
            file_index: obj.file_index,
            transform_id: obj.path_id(),
            transform,
            game_object_id: go_obj.path_id(),
            game_object,
            components,
        });
    }
    Ok(out)
}
