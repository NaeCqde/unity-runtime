//! End-to-end tests of `unity-toolkit asset diff`.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn unity(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unity-toolkit"))
        .arg("asset")
        .args(args)
        .output()
        .expect("run unity")
}

/// The text the run printed on the stream that carries it: stdout when it is data (`--json`),
/// stderr for the human report (the contract keeps stdout empty for those).
fn stdout(out: &Output) -> String {
    if out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).into_owned()
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A fixture written by Unity itself, shared with the `unity-asset` tests.
fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../unity-asset/crates/unity-asset/tests/data")
        .join(name);
    path.to_str().expect("utf-8 path").to_owned()
}

/// A bundle fixture, shared with the `unity-asset-retarget` tests.
fn bundle(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../unity-asset/crates/unity-asset-retarget/tests/data/uncompressed")
        .join(name);
    path.to_str().expect("utf-8 path").to_owned()
}

/// A scratch directory of this process, emptied first.
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unity-diff-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write scratch file");
    path.to_str().expect("utf-8 path").to_owned()
}

#[test]
fn an_asset_does_not_differ_from_itself() {
    let prefab = fixture("2022/fixture_prefab.prefab");
    let out = unity(&["diff", &prefab, &prefab]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    // The header names both sides; nothing follows it.
    let text = stdout(&out);
    assert_eq!(text.lines().count(), 2, "unexpected output: {text}");
    assert!(text
        .lines()
        .all(|line| line.starts_with("--- ") || line.starts_with("+++ ")));

    let json: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert!(json.is_null(), "text mode must not print JSON");
    let json: Value = serde_json::from_str(&stdout(&unity(&["diff", &prefab, &prefab, "--json"])))
        .expect("one JSON document");
    assert_eq!(json["added"], Value::Array(Vec::new()));
    assert_eq!(json["removed"], Value::Array(Vec::new()));
    assert_eq!(json["documents"], Value::Array(Vec::new()));
    assert_eq!(json["summary"]["truncated"], false);
}

#[test]
fn a_material_of_two_versions_differs_by_one_version_field_set() {
    let old = fixture("2019/mat_standard.mat");
    let new = fixture("2022/mat_standard.mat");
    let out = unity(&["diff", &old, &new]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Material &2100000"), "{text}");
    assert!(text.contains("  serializedVersion: 6 -> 8"), "{text}");
    assert!(text.contains("  - m_ShaderKeywords: \"\""), "{text}");
    assert!(text.contains("  + m_Parent: {\"fileID\":0}"), "{text}");

    let json: Value =
        serde_json::from_str(&stdout(&unity(&["diff", &old, &new, "--json"]))).expect("JSON");
    let document = &json["documents"][0];
    assert_eq!(document["pathId"], 2100000);
    assert_eq!(document["class"], "Material");
    let fields: Vec<&str> = document["added"]
        .as_array()
        .expect("added fields")
        .iter()
        .map(|field| field["field"].as_str().expect("field name"))
        .collect();
    assert!(fields.contains(&"m_Parent"), "{fields:?}");
    assert_eq!(json["summary"]["documentsChanged"], 1);
    assert_eq!(json["summary"]["documentsAdded"], 0);
    assert_eq!(json["summary"]["truncated"], false);
    assert!(json["summary"]["fieldsChanged"].as_u64() >= Some(2));
}

#[test]
fn the_filters_keep_one_kind_of_difference() {
    let old = fixture("2019/mat_standard.mat");
    let new = fixture("2022/mat_standard.mat");
    let out = unity(&["diff", &old, &new, "--only-removed"]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(text.contains("  - m_ShaderKeywords"), "{text}");
    assert!(!text.contains("  + "), "{text}");
    assert!(!text.contains(" -> "), "{text}");

    let out = unity(&["diff", &old, &new, "--only-changed"]);
    let text = stdout(&out);
    assert!(text.contains("  serializedVersion: 6 -> 8"), "{text}");
    assert!(!text.contains("  + m_Parent"), "{text}");

    // A filter that finds nothing makes the two sides look alike.
    let out = unity(&["diff", &old, &new, "--only-added", "--path-id", "1"]);
    assert_eq!(out.status.code(), Some(0));
    // Two filters at once are refused by the parser.
    let out = unity(&["diff", &old, &new, "--only-added", "--only-removed"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn documents_are_selected_by_class_and_path_id() {
    let prefab = fixture("2022/fixture_prefab.prefab");
    let json: Value = serde_json::from_str(&stdout(&unity(&[
        "diff",
        &prefab,
        &prefab,
        "--json",
        "--class",
        "SkinnedMeshRenderer",
    ])))
    .expect("JSON");
    assert_eq!(json["summary"]["documentsChanged"], 0);

    let out = unity(&["diff", &prefab, &prefab, "--class", "nope"]);
    assert_eq!(out.status.code(), Some(2), "an unknown class is an error");
    assert!(stderr(&out).contains("nope"), "{}", stderr(&out));
}

#[test]
fn two_spellings_of_one_value_do_not_differ() {
    let dir = temp_dir("spelling");
    let original = std::fs::read_to_string(fixture("2022/fixture_prefab.prefab")).expect("fixture");
    let respelled = original
        .replacen("m_NavMeshLayer: 0", "m_NavMeshLayer: -0", 1)
        .replacen("m_StaticEditorFlags: 0", "m_StaticEditorFlags: 0.0", 1)
        .replacen("m_IsActive: 1", "m_IsActive: 1.0", 1)
        .replacen(
            "m_LightmapParameters: {fileID: 0}",
            "m_LightmapParameters: {m_FileID: 0, m_PathID: 0}",
            1,
        );
    assert_ne!(original, respelled, "the fixture body changed");
    let a = write(&dir, "a.prefab", &original);
    let b = write(&dir, "b.prefab", &respelled);
    let out = unity(&["diff", &a, &b]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert_eq!(stdout(&out).lines().count(), 2);

    // One real edit below the same spellings is still found, at its field path.
    let edited = respelled.replacen(
        "m_LocalPosition: {x: 0, y: 0, z: 0}",
        "m_LocalPosition: {x: 0, y: 1, z: 0}",
        1,
    );
    let c = write(&dir, "c.prefab", &edited);
    let out = unity(&["diff", &b, &c]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(text.contains("  m_LocalPosition/y: 0 -> 1"), "{text}");
    assert!(!text.contains("m_LocalPosition/x"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_max_items_cap_truncates_and_says_so() {
    let old = fixture("2019/fixture_prefab.prefab");
    let new = fixture("2022/fixture_prefab.prefab");
    let json: Value = serde_json::from_str(&stdout(&unity(&[
        "diff",
        &old,
        &new,
        "--json",
        "--max-items",
        "2",
    ])))
    .expect("JSON");
    assert_eq!(json["summary"]["truncated"], true);
    assert_eq!(json["removed"].as_array().expect("removed").len(), 2);
    assert_eq!(json["added"].as_array().expect("added").len(), 2);
    assert!(
        json["summary"]["documentsRemoved"].as_u64().unwrap_or(0) > 2,
        "the summary keeps counting what the lists leave out"
    );
}

#[test]
fn two_bundles_compare_object_by_object() {
    let a = bundle("2019.bundle");
    let b = bundle("2022.bundle");
    let out = unity(&["diff", &a, &a]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let out = unity(&["diff", &a, &b]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Shader &"), "no shader compared: {text}");
    assert!(text.contains(" -> "), "{text}");

    let json: Value = serde_json::from_str(&stdout(&unity(&[
        "diff", &a, &b, "--json", "--class", "Shader",
    ])))
    .expect("JSON");
    assert_eq!(json["summary"]["documentsChanged"], 1);
}

#[test]
fn a_bundle_is_not_compared_with_a_text_asset() {
    let out = unity(&[
        "diff",
        &bundle("2019.bundle"),
        &fixture("2022/mat_standard.mat"),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let message = stderr(&out);
    assert!(
        message.contains("pass two bundles or two text assets"),
        "{message}"
    );
}

#[test]
fn an_unreadable_side_is_an_error() {
    let out = unity(&[
        "diff",
        &fixture("2022/mat_standard.mat"),
        "/nonexistent/other.mat",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).starts_with("error: "), "{}", stderr(&out));
}
