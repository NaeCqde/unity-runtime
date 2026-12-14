//! The round-trip gate on real Unity-written fixtures.
//!
//! Every file in `tests/data` was written by Unity 2019.4 / 2022.3 (copied from
//! `/Volumes/D/work/unity-version-diff`, read-only there). `text -> TextAsset -> text` must
//! give back the same bytes.

use std::path::{Path, PathBuf};
use unity_asset::TextAsset;
use unity_asset_io::Val;

/// Every copied fixture, with the number of documents it holds.
const FIXTURES: &[(&str, usize)] = &[
    ("2019/avatar_mask.mask", 1),
    ("2019/clip_state_b.anim", 1),
    ("2019/clip_transform.anim", 1),
    ("2019/controller.controller", 5),
    ("2019/fixture_prefab.prefab", 15),
    ("2019/grid_mesh.asset", 1),
    ("2019/mat_sprites_default.mat", 1),
    ("2019/mat_standard.mat", 1),
    ("2019/render_tex.renderTexture", 1),
    ("2019/tex_asset_nomip.asset", 1),
    ("2022/avatar_mask.mask", 1),
    ("2022/clip_state_b.anim", 1),
    ("2022/controller.controller", 5),
    ("2022/fixture_prefab.prefab", 15),
    ("2022/mat_sprites_default.mat", 1),
    ("2022/mat_standard.mat", 1),
    ("2022/render_tex.renderTexture", 1),
    ("2022/scene_prefab_instance.unity", 18),
    ("2022/tex_asset_nomip.asset", 1),
];

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(rel)
}

#[test]
fn every_fixture_round_trips_byte_identically() {
    let dir = std::env::temp_dir().join("unity-asset-round-trip");
    std::fs::create_dir_all(&dir).unwrap();
    for (rel, documents) in FIXTURES {
        let path = data(rel);
        let source = std::fs::read(&path).unwrap();
        let asset = TextAsset::read(&path).unwrap();
        assert_eq!(asset.documents().len(), *documents, "{rel}: document count");
        assert!(
            asset.fidelity().byte_identical,
            "{rel}: round trip differs: {:?}",
            asset.fidelity().differences
        );
        assert_eq!(asset.to_text().as_bytes(), source, "{rel}: written text");
        let out = dir.join(rel.replace('/', "_"));
        asset.write(&out).unwrap();
        let written = std::fs::read(&out).unwrap();
        std::fs::remove_file(&out).unwrap();
        assert_eq!(written, source, "{rel}: file bytes");
    }
}

#[test]
fn importer_meta_is_kept_verbatim() {
    let path = data("2019/mat_standard.mat.meta");
    let source = std::fs::read_to_string(&path).unwrap();
    let asset = TextAsset::read(&path).unwrap();
    assert!(asset.is_plain());
    assert!(asset.documents().is_empty());
    assert_eq!(asset.plain_text(), Some(source.as_str()));
    assert_eq!(asset.to_text(), source);
    assert!(asset.fidelity().byte_identical);
}

#[test]
fn empty_text_is_a_plain_asset() {
    let asset = TextAsset::from_text("").unwrap();
    assert!(asset.is_plain());
    assert_eq!(asset.to_text(), "");
    assert!(asset.fidelity().byte_identical);
}

#[test]
fn document_identity_and_class_names() {
    let prefab = TextAsset::read(&data("2019/fixture_prefab.prefab")).unwrap();
    let names: Vec<&str> = prefab.documents().iter().map(|d| d.type_name()).collect();
    assert_eq!(names.first(), Some(&"GameObject"));
    assert!(names.contains(&"Transform"));
    assert!(names.contains(&"MeshRenderer"));
    assert!(names.contains(&"SkinnedMeshRenderer"));
    let root = prefab.documents()[0].file_id();
    assert_eq!(
        prefab.find(1, root).map(|d| d.type_name()),
        Some("GameObject")
    );
    assert_eq!(prefab.of_class(4).count(), 6);
    assert!(prefab.documents().iter().all(|d| !d.stripped()));
}

#[test]
fn material_fields_are_typed() {
    let mat = TextAsset::read(&data("2022/mat_standard.mat")).unwrap();
    let doc = &mat.documents()[0];
    assert_eq!(doc.class_id(), 21);
    assert_eq!(
        doc.val().get("m_Name").and_then(Val::as_str),
        Some("mat_standard")
    );
    let shader = doc.val().get("m_Shader").unwrap();
    // A reference that names a GUID stays a struct (the bridge only turns `{fileID}` into a
    // bundle `PPtr`); the same reference in a bundle would be `{m_FileID, m_PathID}`.
    assert_eq!(shader.get("fileID").and_then(Val::as_i64), Some(46));
    assert_eq!(
        shader.get("guid").and_then(Val::as_str),
        Some("0000000000000000f000000000000000")
    );
    assert_eq!(
        doc.val().get("m_CustomRenderQueue").and_then(Val::as_i64),
        Some(-1)
    );
    let floats = doc
        .val()
        .dig(&["m_SavedProperties", "m_Floats"])
        .and_then(Val::as_arr)
        .unwrap();
    assert_eq!(floats.len(), 16);
    assert_eq!(floats[1].get("_Cutoff").and_then(Val::as_f32), Some(0.5));
    // The spelling is kept: the inline `{fileID: 46, guid: …, type: 0}` stays one line.
    assert!(mat.losses().is_empty());
}

