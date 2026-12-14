//! Editing one field of one document of a Unity-written file.
//!
//! `split()` keeps each document's original chunk, so re-emitting a file after editing one
//! document has to give back every other document byte for byte, and the edited one has to
//! differ in exactly the line that was set.

use std::path::{Path, PathBuf};
use unity_asset::{node_get, node_set, FieldPath, TextAsset};
use unity_asset_yaml::Node;

/// The first GameObject of `2022/fixture_prefab.prefab`.
const GAME_OBJECT: i64 = 564584836897337511;
/// The SkinnedMeshRenderer of `2022/fixture_prefab.prefab`.
const RENDERER: i64 = 8962456486344264816;
/// A Transform of `2022/scene_prefab_instance.unity`.
const TRANSFORM: i64 = 514706037;
/// The GUID written into `m_Materials[0]` by the reference edits.
const GUID: &str = "11111111111111111111111111111111";

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(rel)
}

/// `text` cut into the chunks `split()` works with: one per `--- !u!` marker.
fn chunks(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if out.is_empty() || line.starts_with("--- ") {
            out.push(String::new());
        }
        if let Some(last) = out.last_mut() {
            last.push_str(line);
            last.push('\n');
        }
    }
    out
}

/// The chunks that differ, asserting the two files split the same way.
fn changed_chunks(before: &str, after: &str) -> Vec<usize> {
    let (old, new) = (chunks(before), chunks(after));
    assert_eq!(
        old.len(),
        new.len(),
        "the same documents, in the same order"
    );
    let changed: Vec<usize> = old
        .iter()
        .zip(&new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect();
    for (i, (a, b)) in old.iter().zip(&new).enumerate() {
        if !changed.contains(&i) {
            assert_eq!(a, b, "chunk {i} changed but was not reported");
        }
    }
    changed
}

/// The line indices that differ in one chunk, asserting its line count is unchanged.
fn changed_lines(before: &str, after: &str) -> Vec<usize> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    assert_eq!(a.len(), b.len(), "the chunk keeps its line count");
    a.iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .map(|(i, _)| i)
        .collect()
}

/// The document holding `file_id`, in file order.
fn position_of(asset: &TextAsset, file_id: i64) -> usize {
    asset
        .documents()
        .iter()
        .position(|d| d.file_id() == file_id)
        .expect("the document is in the file")
}

