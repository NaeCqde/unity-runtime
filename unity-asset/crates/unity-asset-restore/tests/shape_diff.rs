#![cfg(feature = "export")]

//! Key-skeleton comparison of exported documents against Unity 2022.3.22f1's own output
//! (`tests/fixtures/refmesh.asset`, `refprefab.prefab`): same keys, same order, same nesting.
//! Values are not compared. Sequences are compared through their first element (an empty
//! one matches anything), flow mappings (`{fileID: ...}`) and scalars are leaves.

use std::fs;
use unity_asset_io::Bundle;
use unity_asset_restore::{export, Options};
use unity_asset_yaml::{Node, UnityDocument};

const SAMPLE_B: &str = "/tmp/sm4task/sample_b.bundle";

fn fixture(name: &str) -> Vec<UnityDocument> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    unity_asset_yaml::parse(&fs::read_to_string(path).expect("fixture")).expect("parse fixture")
}

/// Every document of the exported package whose class id is `class_id`.
fn exported(class_id: i32) -> Option<Vec<UnityDocument>> {
    let Ok(bundle) = Bundle::open(SAMPLE_B) else {
        eprintln!("skipping: {SAMPLE_B} is missing");
        return None;
    };
    let out = export(&bundle, "sample_b", &Options::default()).expect("export");
    let mut docs = Vec::new();
    for (_, e) in out.package.entries() {
        let Some(bytes) = &e.asset_bytes else {
            continue;
        };
        if !e.pathname.ends_with(".asset") && !e.pathname.ends_with(".prefab") {
            continue;
        }
        let text = String::from_utf8_lossy(bytes);
        docs.extend(
            unity_asset_yaml::parse(&text)
                .expect("parse export")
                .into_iter()
                .filter(|d| d.class_id == class_id),
        );
    }
    Some(docs)
}

/// The first difference between two skeletons, as a path.
fn diff(a: &Node, b: &Node, path: &str) -> Option<String> {
    match (a, b) {
        (Node::Map(x), Node::Map(y)) => {
            let kx: Vec<&str> = x.iter().map(|(k, _)| k.as_str()).collect();
            let ky: Vec<&str> = y.iter().map(|(k, _)| k.as_str()).collect();
            if kx != ky {
                return Some(format!("{path}: keys {kx:?} != {ky:?}"));
            }
            x.iter()
                .zip(y)
                .find_map(|((k, p), (_, q))| diff(p, q, &format!("{path}.{k}")))
        }
        (Node::Seq(x), Node::Seq(y)) => match (x.first(), y.first()) {
            (Some(p), Some(q)) => diff(p, q, &format!("{path}[]")),
            _ => None,
        },
        (Node::Map(_), _) | (_, Node::Map(_)) => Some(format!("{path}: map vs non-map")),
        _ => None,
    }
}

#[test]
fn exported_mesh_has_the_key_skeleton_of_unity_2022() {
    let Some(docs) = exported(43) else {
        eprintln!("skipped: {SAMPLE_B} is missing");
        return;
    };
    assert!(!docs.is_empty());
    let reference = &fixture("refmesh.asset")[0];
    for d in &docs {
        let found = diff(&reference.body, &d.body, "Mesh");
        assert_eq!(found, None, "mesh {:?}", d.body.get("m_Name"));
    }
}

#[test]
fn exported_skinned_mesh_renderer_has_the_key_skeleton_of_unity_2022() {
    let Some(docs) = exported(137) else {
        eprintln!("skipped: {SAMPLE_B} is missing");
        return;
    };
    assert!(!docs.is_empty());
    let all = fixture("refprefab.prefab");
    let reference = all.iter().find(|d| d.class_id == 137).expect("SMR");
    for d in &docs {
        assert_eq!(diff(&reference.body, &d.body, "SkinnedMeshRenderer"), None);
    }
}

#[test]
fn exported_animator_transform_and_game_object_match_unity_2022() {
    let all = fixture("refprefab.prefab");
    for class_id in [1, 4, 95] {
        let Some(docs) = exported(class_id) else {
            eprintln!("skipped: {SAMPLE_B} is missing");
            return;
        };
        let reference = all.iter().find(|d| d.class_id == class_id).expect("ref");
        for d in &docs {
            assert_eq!(diff(&reference.body, &d.body, &d.r#type), None);
        }
    }
}

#[test]
fn mesh_vertex_data_is_a_size_and_a_payload_of_twice_the_size() {
    let Some(docs) = exported(43) else {
        eprintln!("skipped: {SAMPLE_B} is missing");
        return;
    };
    for d in &docs {
        let vd = d.body.get("m_VertexData").expect("m_VertexData");
        let size = vd
            .get("m_DataSize")
            .and_then(Node::as_i64)
            .expect("size is an integer");
        let keys: Vec<&str> = vd
            .as_map()
            .expect("map")
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        let at = keys.iter().position(|k| *k == "m_DataSize").expect("key");
        if size == 0 {
            assert_ne!(keys.get(at + 1), Some(&"_typelessdata"));
            continue;
        }
        assert_eq!(
            keys.get(at + 1),
            Some(&"_typelessdata"),
            "payload follows the size"
        );
        let hex = vd
            .get("_typelessdata")
            .and_then(Node::scalar_text)
            .expect("payload");
        assert_eq!(hex.len() as i64, 2 * size);
    }
}