#[test]
fn mesh_byte_blobs_survive() {
    let mesh = TextAsset::read(&data("2019/grid_mesh.asset")).unwrap();
    let doc = &mesh.documents()[0];
    assert_eq!(doc.class_id(), 43);
    let data_size = doc
        .val()
        .dig(&["m_VertexData", "m_DataSize"])
        .and_then(Val::as_bytes)
        .unwrap();
    assert!(!data_size.is_empty());
    assert!(mesh.losses().is_empty());
}

#[test]
fn animation_clip_and_controller_objects() {
    let anim = TextAsset::read(&data("2019/clip_transform.anim")).unwrap();
    assert_eq!(anim.documents()[0].class_id(), 74);
    assert_eq!(anim.documents()[0].type_name(), "AnimationClip");
    let controller = TextAsset::read(&data("2022/controller.controller")).unwrap();
    let classes: Vec<i32> = controller
        .documents()
        .iter()
        .map(|d| d.class_id())
        .collect();
    assert_eq!(classes, vec![1107, 1101, 91, 1102, 1102]);
    let mask = TextAsset::read(&data("2022/avatar_mask.mask")).unwrap();
    assert_eq!(mask.documents()[0].type_name(), "AvatarMask");
}

/// The field tree now re-spells the text it came from, so Unity's own spelling survives in
/// both directions: nothing Unity wrote is dropped on the way out.
#[test]
fn nothing_unity_wrote_is_lost() {
    for (rel, _) in FIXTURES {
        if *rel == "2022/scene_prefab_instance.unity" {
            continue; // The one writer that left long flow items unwrapped: below.
        }
        let asset = TextAsset::read(&data(rel)).unwrap();
        let losses = asset.losses();
        assert!(losses.is_empty(), "{rel}: {losses:#?}");
    }
}

/// A value edited into something the text cannot spell the same way is reported, never silent.
#[test]
fn a_changed_value_that_cannot_be_spelled_is_reported() {
    // `m_Shader` is one flow map in the text; a scalar where it stood cannot be that spelling.
    let mut mat = TextAsset::read(&data("2022/mat_standard.mat")).unwrap();
    let mut val = mat.documents()[0].val().clone();
    if let Val::Obj(fields) = &mut val {
        for (name, value) in fields.iter_mut() {
            if name == "m_Shader" {
                *value = Val::Int(46);
            }
        }
    }
    mat.documents_mut()[0].set_val(val);
    let losses = mat.losses();
    assert_eq!(losses.len(), 1);
    assert_eq!(losses[0].class_id, 21);
    assert!(losses[0]
        .differences
        .iter()
        .any(|d| d.unity.contains("m_Shader: {fileID: 46,") && d.ours.trim() == "m_Shader: 46"));
}

#[test]
fn edited_document_writes_its_field_tree() {
    let mut asset = TextAsset::read(&data("2019/mat_standard.mat")).unwrap();
    let mut val = asset.documents()[0].val().clone();
    if let Val::Obj(fields) = &mut val {
        for (name, value) in fields.iter_mut() {
            if name == "m_Name" {
                *value = Val::Str("renamed".to_owned());
            }
        }
    }
    asset.documents_mut()[0].set_val(val);
    let text = asset.to_text();
    assert!(text.contains("m_Name: renamed"));
    let back = TextAsset::from_text(&text).unwrap();
    assert_eq!(
        back.documents()[0]
            .val()
            .get("m_Name")
            .and_then(Val::as_str),
        Some("renamed")
    );
    assert!(back.fidelity().byte_identical);
}

/// A scene Unity 2022.3.22 wrote in batch mode, holding a prefab instance: the emitter wraps
/// one flow collection differently here (see the test below), and the file must still
/// round-trip byte for byte.
#[test]
fn scene_with_prefab_instance_round_trips() {
    let path = data("2022/scene_prefab_instance.unity");
    let text = std::fs::read_to_string(&path).unwrap();
    let scene = TextAsset::read(&path).unwrap();
    assert_eq!(scene.documents().len(), 18);
    assert!(scene.fidelity().byte_identical);
    assert_eq!(scene.to_text(), text);
    // The prefab instance and the objects it names are all there.
    let instance = scene.find(1001, 489967614).unwrap();
    assert!(instance.type_name() == "PrefabInstance");
    assert_eq!(scene.of_class(1).count(), 4);
}

/// The emitter spells everything the way Unity did — except where one Unity writer folded a
/// long flow collection onto one line (the batch-mode scene save) while the other wraps at
/// column 80 (real 2022 exports). That is the only spelling left it cannot infer.
#[test]
fn emitter_reproduces_unity_spelling() {
    for (rel, _) in FIXTURES {
        let asset = TextAsset::read(&data(rel)).unwrap();
        let report = asset.emitter_fidelity();
        if report.byte_identical {
            continue;
        }
        // The one spelling the emitter cannot infer: a writer that left a wide flow item on
        // one line (the batch-mode scene save) where libyaml breaks at column 80.
        assert_eq!(*rel, "2022/scene_prefab_instance.unity");
        let first = &report.differences[0];
        assert_eq!(
            first.ours.trim_end(),
            "    - target: {fileID: 4234847982868753141, guid: e42aa7037a5f71b44ab10e269f03cc73,"
        );
        assert_eq!(
            first.unity.trim_end(),
            "    - target: {fileID: 4234847982868753141, guid: e42aa7037a5f71b44ab10e269f03cc73, type: 3}"
        );
    }
}
