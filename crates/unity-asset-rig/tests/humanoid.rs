//! Humanoid binding on the sample bundle: every slot of the avatar maps to a rig node.

#[path = "common.rs"]
mod common;

use unity_asset_model::classes::avatar::Avatar;
use unity_asset_model::classes::ids;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;
use unity_asset_rig::resolve_humanoid;

#[test]
fn avatar_resolves_53_humanoid_bones() {
    let Some(bundle) = common::open("sample_b.bundle") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).expect("scene");
    let avatar_obj = resolver.of_class(ids::AVATAR);
    assert_eq!(avatar_obj.len(), 1);
    let avatar: Avatar = avatar_obj[0].typed().expect("avatar");
    let animator = scene
        .nodes
        .iter()
        .find_map(|n| {
            scene
                .animator(&resolver, n.index)
                .expect("animator")
                .map(|a| (n.index, a))
        })
        .expect("an animator");
    assert_eq!(animator.1.avatar.path_id, avatar_obj[0].path_id());
    let bound = resolve_humanoid(&avatar, &scene, Some(animator.0));
    assert_eq!(bound.len(), 53);
    let unresolved: Vec<_> = bound.iter().filter(|b| b.node.is_none()).collect();
    assert!(unresolved.is_empty(), "unresolved: {unresolved:?}");
    let hips = bound.iter().find(|b| b.human_name == "Hips").expect("Hips");
    assert_eq!(scene.nodes[hips.node.expect("node")].name, "Hips");
}