#[test]
fn setting_one_name_changes_only_that_line() {
    let path = data("2022/fixture_prefab.prefab");
    let before = std::fs::read_to_string(&path).expect("read fixture");
    let mut asset = TextAsset::from_text(&before).expect("parse fixture");
    let at = position_of(&asset, GAME_OBJECT);
    assert_eq!(asset.documents()[at].type_name(), "GameObject");
    let field = FieldPath::parse("m_Name").expect("a field path");
    let mut doc = asset.documents()[at].to_document();
    let current = node_get(&doc.body, &field).expect("m_Name in the text");
    assert_eq!(
        unity_asset_yaml::node_to_string(current, 0).trim(),
        "empty_a"
    );
    assert!(node_set(&mut doc.body, &field, Node::str("edited")));
    asset.documents_mut()[at].set_document(doc);
    let after = asset.to_text();

    let changed = changed_chunks(&before, &after);
    assert_eq!(changed, [1], "only the first GameObject's chunk may change");
    assert!(chunks(&after)[1].starts_with("--- !u!1 &564584836897337511\n"));
    let (old, new) = (chunks(&before), chunks(&after));
    let lines = changed_lines(&old[1], &new[1]);
    assert_eq!(lines.len(), 1, "one line changed, not {lines:?}");
    assert_eq!(new[1].lines().nth(lines[0]), Some("  m_Name: edited"));
    // The value is what a reader sees, and the original file is untouched on disk.
    assert_eq!(
        asset.documents()[at].val().get("m_Name"),
        Some(&unity_asset_io::Val::Str("edited".to_owned()))
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
}

#[test]
fn a_reference_edit_changes_one_line() {
    // `m_Materials` is a block sequence of flow-spelled references; writing one of them back
    // must not re-spell the sequence, the other references, or any vector in the document.
    let path = data("2022/fixture_prefab.prefab");
    let before = std::fs::read_to_string(&path).expect("read fixture");
    let mut asset = TextAsset::from_text(&before).expect("parse fixture");
    let at = position_of(&asset, RENDERER);
    let field = FieldPath::parse("m_Materials[0]").expect("a field path");
    let mut doc = asset.documents()[at].to_document();
    assert!(node_set(
        &mut doc.body,
        &field,
        Node::asset_ref(2100000, GUID, 2)
    ));
    asset.documents_mut()[at].set_document(doc);
    let after = asset.to_text();

    let changed = changed_chunks(&before, &after);
    assert_eq!(changed.len(), 1, "only the renderer's chunk changes");
    let (old, new) = (chunks(&before), chunks(&after));
    assert!(new[changed[0]].starts_with("--- !u!137 &8962456486344264816\nSkinnedMeshRenderer:\n"));
    let lines = changed_lines(&old[changed[0]], &new[changed[0]]);
    assert_eq!(lines.len(), 1, "one line changed, not {lines:?}");
    assert_eq!(
        new[changed[0]].lines().nth(lines[0]),
        Some("  - {fileID: 2100000, guid: 11111111111111111111111111111111, type: 2}")
    );
    // The same edit through the field tree is spelled the same way, and nothing else moves.
    let mut val = asset.documents()[at].val().clone();
    let unity_asset_io::Val::Obj(fields) = &mut val else {
        panic!("a document body is an object");
    };
    let Some((_, unity_asset_io::Val::Arr(slots))) =
        fields.iter_mut().find(|(name, _)| name == "m_Materials")
    else {
        panic!("m_Materials is an array");
    };
    assert_eq!(slots.len(), 1);
    slots[0] = unity_asset_io::Val::Obj(vec![
        ("fileID".to_owned(), unity_asset_io::Val::Int(2100000)),
        ("guid".to_owned(), unity_asset_io::Val::Str(GUID.to_owned())),
        ("type".to_owned(), unity_asset_io::Val::Int(2)),
    ]);
    asset.documents_mut()[at].set_val(val);
    assert_eq!(asset.to_text(), after);
}

#[test]
fn a_vector_component_edit_changes_one_line() {
    // `m_LocalPosition` is a flow-spelled vector; setting one component keeps the others and
    // the whole rest of the scene byte for byte, including the all-zero id the settings
    // document spells out in full.
    let path = data("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&path).expect("read fixture");
    let mut asset = TextAsset::from_text(&before).expect("parse fixture");
    let at = position_of(&asset, TRANSFORM);
    let field = FieldPath::parse("m_LocalPosition/x").expect("a field path");
    let mut doc = asset.documents()[at].to_document();
    let current = node_get(&doc.body, &field).expect("x in the text");
    assert_eq!(unity_asset_yaml::node_to_string(current, 0).trim(), "1");
    assert!(node_set(&mut doc.body, &field, Node::float(1.25)));
    asset.documents_mut()[at].set_document(doc);
    let after = asset.to_text();

    let changed = changed_chunks(&before, &after);
    assert_eq!(changed.len(), 1, "one document changes, not {changed:?}");
    let (old, new) = (chunks(&before), chunks(&after));
    let lines = changed_lines(&old[changed[0]], &new[changed[0]]);
    assert_eq!(lines.len(), 1, "one line changed, not {lines:?}");
    assert_eq!(
        new[changed[0]].lines().nth(lines[0]),
        Some("  m_LocalPosition: {x: 1.25, y: 2, z: 3}")
    );
    // The all-zero id of the settings document keeps its spelling, mid-file.
    assert!(after.contains("\n  m_SceneGUID: 00000000000000000000000000000000\n"));
}

#[test]
fn a_set_struct_keeps_the_flow_spelling() {
    let path = data("2022/fixture_prefab.prefab");
    let before = std::fs::read_to_string(&path).expect("read fixture");
    let mut asset = TextAsset::from_text(&before).expect("parse fixture");
    let at = position_of(&asset, RENDERER);
    let field = FieldPath::parse("m_Materials").expect("a field path");
    let mut doc = asset.documents()[at].to_document();
    let empty = unity_asset_yaml::parse(&format!(
        "{}--- !u!1 &1\nType: []\n",
        unity_asset_yaml::HEADER
    ))
    .expect("parse a flow sequence")
    .remove(0)
    .body;
    assert!(node_set(&mut doc.body, &field, empty));
    asset.documents_mut()[at].set_document(doc);
    let after = asset.to_text();
    assert!(after.contains("\n  m_Materials: []\n"), "flow form kept");
    assert_eq!(changed_chunks(&before, &after).len(), 1);
    assert_eq!(
        asset.documents()[at].val().get("m_Materials"),
        Some(&unity_asset_io::Val::Arr(Vec::new()))
    );
}
