//! Editing one value by splicing its own bytes back into the document.
//!
//! A whole-document re-emit cannot promise "one line changed": the emitter wraps flow
//! collections at 80 columns and re-quotes values, so a document Unity spelled differently
//! would move. These tests pin the splice: every byte outside the edited value's own text is
//! the original byte, and a value that cannot be spliced reports what was re-rendered.

use std::path::{Path, PathBuf};
use unity_asset::{node_get, node_set, FieldPath, TextAsset};
use unity_asset_yaml::Node;

/// The PrefabInstance of `2022/scene_prefab_instance.unity` whose `target` lines are long.
const PREFAB_INSTANCE: i64 = 489967614;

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
    assert_eq!(old.len(), new.len(), "the same documents");
    old.iter()
        .zip(&new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect()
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

/// Set `field` of the document at `at` to `value`; returns the edited asset and the report.
fn set(asset: &mut TextAsset, at: usize, field: &str, value: Node) -> unity_asset::Spliced {
    let path = FieldPath::parse(field).expect("a field path");
    let mut doc = asset.documents()[at].to_document();
    assert!(
        node_set(&mut doc.body, &path, value),
        "{field} is in the text"
    );
    asset.documents_mut()[at].set_document(doc);
    asset.documents()[at]
        .spliced()
        .expect("the edited document is spliced")
}

/// A whole asset from `text`, for the cases no fixture covers.
fn asset_of(text: &str) -> TextAsset {
    TextAsset::from_text(text).expect("parse the text")
}

#[test]
fn a_set_keeps_the_92_column_target_lines() {
    let path = data("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&path).expect("read fixture");
    let mut asset = asset_of(&before);
    let at = position_of(&asset, PREFAB_INSTANCE);
    let spliced = set(
        &mut asset,
        at,
        "m_Modification/m_Modifications[0]/propertyPath",
        Node::str("SomeName"),
    );
    let after = asset.to_text();

    assert_eq!(spliced.bytes_re_rendered, 0, "nothing was re-rendered");
    assert!(spliced.re_rendered.is_empty());
    let changed = changed_chunks(&before, &after);
    assert_eq!(changed.len(), 1, "only one document changes");
    let (old, new) = (chunks(&before), chunks(&after));
    let lines = changed_lines(&old[changed[0]], &new[changed[0]]);
    assert_eq!(lines.len(), 1, "one line changed, not {lines:?}");
    assert_eq!(
        new[changed[0]].lines().nth(lines[0]),
        Some("      propertyPath: SomeName")
    );

    // The point of the splice: Unity's long `- target:` lines stay exactly as Unity wrote
    // them (the emitter would wrap them at 80 columns).
    let targets = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.trim_start().starts_with("- target: {"))
            .map(str::to_owned)
            .collect()
    };
    let (targets_before, targets_after) = (targets(&before), targets(&after));
    assert!(!targets_before.is_empty(), "the fixture has target lines");
    assert!(
        targets_before.iter().any(|l| l.len() > 80),
        "at least one target line is wider than the emitter's 80 columns"
    );
    assert_eq!(targets_before, targets_after);
    // The field tree and the original file are what they were.
    assert!(asset.documents()[at]
        .val()
        .get("m_Modification")
        .and_then(|m| m.get("m_Modifications"))
        .is_some());
    assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
}

#[test]
fn a_value_inside_a_wide_flow_map_keeps_the_line() {
    // One flow map wider than the emitter's 80 columns: a re-emit would break it after a
    // comma, a splice changes the value's own bytes and nothing else.
    let before = concat!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n",
        "--- !u!4 &1\nTransform:\n",
        "  m_LocalPosition: {x: 0, y: 0, z: 0, m_ExtraLongMemberName: 1234567890, m_Another: -0.5, m_Last: 1}\n",
        "  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}\n",
    );
    assert_ne!(
        asset_of(before).to_emitter_text(),
        before,
        "the emitter would re-spell this document"
    );
    let mut asset = asset_of(before);
    let spliced = set(&mut asset, 0, "m_LocalPosition/x", Node::float(1.5));
    assert_eq!(spliced.bytes_re_rendered, 0);
    assert!(spliced.re_rendered.is_empty());
    let after = asset.to_text();
    assert_eq!(
        after,
        before.replace("m_LocalPosition: {x: 0,", "m_LocalPosition: {x: 1.5,")
    );
    assert_eq!(changed_lines(before, &after).len(), 1);
    assert_eq!(
        node_get(
            &asset.documents()[0].to_document().body,
            &FieldPath::parse("m_LocalPosition/x").expect("path")
        )
        .and_then(Node::as_f64),
        Some(1.5)
    );
}

#[test]
fn a_crlf_file_keeps_its_line_endings() {
    let before = concat!(
        "%YAML 1.1\r\n%TAG !u! tag:unity3d.com,2011:\r\n",
        "--- !u!1 &1\r\nGameObject:\r\n",
        "  m_Name: Cube\r\n  m_Layer: 0\r\n",
    );
    let mut asset = asset_of(before);
    let spliced = set(&mut asset, 0, "m_Name", Node::str("Sphere"));
    assert_eq!(spliced.bytes_re_rendered, 0);
    let after = asset.to_text();
    assert_eq!(after, before.replace("m_Name: Cube", "m_Name: Sphere"));
    assert_eq!(
        after.matches("\r\n").count(),
        before.matches("\r\n").count()
    );
    assert_eq!(after.matches('\n').count(), after.matches("\r\n").count());
}

#[test]
fn a_value_that_needs_a_block_reports_the_entry_it_re_rendered() {
    // `[]` cannot hold a block list: the enclosing entry is re-rendered, and said so.
    let before = concat!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n",
        "--- !u!4 &1\nTransform:\n",
        "  m_Children: []\n  m_Layer: 0\n",
    );
    let mut asset = asset_of(before);
    let spliced = set(
        &mut asset,
        0,
        "m_Children",
        Node::seq_from([Node::file_ref(1)]),
    );
    assert_eq!(spliced.re_rendered, ["m_Children"]);
    // The re-rendered region is the whole entry, not just the `[]` it replaces.
    assert_eq!(spliced.bytes_re_rendered, "m_Children: []".len());
    let after = asset.to_text();
    assert_eq!(
        after,
        before.replace("m_Children: []", "m_Children:\n  - {fileID: 1}")
    );
}
