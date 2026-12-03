//! Humanoid and skeleton binding for an [`Avatar`]: bone names and `m_TOS` paths resolved to
//! [`Scene`] nodes.
//!
//! The class itself ([`unity_asset_model::classes::avatar::Avatar`]) and the scene graph
//! ([`unity_asset_model::scene::Scene`]) live in `unity-asset-model`; this crate only knows how VRChat and
//! Unity rigs name their bones and which node carries which humanoid slot.

use std::collections::HashMap;
use unity_asset_model::classes::avatar::Avatar;
use unity_asset_model::scene::Scene;

/// One humanoid slot resolved to a rig node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanoidBinding {
    /// The humanoid slot (`LeftUpperLeg`, ...).
    pub human_name: String,
    /// The rig GameObject name from `m_HumanDescription.m_Human`.
    pub bone_name: String,
    /// The resolved node, when a node of that name exists.
    pub node: Option<usize>,
}

/// One skeleton path of `m_TOS` resolved to a rig node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkeletonBinding {
    /// CRC-32 of the path.
    pub hash: u32,
    /// The node path relative to the animator root.
    pub path: String,
    /// The resolved node, when the scene has a node at that path.
    pub node: Option<usize>,
}

fn candidates(scene: &Scene, root: Option<usize>) -> Vec<usize> {
    match root {
        Some(r) => scene.descendants(r),
        None => (0..scene.nodes.len()).collect(),
    }
}

/// Map every `m_HumanDescription.m_Human` entry to the rig node with that bone name.
///
/// When several nodes share the name, the one whose parent has the name recorded as
/// `m_ParentName` in `m_HumanDescription.m_Skeleton` wins, otherwise the first (in
/// table order). `root` restricts the search to one subtree.
pub fn resolve_humanoid(
    avatar: &Avatar,
    scene: &Scene,
    root: Option<usize>,
) -> Vec<HumanoidBinding> {
    let pool = candidates(scene, root);
    let desc = &avatar.human_description;
    desc.human
        .iter()
        .map(|h| {
            let named: Vec<usize> = pool
                .iter()
                .copied()
                .filter(|&i| scene.nodes[i].name == h.bone_name)
                .collect();
            let parent_name = desc
                .skeleton
                .iter()
                .find(|s| s.name == h.bone_name)
                .map(|s| s.parent_name.as_str());
            let node = parent_name
                .and_then(|pn| {
                    named.iter().copied().find(|&i| {
                        scene.nodes[i]
                            .parent
                            .is_some_and(|p| scene.nodes[p].name == pn)
                    })
                })
                .or_else(|| named.first().copied());
            HumanoidBinding {
                human_name: h.human_name.clone(),
                bone_name: h.bone_name.clone(),
                node,
            }
        })
        .collect()
}

/// Map every `m_TOS` path of the avatar to the scene node at that animation path.
pub fn resolve_skeleton(
    avatar: &Avatar,
    scene: &Scene,
    root: Option<usize>,
) -> Vec<SkeletonBinding> {
    let mut by_path: HashMap<&str, usize> = HashMap::new();
    for i in candidates(scene, root) {
        by_path
            .entry(scene.nodes[i].anim_path.as_str())
            .or_insert(i);
    }
    avatar
        .tos
        .iter()
        .map(|(hash, path)| SkeletonBinding {
            hash: *hash,
            path: path.clone(),
            node: by_path.get(path.as_str()).copied(),
        })
        .collect()
}
