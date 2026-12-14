//! Scene graph and transform invariants on the sample bundles.

mod common;

use unity_asset_model::classes::ids;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;

const B_HISTOGRAM: [(usize, usize); 14] = [
    (0, 2),
    (1, 55),
    (2, 15),
    (3, 13),
    (4, 22),
    (5, 35),
    (6, 49),
    (7, 51),
    (8, 34),
    (9, 30),
    (10, 25),
    (11, 21),
    (12, 7),
    (13, 5),
];

fn reachable(scene: &Scene) -> usize {
    scene
        .roots
        .iter()
        .map(|&r| scene.descendants(r).len())
        .sum()
}

#[test]
fn sample_b_hierarchy() {
    let Some(bundle) = common::open("sample_b.bundle") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).expect("scene");
    assert_eq!(scene.nodes.len(), 364);
    assert_eq!(scene.roots.len(), 2);
    assert!(scene.orphans.is_empty());
    assert_eq!(reachable(&scene), 364, "one connected tree under the roots");
    assert_eq!(scene.depth_histogram(), B_HISTOGRAM.to_vec());
}

#[test]
fn sample_a_hierarchy() {
    let Some(bundle) = common::open("sample_a.bundle") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).expect("scene");
    assert_eq!(scene.nodes.len(), 976);
    assert_eq!(scene.roots.len(), 3);
    assert!(scene.orphans.is_empty());
    assert_eq!(reachable(&scene), 976);
    let total: usize = scene.depth_histogram().iter().map(|(_, n)| n).sum();
    assert_eq!(total, 976);
}

#[test]
fn world_equals_parent_world_times_local() {
    for name in ["sample_a.bundle", "sample_b.bundle"] {
        let Some(bundle) = common::open(name) else {
            return;
        };
        let resolver = Resolver::new(&bundle);
        let scene = Scene::build(&resolver).expect("scene");
        let mut checked = 0;
        for n in scene.nodes.iter().filter(|n| !n.children.is_empty()) {
            for &c in &n.children {
                let child = &scene.nodes[c];
                let want = n.world_matrix.mul(&child.local_matrix);
                assert!(
                    want.max_diff(&child.world_matrix) < 1e-4,
                    "{name}: world mismatch at {}",
                    child.path
                );
                let wp = child.world_matrix.translation();
                assert!(wp.max_diff(&child.world_position) < 1e-4);
                checked += 1;
            }
        }
        assert!(checked > 100, "{name}: only {checked} edges checked");
    }
}

#[test]
fn paths_are_stable_and_resolvable() {
    let Some(bundle) = common::open("sample_b.bundle") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).expect("scene");
    let hips = scene.find_by_path("Armature/Hips").expect("Armature/Hips");
    let node = &scene.nodes[hips];
    assert_eq!(node.name, "Hips");
    assert!(node.path.ends_with("/Armature/Hips"));
    assert_eq!(node.depth, 2);
    assert!(scene.find_by_path("Armature/Hips/Spine").is_some());
    // The animator root's own animation path is empty.
    for &r in &scene.roots {
        assert_eq!(scene.nodes[r].anim_path, "");
    }
}

#[test]
fn components_resolve() {
    let Some(bundle) = common::open("sample_b.bundle") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).expect("scene");
    let (mut skinned, mut plain, mut animators, mut monos) = (0, 0, 0, 0);
    for n in &scene.nodes {
        if let Some(r) = scene.renderer(&resolver, n.index).expect("renderer") {
            if r.is_skinned() {
                skinned += 1;
                assert!(r.mesh.is_some());
            } else {
                plain += 1;
                let f = scene.mesh_filter(&resolver, n.index).expect("filter");
                assert!(f.is_some(), "plain renderer without a MeshFilter");
            }
        }
        animators += usize::from(
            scene
                .animator(&resolver, n.index)
                .expect("animator")
                .is_some(),
        );
        monos += scene
            .mono_behaviours(&resolver, n.index)
            .expect("mono")
            .len();
        assert_eq!(
            scene.components_of(n.index, ids::MONO_BEHAVIOUR).len(),
            scene
                .mono_behaviours(&resolver, n.index)
                .expect("mono")
                .len()
        );
    }
    assert_eq!((skinned, plain, animators), (13, 4, 1));
    assert!(monos > 0);
}
