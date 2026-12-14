//! End-to-end tests of the `unity-toolkit asset` subcommand against the sample bundles.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SAMPLE_B: &str = "/tmp/sm4task/sample_b.bundle";

/// The sample bundle is not in the repository, so a test that reads it returns early when it is
/// not installed (saying so once); with the samples in place nothing is skipped.
fn have_sample() -> bool {
    let present = Path::new(SAMPLE_B).is_file();
    if !present {
        eprintln!("skipping: {SAMPLE_B} is missing");
    }
    present
}

fn unity(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unity-toolkit"))
        .arg("asset")
        .args(args)
        .output()
        .expect("run unity")
}

fn json_of(args: &[&str]) -> Value {
    let out = unity(args);
    assert!(
        out.status.success(),
        "unity {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("stdout is exactly one JSON document")
}

/// The human-readable output of a run: the contract puts all of it on stderr.
fn human(out: &Output) -> String {
    assert!(
        out.stdout.is_empty(),
        "stdout must stay empty: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("unity-asset-cli-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

const WANT: [(i64, i64); 20] = [
    (1, 364),
    (4, 364),
    (21, 15),
    (23, 4),
    (28, 141),
    (33, 4),
    (43, 15),
    (48, 10),
    (74, 595),
    (82, 7),
    (83, 7),
    (90, 1),
    (91, 8),
    (95, 1),
    (108, 9),
    (114, 1750),
    (115, 20),
    (137, 13),
    (142, 1),
    (319, 1),
];

#[test]
fn info_json_matches_the_inventory() {
    if !have_sample() {
        return;
    }
    let doc = json_of(&["info", "--json", SAMPLE_B]);
    let b = &doc["bundles"][0];
    assert_eq!(b["totalObjects"], 3330);
    assert_eq!(b["serializedFiles"], 1);
    assert_eq!(b["nodeCount"], 3);
    let got: Vec<(i64, i64)> = b["classes"]
        .as_array()
        .expect("classes")
        .iter()
        .map(|c| {
            (
                c["classId"].as_i64().unwrap_or(-1),
                c["count"].as_i64().unwrap_or(-1),
            )
        })
        .collect();
    assert_eq!(got, WANT);
    assert!(b["classes"]
        .as_array()
        .is_some_and(|c| c.iter().any(|x| x["name"] == "GameObject")));
}

#[test]
fn info_strict_is_clean_on_samples() {
    if !have_sample() {
        return;
    }
    let out = unity(&["info", "--strict", "--json", SAMPLE_B]);
    assert!(out.status.success());
}

#[test]
fn ls_filters_by_class_name_and_id() {
    if !have_sample() {
        return;
    }
    let by_name = json_of(&["ls", SAMPLE_B, "--class", "Mesh", "--json"]);
    let by_id = json_of(&["ls", SAMPLE_B, "--class", "43", "--json"]);
    assert_eq!(by_name, by_id);
    let text = by_name.to_string();
    assert!(text.contains("pathId") || text.contains("path_id"));
}

#[test]
fn formats_is_a_texture_histogram() {
    if !have_sample() {
        return;
    }
    let doc = json_of(&["formats", SAMPLE_B]);
    let total: i64 = doc["histogram"]
        .as_array()
        .expect("histogram")
        .iter()
        .filter_map(|h| h["count"].as_i64())
        .sum();
    assert_eq!(total, 141);
    assert!(doc["histogram"][0]["mipCount"].is_number());
}

#[test]
fn peek_and_tree_emit_json() {
    if !have_sample() {
        return;
    }
    let peek = json_of(&["peek", SAMPLE_B, "--class", "142", "--json", "--depth", "2"]);
    assert!(peek.is_object());
    let tree = json_of(&["tree", SAMPLE_B, "--class", "142", "--json"]);
    assert!(tree.is_object() || tree.is_array());
}

#[test]
fn objects_writes_per_class_documents() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("objects");
    let dir_s = dir.to_string_lossy().into_owned();
    let doc = json_of(&["objects", SAMPLE_B, "--out", &dir_s, "--json"]);
    assert_eq!(doc["classes"].as_array().map(Vec::len), Some(WANT.len()));
    let go = std::fs::read(dir.join("1_GameObject/objects.json")).expect("GameObject objects.json");
    let go: Value = serde_json::from_slice(&go).expect("valid json");
    assert_eq!(go["class"], "GameObject");
    assert_eq!(go["classId"], 1);
    assert_eq!(go["count"], 364);
    assert_eq!(go["objects"].as_array().map(Vec::len), Some(364));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extract_writes_nodes_and_manifest() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("extract");
    let dir_s = dir.to_string_lossy().into_owned();
    let doc = json_of(&["extract", SAMPLE_B, "--out", &dir_s, "--json"]);
    let nodes = doc["nodes"].as_array().expect("nodes");
    assert_eq!(nodes.len(), 3);
    for n in nodes {
        let file = dir.join(n["file"].as_str().expect("file"));
        let len = std::fs::metadata(&file).expect("extracted node").len();
        assert_eq!(Some(len), n["size"].as_u64());
    }
    assert!(dir.join("manifest.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn failures_exit_non_zero() {
    assert!(!unity(&["info", "/nonexistent.bundle"]).status.success());
    let junk = temp_dir("junk");
    std::fs::create_dir_all(&junk).expect("mkdir");
    let f = junk.join("bad.bundle");
    std::fs::write(&f, b"UnityFS\0garbage").expect("write");
    let out = unity(&["info", "--json", &f.to_string_lossy()]);
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).expect("stdout is the marker"),
        serde_json::json!({"error": "please read stderr"})
    );
    let err: Value = serde_json::from_slice(&out.stderr).expect("stderr is the error object");
    assert_eq!(err["error"]["kind"], "input");
    assert_eq!(err["error"]["command"], "info");
    assert!(err["error"]["message"].is_string());
    let _ = std::fs::remove_dir_all(&junk);
}

#[test]
fn scene_json_parses_and_matches_the_sample() {
    if !have_sample() {
        return;
    }
    let v = json_of(&["scene", SAMPLE_B, "--json"]);
    assert_eq!(v["nodeCount"], 364);
    assert_eq!(v["rootCount"], 2);
    let hist: Vec<(i64, i64)> = v["depthHistogram"]
        .as_array()
        .expect("histogram")
        .iter()
        .map(|p| (p[0].as_i64().expect("depth"), p[1].as_i64().expect("count")))
        .collect();
    assert_eq!(hist.len(), 14);
    assert_eq!(hist[0], (0, 2));
    assert_eq!(hist[13], (13, 5));
    let root = &v["roots"][0];
    assert!(root["name"].is_string());
    assert_eq!(root["localPosition"].as_array().map(Vec::len), Some(3));
    assert_eq!(root["localRotation"].as_array().map(Vec::len), Some(4));
    assert_eq!(root["worldPosition"].as_array().map(Vec::len), Some(3));
}

#[test]
fn textures_writes_one_png_per_texture() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("textures");
    let v = json_of(&[
        "textures",
        SAMPLE_B,
        "--out",
        dir.to_str().expect("utf8"),
        "--json",
    ]);
    assert_eq!(v["textureCount"], 141);
    assert_eq!(v["written"], 141);
    let pngs = std::fs::read_dir(&dir)
        .expect("out dir")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .count();
    assert_eq!(pngs, 141);
    assert!(dir.join("manifest.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn meshes_materials_anims_emit_json() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("meshes");
    let v = json_of(&[
        "meshes",
        SAMPLE_B,
        "--out",
        dir.to_str().expect("utf8"),
        "--obj",
        "--json",
    ]);
    assert_eq!(v["meshCount"], 15);
    assert_eq!(v["failed"], 0);
    let obj = std::fs::read_dir(&dir)
        .expect("out dir")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "obj"))
        .count();
    assert_eq!(obj, 15);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        json_of(&["materials", SAMPLE_B, "--json"])["materialCount"],
        15
    );
    assert_eq!(json_of(&["anims", SAMPLE_B, "--json"])["clipCount"], 595);
}

#[test]
fn yaml_writes_and_checks_every_object() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("yaml");
    let doc = json_of(&[
        "yaml",
        "--json",
        "--check",
        "--out",
        dir.to_str().expect("utf-8 path"),
        SAMPLE_B,
    ]);
    assert_eq!(doc["objects"], 3330);
    assert_eq!(doc["failures"], 0);
    let assets = doc["assets"].as_array().expect("assets");
    assert!(assets
        .iter()
        .all(|a| a["byteIdentical"] == true && a["valIdentical"] == true));
    assert!(dir.join("manifest.json").exists());
    let go = assets
        .iter()
        .find(|a| a["classId"] == 1)
        .expect("a GameObject");
    let file = dir.join(go["file"].as_str().expect("file name"));
    let parsed = json_of(&[
        "yaml",
        "parse",
        "--json",
        file.to_str().expect("utf-8 path"),
    ]);
    assert_eq!(parsed["byteIdentical"], true);
    assert_eq!(parsed["documents"][0]["type"], "GameObject");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fixture written by Unity itself, shared with `unity-asset`'s tests.
fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../unity-asset/crates/unity-asset/tests/data")
        .join(name);
    path.to_str().expect("utf-8 path").to_owned()
}

#[test]
fn text_asset_is_read_by_extension() {
    let info = json_of(&["info", "--json", &fixture("2022/fixture_prefab.prefab")]);
    let doc = &info["bundles"][0];
    assert_eq!(doc["textAsset"], true);
    assert_eq!(doc["documentCount"], 15);
    let game_objects = doc["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["classId"] == 1)
        .expect("a GameObject");
    assert_eq!(game_objects["count"], 6);
}

#[test]
fn scene_from_text_has_the_same_hierarchy() {
    let scene = json_of(&[
        "scene",
        "--json",
        &fixture("2022/scene_prefab_instance.unity"),
    ]);
    assert_eq!(scene["nodeCount"], 4);
    assert_eq!(scene["rootCount"], 2);
    assert_eq!(scene["orphanCount"], 0);
    let root = &scene["roots"][0];
    assert_eq!(root["name"], "accept_root");
    let cube = &root["children"][0];
    assert_eq!(cube["name"], "accept_cube");
    assert_eq!(cube["worldPosition"], serde_json::json!([1.5, 2.0, 3.0]));
    let deep = &cube["children"][0];
    assert_eq!(deep["depth"], 2);
    assert_eq!(deep["worldPosition"], serde_json::json!([1.5, 2.25, 3.0]));
}

#[test]
fn material_properties_come_from_text() {
    let mats = json_of(&["materials", "--json", &fixture("2022/mat_standard.mat")]);
    assert_eq!(mats["materialCount"], 1);
    let m = &mats["materials"][0];
    assert_eq!(m["name"], "mat_standard");
    let floats = m["floats"].as_array().unwrap();
    assert!(floats.iter().any(|f| f["property"] == "_Glossiness"));
    let colors = m["colors"].as_array().unwrap();
    assert!(colors.iter().any(|c| c["property"] == "_Color"));
}

#[test]
fn bundle_only_commands_refuse_text_with_a_reason() {
    let out = unity(&["formats", &fixture("2022/fixture_prefab.prefab")]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is a Unity text asset"), "stderr: {err}");
}

#[test]
fn yaml_parse_reports_the_round_trip_of_a_scene() {
    let parsed = json_of(&[
        "yaml",
        "parse",
        "--json",
        &fixture("2022/scene_prefab_instance.unity"),
    ]);
    assert_eq!(parsed["byteIdentical"], true);
    assert_eq!(parsed["documents"].as_array().unwrap().len(), 18);
    // The emitter wraps long flow items at column 80 where this batch-mode save did not; the
    // file itself is still reproduced from its own text, and the gap is reported, not hidden.
    assert_eq!(parsed["emitterIdentical"], false);
    assert!(!parsed["emitterDifferences"].as_array().unwrap().is_empty());
}

#[test]
fn yaml_parse_keeps_importer_metadata_verbatim() {
    let parsed = json_of(&[
        "yaml",
        "parse",
        "--json",
        &fixture("2019/mat_standard.mat.meta"),
    ]);
    assert_eq!(parsed["plain"], true);
    assert_eq!(parsed["byteIdentical"], true);
    assert_eq!(parsed["documents"].as_array().unwrap().len(), 0);
}

// ---- field commands: `get`, `paths`, `set` ----

/// The first GameObject of `2022/fixture_prefab.prefab`.
const GAME_OBJECT: &str = "564584836897337511";

/// The SkinnedMeshRenderer of the same file.
const RENDERER: &str = "8962456486344264816";

/// A writable copy of a fixture (`tests/data` is never modified).
fn copy_fixture(tag: &str, name: &str) -> PathBuf {
    let dir = temp_dir(tag);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let src = fixture(name);
    let dst = dir.join(Path::new(&src).file_name().expect("a file name"));
    std::fs::copy(&src, &dst).expect("copy the fixture");
    dst
}

/// `text` cut into one chunk per `--- !u!` marker (what `split()` keeps per document).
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

/// The lines two chunks differ in.
fn changed_lines(before: &str, after: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    assert_eq!(a.len(), b.len(), "the chunk changed line count");
    a.iter()
        .zip(&b)
        .filter(|(x, y)| x != y)
        .map(|(_, y)| (*y).to_owned())
        .collect()
}

#[test]
fn get_reads_a_scalar_an_array_and_a_struct() {
    let f = fixture("2022/fixture_prefab.prefab");
    let name = json_of(&[
        "get",
        &f,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Name",
        "--json",
    ]);
    assert_eq!(name["pathId"].as_i64(), Some(564584836897337511));
    assert_eq!(name["class"], "GameObject");
    assert_eq!(name["field"], "m_Name");
    assert_eq!(name["kind"], "string");
    assert_eq!(name["value"], "empty_a");

    // `--class` picks the document without a path id when only one has that class.
    let item = json_of(&[
        "get",
        &f,
        "--class",
        "SkinnedMeshRenderer",
        "--field",
        "m_Materials[0]",
        "--json",
    ]);
    assert_eq!(item["kind"], "ref");
    assert_eq!(item["value"]["fileID"], 2100000);
    assert_eq!(item["pathId"].as_i64(), Some(8962456486344264816));

    let whole = json_of(&[
        "get",
        &f,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials",
        "--json",
    ]);
    assert_eq!(whole["kind"], "array");
    assert_eq!(whole["value"].as_array().map(Vec::len), Some(1));

    let source = json_of(&[
        "get",
        &f,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_CorrespondingSourceObject",
        "--json",
    ]);
    assert_eq!(source["kind"], "ref");
    assert_eq!(source["value"]["fileID"], 0);

    // A dotted index path settles on the same element as the bracketed one.
    let dotted = json_of(&[
        "get",
        &f,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials.0",
        "--json",
    ]);
    assert_eq!(dotted["value"], item["value"]);

    let out = unity(&["get", &f, "--path-id", GAME_OBJECT, "--field", "m_Name"]);
    assert!(out.status.success());
    assert_eq!(
        human(&out).trim(),
        "GameObject &564584836897337511 m_Name = \"empty_a\" (string)"
    );
}

#[test]
fn get_names_the_candidates_and_the_nearest_sibling() {
    let f = fixture("2022/fixture_prefab.prefab");
    let out = unity(&["get", &f, "--field", "m_Name"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("hold m_Name"), "stderr: {err}");
    assert!(
        err.contains("GameObject &564584836897337511"),
        "stderr: {err}"
    );
    assert!(err.contains("--path-id"), "stderr: {err}");

    let out = unity(&["get", &f, "--path-id", GAME_OBJECT, "--field", "m_Nam"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("no field `m_Nam`") && err.contains("nearest existing sibling: `m_Name`"),
        "stderr: {err}"
    );

    let out = unity(&[
        "get",
        &f,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Component[9]",
    ]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("nearest existing sibling: `m_Component[0]`"),
        "stderr: {err}"
    );

    // A single-document file needs no --path-id.
    let mat = fixture("2022/mat_standard.mat");
    let name = json_of(&["get", &mat, "--field", "m_Name", "--json"]);
    assert_eq!(name["value"], "mat_standard");
}

#[test]
fn paths_lists_what_can_be_set() {
    let f = fixture("2022/fixture_prefab.prefab");
    let out = unity(&["paths", &f, "--path-id", GAME_OBJECT]);
    assert!(out.status.success());
    let text = human(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.first(), Some(&"m_ObjectHideFlags"));
    // A reference is one value: `{fileID: 0}` here, and not its `fileID` member.
    for want in ["m_Name", "m_Component[0]", "m_CorrespondingSourceObject"] {
        assert!(lines.contains(&want), "missing {want} in {text}");
    }

    let shallow = unity(&["paths", &f, "--path-id", GAME_OBJECT, "--max-depth", "1"]);
    let shallow: Vec<String> = human(&shallow).lines().map(str::to_owned).collect();
    assert!(shallow.iter().any(|p| p == "m_Name"));
    assert!(shallow.iter().any(|p| p == "m_Component"));
    assert!(!shallow.iter().any(|p| p.contains('/')));

    let one = json_of(&["paths", &f, "--path-id", GAME_OBJECT, "--json"]);
    let docs = one["documents"].as_array().expect("documents");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["pathId"].as_i64(), Some(564584836897337511));
    assert_eq!(docs[0]["class"], "GameObject");
    let paths = docs[0]["paths"].as_array().expect("paths");
    assert!(paths.iter().any(|p| p == "m_Name"));

    // Without --path-id every document is listed, and the text form labels each block.
    let all = json_of(&["paths", &f, "--json"]);
    assert_eq!(all["documents"].as_array().map(Vec::len), Some(15));
    let out = unity(&["paths", &f]);
    let text = human(&out);
    assert!(
        text.contains("# SkinnedMeshRenderer &8962456486344264816\n"),
        "stdout: {text}"
    );

    let out = unity(&["paths", &f, "--path-id", "1"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no document with path id 1"));
}

#[test]
fn set_out_changes_only_the_edited_line() {
    let dir = temp_dir("set-out");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/fixture_prefab.prefab");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let input = dir.join("in.prefab");
    std::fs::write(&input, &before).expect("write the copy");
    let out = dir.join("out.prefab");
    let (input, out) = (
        input.to_str().expect("utf-8 path"),
        out.to_str().expect("utf-8 path"),
    );
    let report = json_of(&[
        "set",
        input,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Name",
        "--value",
        "renamed",
        "--out",
        out,
        "--json",
    ]);
    assert_eq!(report["pathId"].as_i64(), Some(564584836897337511));
    assert_eq!(report["class"], "GameObject");
    assert_eq!(report["field"], "m_Name");
    assert_eq!(report["old"], "empty_a");
    assert_eq!(report["new"], "renamed");
    assert_eq!(report["changed"], true);
    assert_eq!(report["documentsChanged"], 1);
    let after = std::fs::read_to_string(out).expect("read the output");
    assert_eq!(report["bytes"].as_u64(), Some(after.len() as u64));

    // Byte-identical evidence: the 15 other chunks are equal, the edited one moved one line.
    let (old, new) = (chunks(&before), chunks(&after));
    assert_eq!(old.len(), new.len());
    let differing: Vec<usize> = old
        .iter()
        .zip(&new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(differing.len(), 1, "documents {differing:?} changed");
    assert_eq!(differing[0], 1);
    assert!(new[1].starts_with("--- !u!1 &564584836897337511\n"));
    assert_eq!(
        changed_lines(&old[1], &new[1]),
        ["  m_Name: renamed".to_owned()]
    );
    // The input file was not touched.
    assert_eq!(std::fs::read_to_string(input).expect("read"), before);
}

/// The Transform of `2022/scene_prefab_instance.unity` whose `m_Father` is a local reference.
const CHILD_TRANSFORM: &str = "1567147610";

#[test]
fn a_local_reference_is_one_value_for_get_paths_and_set() {
    let f = fixture("2022/scene_prefab_instance.unity");
    let got = json_of(&[
        "get",
        &f,
        "--path-id",
        CHILD_TRANSFORM,
        "--field",
        "m_Father",
        "--json",
    ]);
    assert_eq!(got["kind"], "ref");
    assert_eq!(got["value"], serde_json::json!({"fileID": 1646016950}));

    // `paths` lists the reference once, not its members.
    let out = unity(&["paths", &f, "--path-id", CHILD_TRANSFORM]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let paths = human(&out);
    assert!(paths.lines().any(|l| l == "m_Father"), "{paths}");
    assert!(
        !paths.lines().any(|l| l.starts_with("m_Father/")),
        "{paths}"
    );

    // Setting it writes Unity's spelling and changes one line.
    let copy = copy_fixture("set-local-ref", "2022/scene_prefab_instance.unity");
    let path = copy.to_str().expect("utf-8 path");
    let before = std::fs::read_to_string(&copy).expect("read the copy");
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        CHILD_TRANSFORM,
        "--field",
        "m_Father",
        "--value",
        "{fileID: 963194225}",
        "--in-place",
        "--json",
    ]);
    assert_eq!(report["old"], serde_json::json!({"fileID": 1646016950}));
    assert_eq!(report["new"], serde_json::json!({"fileID": 963194225}));
    assert_eq!(report["changed"], true);
    let after = std::fs::read_to_string(&copy).expect("read the output");
    assert_eq!(
        changed_lines(&before, &after),
        ["  m_Father: {fileID: 963194225}".to_owned()]
    );
    // It reads back as the same reference.
    let back = json_of(&[
        "get",
        path,
        "--path-id",
        CHILD_TRANSFORM,
        "--field",
        "m_Father",
        "--json",
    ]);
    assert_eq!(back["kind"], "ref");
    assert_eq!(back["value"], serde_json::json!({"fileID": 963194225}));
}

#[test]
fn set_in_place_rewrites_the_copy() {
    let copy = copy_fixture("set-in-place", "2022/fixture_prefab.prefab");
    let path = copy.to_str().expect("utf-8 path");
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "7",
        "--in-place",
        "--json",
    ]);
    assert_eq!(report["old"], 0);
    assert_eq!(report["new"], 7);
    assert_eq!(report["changed"], true);
    assert_eq!(
        report["bytes"].as_u64(),
        Some(std::fs::metadata(&copy).expect("metadata").len())
    );
    let got = json_of(&[
        "get",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--json",
    ]);
    assert_eq!(got["value"], 7);
    assert_eq!(got["kind"], "int");

    // Setting the value already there is reported as unchanged and writes the same bytes.
    let again = json_of(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "7",
        "--in-place",
        "--json",
    ]);
    assert_eq!(again["changed"], false);
    assert_eq!(again["documentsChanged"], 0);
}

#[test]
fn set_kind_converts_or_refuses() {
    let copy = copy_fixture("set-kind", "2022/fixture_prefab.prefab");
    let path = copy.to_str().expect("utf-8 path");
    let dir = temp_dir("set-kind-out");
    std::fs::create_dir_all(&dir).expect("temp dir");

    // int -> string: the field really becomes a quoted string.
    let text = dir.join("string.prefab");
    let text = text.to_str().expect("utf-8 path");
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "5",
        "--kind",
        "string",
        "--out",
        text,
        "--json",
    ]);
    assert_eq!(report["old"], 0);
    assert_eq!(report["new"], "5");
    assert!(std::fs::read_to_string(text)
        .expect("read")
        .contains("\n  m_Layer: '5'\n"));
    let got = json_of(&[
        "get",
        text,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--json",
    ]);
    assert_eq!(got["kind"], "string");
    assert_eq!(got["value"], "5");

    // string -> int: a word is refused (and nothing is written).
    let never = dir.join("never.prefab");
    let never = never.to_str().expect("utf-8 path");
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "abc",
        "--out",
        never,
    ]);
    assert_eq!(bad.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("is not a number"));

    // A float must be spelled with a fraction, or it would read back as an int.
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "3",
        "--kind",
        "float",
        "--out",
        never,
    ]);
    assert_eq!(bad.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&bad.stderr)
        .contains("the text dialect would read it back as an int"));
    assert!(!std::path::Path::new(never).exists(), "nothing written");

    let floats = dir.join("float.prefab");
    let floats = floats.to_str().expect("utf-8 path");
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "3.5",
        "--kind",
        "float",
        "--out",
        floats,
        "--json",
    ]);
    assert_eq!(report["new"], 3.5);
    assert!(std::fs::read_to_string(floats)
        .expect("read")
        .contains("\n  m_Layer: 3.5\n"));
    let got = json_of(&[
        "get",
        floats,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--json",
    ]);
    assert_eq!(got["kind"], "float");

    // An unknown kind is refused before anything is written.
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "1",
        "--kind",
        "vector",
        "--out",
        never,
    ]);
    assert_eq!(bad.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown --kind"));
}

#[test]
fn set_writes_a_reference_in_unity_spelling() {
    let copy = copy_fixture("set-reference", "2022/fixture_prefab.prefab");
    let path = copy.to_str().expect("utf-8 path");
    let dir = temp_dir("set-reference-out");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let flow = dir.join("flow.prefab");
    let flow = flow.to_str().expect("utf-8 path");
    let guid = "11111111111111111111111111111111";

    // A reference is one value, written the way Unity writes one: a single flow map with
    // `fileID` first, whatever order the value used.
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials[0]",
        "--value",
        &format!("{{type: 2, guid: {guid}, fileID: 2100000}}"),
        "--out",
        flow,
        "--json",
    ]);
    assert_eq!(report["new"]["fileID"].as_i64(), Some(2100000));
    assert_eq!(report["new"]["guid"], guid);
    let text = std::fs::read_to_string(flow).expect("read the written prefab");
    assert!(
        text.contains(&format!("  - {{fileID: 2100000, guid: {guid}, type: 2}}\n")),
        "text: {text}"
    );
    let got = json_of(&[
        "get",
        flow,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials[0]",
        "--json",
    ]);
    assert_eq!(got["kind"], "ref");
    assert_eq!(got["value"]["fileID"].as_i64(), Some(2100000));
    assert_eq!(got["value"]["guid"], guid);
    assert_eq!(got["value"]["type"].as_i64(), Some(2));

    // The block form is the same reference.
    let block = dir.join("block.prefab");
    let block = block.to_str().expect("utf-8 path");
    let out = unity(&[
        "set",
        path,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials[0]",
        "--value",
        &format!("fileID: 2100000\nguid: {guid}\ntype: 2"),
        "--out",
        block,
    ]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(block).expect("read the block form"),
        std::fs::read(flow).expect("read the flow form")
    );

    // A pointer without a GUID is `{fileID: N}` alone, and keeps that spelling too.
    let bare = dir.join("bare.prefab");
    let bare = bare.to_str().expect("utf-8 path");
    unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_CorrespondingSourceObject",
        "--value",
        "{fileID: 2100000}",
        "--out",
        bare,
    ]);
    let text = std::fs::read_to_string(bare).expect("read the bare form");
    assert!(
        text.contains("m_CorrespondingSourceObject: {fileID: 2100000}\n"),
        "text: {text}"
    );
}

#[test]
fn set_refuses_what_the_text_dialect_cannot_say() {
    let copy = copy_fixture("set-refuse-value", "2022/fixture_prefab.prefab");
    let path = copy.to_str().expect("utf-8 path");
    let dir = temp_dir("set-refuse-value-out");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("out.prefab");
    let out = out.to_str().expect("utf-8 path");
    let refused = |args: &[&str], want: &str| {
        let run = unity(args);
        assert_eq!(run.status.code(), Some(3), "args: {args:?}");
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(err.contains(want), "stderr: {err}");
        assert!(!std::path::Path::new(out).exists(), "nothing written");
    };

    // A pointer is `{fileID: ...}`; the bundle shape `{m_FileID, m_PathID}` is not a reference.
    refused(
        &[
            "set",
            path,
            "--path-id",
            GAME_OBJECT,
            "--field",
            "m_CorrespondingSourceObject",
            "--value",
            "{m_FileID: 0, m_PathID: 0}",
            "--out",
            out,
        ],
        "no `fileID`",
    );
    // The text's `fileID` and the field tree's `m_PathID` are the same pointer, spelled
    // differently; the pointer is set whole, not member by member.
    refused(
        &[
            "set",
            path,
            "--path-id",
            GAME_OBJECT,
            "--field",
            "m_CorrespondingSourceObject/m_PathID",
            "--value",
            "42",
            "--out",
            out,
        ],
        "no field `m_PathID` in `m_CorrespondingSourceObject`; nearest existing sibling: \
         `m_CorrespondingSourceObject/fileID`",
    );
    refused(
        &[
            "set",
            path,
            "--path-id",
            RENDERER,
            "--field",
            "m_Materials[0]",
            "--value",
            "{fileID: 1, guid: nope}",
            "--out",
            out,
        ],
        "`guid` must be 32 hexadecimal digits",
    );
    refused(
        &[
            "set",
            path,
            "--path-id",
            RENDERER,
            "--field",
            "m_Materials[0]",
            "--value",
            "{fileID: 1, type: two}",
            "--out",
            out,
        ],
        "`type` must be an integer",
    );
    refused(
        &[
            "set",
            path,
            "--path-id",
            RENDERER,
            "--field",
            "m_Materials[0]",
            "--value",
            "42",
            "--out",
            out,
        ],
        "must be a reference too",
    );
    // An array of references is still an array, not one reference.
    refused(
        &[
            "set",
            path,
            "--path-id",
            RENDERER,
            "--field",
            "m_Materials",
            "--value",
            "{fileID: 0}",
            "--out",
            out,
        ],
        "it is an array",
    );

    // The whole array is one value the command line can write.
    let array = dir.join("array.prefab");
    let array = array.to_str().expect("utf-8 path");
    let report = json_of(&[
        "set",
        path,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials",
        "--value",
        "[{fileID: 2100000, guid: 11111111111111111111111111111111, type: 2}]",
        "--out",
        array,
        "--json",
    ]);
    assert_eq!(report["new"][0]["guid"], "11111111111111111111111111111111");
    let got = json_of(&[
        "get",
        array,
        "--path-id",
        RENDERER,
        "--field",
        "m_Materials",
        "--json",
    ]);
    assert_eq!(got["value"][0]["guid"], "11111111111111111111111111111111");
}

#[test]
fn set_refuses_to_overwrite_and_to_write_a_read_only_file() {
    let copy = copy_fixture("set-refuse-write", "2022/fixture_prefab.prefab");
    let path = copy.to_str().expect("utf-8 path");
    let dir = temp_dir("set-refuse-write-out");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let taken = dir.join("taken.prefab");
    std::fs::write(&taken, "not ours").expect("write the existing file");
    let taken = taken.to_str().expect("utf-8 path");

    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "1",
        "--out",
        taken,
    ]);
    assert_eq!(bad.status.code(), Some(2));
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(
        err.contains("pass --force to overwrite it"),
        "stderr: {err}"
    );
    assert_eq!(std::fs::read_to_string(taken).expect("read"), "not ours");

    let report = json_of(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "1",
        "--out",
        taken,
        "--force",
        "--json",
    ]);
    assert_eq!(report["new"], 1);

    // --in-place on a file the user cannot write.
    let mut perms = std::fs::metadata(&copy).expect("metadata").permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&copy, perms).expect("make the copy read-only");
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "2",
        "--in-place",
    ]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("is read-only"));
    let mut perms = std::fs::metadata(&copy).expect("metadata").permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&copy, perms).expect("restore write access");

    // Neither flag: the command says which one it needs.
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "3",
    ]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("pass --out"));

    // Both flags are rejected by the parser.
    let bad = unity(&[
        "set",
        path,
        "--path-id",
        GAME_OBJECT,
        "--field",
        "m_Layer",
        "--value",
        "3",
        "--out",
        taken,
        "--in-place",
    ]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn field_commands_refuse_a_bundle() {
    if !have_sample() {
        return;
    }
    let out = unity(&["paths", SAMPLE_B]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is a UnityFS bundle"), "stderr: {err}");
    let doc = json_of(&["paths", &fixture("2022/fixture_prefab.prefab"), "--json"]);
    assert!(doc["documents"].as_array().is_some_and(|d| !d.is_empty()));
}

#[test]
fn get_resolves_the_document_that_holds_the_field() {
    let f = fixture("2022/fixture_prefab.prefab");
    let doc = json_of(&["get", &f, "--field", "m_Bones[0]", "--json"]);
    assert_eq!(doc["class"], "SkinnedMeshRenderer");
    assert_eq!(doc["pathId"], RENDERER.parse::<i64>().unwrap());
    let out = unity(&["get", &f, "--field", "m_Mesh"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("documents") && err.contains("hold m_Mesh") && err.contains("--path-id"),
        "stderr: {err}"
    );
}

/// The PrefabInstance of `2022/scene_prefab_instance.unity` whose `- target:` lines are wide.
const PREFAB_INSTANCE: &str = "489967614";

#[test]
fn set_splices_the_value_and_leaves_the_rest_of_the_bytes() {
    let dir = temp_dir("set-splice");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let input = dir.join("in.unity");
    std::fs::write(&input, &before).expect("write the copy");
    let out = dir.join("out.unity");
    let (input, out) = (
        input.to_str().expect("utf-8 path"),
        out.to_str().expect("utf-8 path"),
    );
    let report = json_of(&[
        "set",
        input,
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "SomeName",
        "--out",
        out,
        "--json",
    ]);
    assert_eq!(
        report["field"],
        "m_Modification/m_Modifications[0]/propertyPath"
    );
    assert_eq!(report["changed"], true);
    assert_eq!(report["documentsChanged"], 1);
    // Nothing went through the emitter: the value's own span was rewritten.
    assert_eq!(report["bytesReRendered"], 0);
    assert_eq!(report["reRendered"], serde_json::json!([]));
    let after = std::fs::read_to_string(out).expect("read the output");
    assert_eq!(report["bytes"].as_u64(), Some(after.len() as u64));

    let (old, new) = (chunks(&before), chunks(&after));
    assert_eq!(old.len(), new.len());
    let differing: Vec<usize> = old
        .iter()
        .zip(&new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(differing.len(), 1, "documents {differing:?} changed");
    assert_eq!(
        changed_lines(&old[differing[0]], &new[differing[0]]),
        ["      propertyPath: SomeName".to_owned()]
    );
    // Unity's wide `- target:` lines keep Unity's bytes (a re-emit would wrap them at 80).
    let targets = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.trim_start().starts_with("- target: {"))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(targets(&before), targets(&after));
    assert_eq!(std::fs::read_to_string(input).expect("read"), before);
}

#[test]
fn set_reports_the_entry_it_re_rendered() {
    let dir = temp_dir("set-rerender");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let before = concat!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n",
        "--- !u!4 &1\nTransform:\n  m_Children: []\n  m_Layer: 0\n",
    );
    let input = dir.join("in.unity");
    std::fs::write(&input, before).expect("write the input");
    let out = dir.join("out.unity");
    let (input, out) = (
        input.to_str().expect("utf-8 path"),
        out.to_str().expect("utf-8 path"),
    );
    // Eight references do not fit on one line, so the emitter re-renders the entry and says so.
    let report = json_of(&[
        "set",
        input,
        "--field",
        "m_Children",
        "--value",
        "[{fileID: 1}, {fileID: 2}, {fileID: 3}, {fileID: 4}, {fileID: 5}, {fileID: 6}, \
         {fileID: 7}, {fileID: 8}]",
        "--out",
        out,
        "--json",
    ]);
    assert_eq!(report["reRendered"], serde_json::json!(["m_Children"]));
    assert_eq!(
        report["bytesReRendered"].as_u64(),
        Some("m_Children: []".len() as u64)
    );
    assert_eq!(report["new"].as_array().map(Vec::len), Some(8));
    let after = std::fs::read_to_string(out).expect("read the output");
    // The emitter's spelling of the entry: a flow sequence, broken after a comma past 80.
    assert!(
        after.contains("  m_Children: [{fileID: 1}, {fileID: 2}, {fileID: 3}, {fileID: 4}, {fileID: 5}, {fileID: 6},\n    {fileID: 7}, {fileID: 8}]\n"),
        "{after}"
    );
    assert!(after.ends_with("  m_Layer: 0\n"), "{after}");
    // What it wrote reads back as the value that was asked for.
    let got = json_of(&["get", out, "--field", "m_Children", "--json"]);
    assert_eq!(got["value"].as_array().map(Vec::len), Some(8));
}

#[test]
fn set_out_dash_puts_the_document_on_stdout_and_the_report_on_stderr() {
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let out = unity(&[
        "set",
        &source,
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "SomeName",
        "--out",
        "-",
    ]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("stdout is the document");
    assert_eq!(text.len(), before.len() + "SomeName".len() - "m_Name".len());
    assert_eq!(text.lines().count(), before.lines().count());
    assert!(text.contains("      propertyPath: SomeName\n"), "{text}");
    // The report is on stderr, so a pipe carries the file and nothing else.
    let report = String::from_utf8_lossy(&out.stderr);
    assert!(report.contains("wrote stdout"), "stderr: {report}");
    assert!(!text.contains("wrote stdout"), "{text}");
}

#[test]
fn set_refuses_json_with_stdout() {
    let source = fixture("2022/scene_prefab_instance.unity");
    let out = unity(&[
        "set",
        &source,
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "SomeName",
        "--out",
        "-",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(2), "a usage error");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).expect("stdout is the marker"),
        serde_json::json!({"error": "please read stderr"})
    );
    let err: Value = serde_json::from_slice(&out.stderr).expect("stderr is the error object");
    assert_eq!(err["error"]["kind"], "usage");
    assert_eq!(err["error"]["command"], "set");
    assert_eq!(err["error"]["hint"], "pass --out <file> or drop --json");
}

#[cfg(unix)]
#[test]
fn set_writes_a_named_pipe_in_one_pass() {
    let dir = temp_dir("set-fifo");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let fifo = dir.join("out.unity");
    use std::os::unix::fs::FileTypeExt;
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let reader = {
        let fifo = fifo.clone();
        std::thread::spawn(move || std::fs::read(&fifo))
    };
    let out = unity(&[
        "set",
        &source,
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "SomeName",
        "--out",
        fifo.to_str().expect("utf-8 path"),
    ]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(reader.join().expect("reader").expect("read the pipe"))
        .expect("utf-8 down the pipe");
    assert_eq!(text.len(), before.len() + "SomeName".len() - "m_Name".len());
    assert!(text.contains("      propertyPath: SomeName\n"), "{text}");
    assert_eq!(text.lines().count(), before.lines().count());
    // Nothing was left behind at the pipe's path: the bytes went down it.
    assert!(std::fs::metadata(&fifo)
        .expect("metadata")
        .file_type()
        .is_fifo());
}

/// The same-length, in-place edit writes ranges into the file that is already there, so the
/// inode does not change and no byte outside the edited value moves.
#[cfg(unix)]
#[test]
fn set_in_place_keeps_the_inode_when_the_edit_keeps_its_length() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("set-inode-partial");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let path = dir.join("asset.unity");
    std::fs::write(&path, &before).expect("write the copy");
    let inode_before = std::fs::metadata(&path).expect("metadata").ino();
    let report = json_of(&[
        "set",
        path.to_str().expect("utf-8 path"),
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "Abcdef",
        "--in-place",
        "--json",
    ]);
    assert_eq!(report["write"]["partial"], serde_json::json!(true));
    assert_eq!(report["write"]["unchanged"], Value::Null);
    let ranges = report["write"]["ranges"]
        .as_array()
        .expect("the ranges are an array");
    assert_eq!(ranges.len(), 1, "{ranges:?}");
    assert_eq!(
        report["write"]["bytesWritten"].as_u64(),
        Some("m_Name".len() as u64)
    );
    let inode_after = std::fs::metadata(&path).expect("metadata").ino();
    assert_eq!(
        inode_before, inode_after,
        "the file was rewritten, not edited"
    );
    let after = std::fs::read_to_string(&path).expect("read the file");
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after,
        before.replace("propertyPath: m_Name", "propertyPath: Abcdef"),
        "the edit touched bytes outside the value"
    );
}

/// A value with a new length cannot be spliced: the file is replaced whole, so the inode moves.
#[cfg(unix)]
#[test]
fn set_in_place_replaces_the_file_when_the_length_changes() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("set-inode-whole");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let path = dir.join("asset.unity");
    std::fs::write(&path, &before).expect("write the copy");
    let inode_before = std::fs::metadata(&path).expect("metadata").ino();
    let report = json_of(&[
        "set",
        path.to_str().expect("utf-8 path"),
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "SomeName",
        "--in-place",
        "--json",
    ]);
    assert_eq!(report["write"]["partial"], serde_json::json!(false));
    let inode_after = std::fs::metadata(&path).expect("metadata").ino();
    assert_ne!(inode_before, inode_after, "the file was not replaced");
    let after = std::fs::read_to_string(&path).expect("read the file");
    assert_eq!(after.len(), before.len() + 2);
    assert!(after.contains("      propertyPath: SomeName\n"), "{after}");
}

/// Whether `line` calls `print!`/`println!` (and not `eprint!`/`eprintln!`).
fn prints_to_stdout(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(at) = line[from..].find("print") {
        let start = from + at;
        let preceded_by_e = start > 0 && bytes[start - 1] == b'e';
        let rest = &line[start + "print".len()..];
        let call = rest.starts_with("!(") || rest.starts_with("ln!(");
        if call && !preceded_by_e {
            return true;
        }
        from = start + "print".len();
    }
    false
}

/// stdout carries data only, so no source file may print to it: the JSON writer is the one
/// place allowed to touch it.
#[test]
fn no_source_file_prints_to_stdout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source directory is readable") {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut offenders: Vec<String> = Vec::new();
    for file in files {
        // The JSON writer is the one module that may write to stdout.
        if file.file_name().is_some_and(|name| name == "output.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("the source file is readable");
        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("///") || trimmed.starts_with("//!")
            {
                continue;
            }
            if prints_to_stdout(line) {
                offenders.push(format!(
                    "{}:{}: {}",
                    file.display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "stdout is data only: move these to eprintln!:\n{}",
        offenders.join("\n")
    );
}

/// Setting the value the file already holds writes nothing at all: the file keeps its inode and
/// the report says so.
#[cfg(unix)]
#[test]
fn set_in_place_skips_a_write_that_would_change_nothing() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("set-inode-noop");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let path = dir.join("asset.unity");
    std::fs::write(&path, &before).expect("write the copy");
    let inode = std::fs::metadata(&path).expect("metadata").ino();
    let report = json_of(&[
        "set",
        path.to_str().expect("utf-8 path"),
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "m_Name",
        "--in-place",
        "--json",
    ]);
    assert_eq!(report["changed"], serde_json::json!(false));
    assert_eq!(report["write"]["unchanged"], serde_json::json!(true));
    assert_eq!(report["write"]["bytesWritten"].as_u64(), Some(0));
    assert_eq!(std::fs::metadata(&path).expect("metadata").ino(), inode);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read the file"),
        before
    );
}

/// Ranges are only spliced into the file they were measured against: a different `--out` is a
/// whole-file write even when the edit keeps its length.
#[test]
fn set_to_another_path_writes_the_whole_file() {
    let dir = temp_dir("set-out-whole");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixture("2022/scene_prefab_instance.unity");
    let before = std::fs::read_to_string(&source).expect("read the fixture");
    let input = dir.join("in.unity");
    std::fs::write(&input, &before).expect("write the copy");
    let out = dir.join("out.unity");
    let report = json_of(&[
        "set",
        input.to_str().expect("utf-8 path"),
        "--path-id",
        PREFAB_INSTANCE,
        "--field",
        "m_Modification/m_Modifications[0]/propertyPath",
        "--value",
        "Abcdef",
        "--out",
        out.to_str().expect("utf-8 path"),
        "--json",
    ]);
    assert_eq!(report["write"]["partial"], serde_json::json!(false));
    let written = std::fs::read_to_string(&out).expect("read the output");
    assert_eq!(
        report["write"]["bytesWritten"].as_u64(),
        Some(written.len() as u64)
    );
    assert_eq!(
        written,
        before.replace("propertyPath: m_Name", "propertyPath: Abcdef")
    );
    // The input is untouched: `--out` names another file.
    assert_eq!(std::fs::read_to_string(&input).expect("read"), before);
}

// ---- nested subcommands: `bundle write`, `bundle roundtrip`, `retarget check`, `yaml parse` ----

#[test]
fn the_old_hyphenated_subcommands_are_gone() {
    let meta = fixture("2019/mat_standard.mat.meta");
    let cases: [&[&str]; 4] = [
        &[
            "bundle-write",
            SAMPLE_B,
            "/tmp/unity-asset-cli-never.bundle",
        ],
        &["bundle-roundtrip", SAMPLE_B],
        &["retarget-check", SAMPLE_B, "--at", "2019.4"],
        &["yaml-parse", &meta],
    ];
    for args in cases {
        let out = unity(args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?} must not resolve to a subcommand"
        );
        assert!(out.stdout.is_empty(), "{args:?} wrote to stdout");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("unrecognized subcommand"), "stderr: {err}");
    }
}

#[test]
fn bundle_write_and_roundtrip_are_nested_under_bundle() {
    if !have_sample() {
        return;
    }
    let dir = temp_dir("bundle-write");
    std::fs::create_dir_all(&dir).expect("create dir");
    let written = dir.join("written.bundle");
    let repack = json_of(&[
        "bundle",
        "write",
        SAMPLE_B,
        written.to_str().expect("utf-8 path"),
        "--json",
    ]);
    assert!(!repack["nodes"].as_array().expect("nodes").is_empty());
    assert!(written.is_file(), "bundle write wrote no file");
    let round = json_of(&["bundle", "roundtrip", SAMPLE_B, "--json"]);
    assert_eq!(round["ok"], true);
    assert_eq!(round["idempotent"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn retarget_check_is_nested_under_retarget() {
    if !have_sample() {
        return;
    }
    let check = json_of(&["retarget", "check", SAMPLE_B, "--at", "2019.4", "--json"]);
    assert_eq!(check["at"], "2019.4");
    assert!(check["checked"].as_i64().expect("a count") > 0);
    assert!(check["problems"].as_array().is_some());
}

#[test]
fn the_error_envelope_names_the_nested_command() {
    // A text asset is not a bundle, so `bundle write` fails as an input failure.
    let out = unity(&[
        "bundle",
        "write",
        &fixture("2022/fixture_prefab.prefab"),
        "/tmp/unity-asset-cli-never.bundle",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"error":"please read stderr"}"#
    );
    let envelope: Value = serde_json::from_slice(&out.stderr).expect("one error object");
    assert_eq!(envelope["error"]["command"], "bundle write");
    assert_eq!(envelope["error"]["kind"], "input");
}

#[test]
fn yaml_parse_is_nested_under_yaml() {
    let parsed = json_of(&[
        "yaml",
        "parse",
        "--json",
        &fixture("2022/scene_prefab_instance.unity"),
    ]);
    assert_eq!(parsed["byteIdentical"], true);
    assert_eq!(parsed["documents"].as_array().expect("documents").len(), 18);
}

/// Read a text asset from standard input: `-` is any path, and an extension is what a pipe
/// cannot offer, so this also exercises the `%YAML` sniff.
#[test]
fn an_input_can_be_standard_input() {
    use std::io::Write;
    use std::process::Stdio;
    let text = std::fs::read(fixture("2022/scene_prefab_instance.unity")).expect("read fixture");
    let mut child = Command::new(env!("CARGO_BIN_EXE_unity-toolkit"))
        .args(["asset", "yaml", "parse", "--json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn unity");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(&text)
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait for unity");
    assert!(
        out.status.success(),
        "stdin input failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(parsed["byteIdentical"], true);
    assert_eq!(parsed["documents"].as_array().expect("documents").len(), 18);
}

/// A named pipe is a path like any other: the content is read to EOF, and the type is sniffed.
#[cfg(unix)]
#[test]
fn a_named_pipe_is_accepted_as_input() {
    let dir = temp_dir("fifo-input");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let fifo = dir.join("asset.piped");
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo");
    let text = std::fs::read(fixture("2022/scene_prefab_instance.unity")).expect("read fixture");
    let writer = {
        let fifo = fifo.clone();
        std::thread::spawn(move || std::fs::write(&fifo, text).expect("write the pipe"))
    };
    let parsed = json_of(&[
        "yaml",
        "parse",
        "--json",
        fifo.to_str().expect("utf-8 path"),
    ]);
    writer.join().expect("writer");
    assert_eq!(parsed["byteIdentical"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn package_keep_rejected_flag_exports_otherwise_rejected_objects() {
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../unity-asset/crates/unity-asset-retarget/tests/data/lz4/2022.bundle");
    if !bundle.is_file() {
        eprintln!("skipping: {} is missing", bundle.display());
        return;
    }
    let dir = temp_dir("package-keep-rejected");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let default_pkg = dir.join("default.unitypackage");
    let kept_pkg = dir.join("kept.unitypackage");

    let bundle_str = bundle.to_str().expect("utf-8 bundle path");
    let default_doc = json_of(&[
        "package",
        "--json",
        bundle_str,
        "--out",
        default_pkg.to_str().expect("utf-8"),
    ]);
    let kept_doc = json_of(&[
        "package",
        "--json",
        "--keep-rejected",
        bundle_str,
        "--out",
        kept_pkg.to_str().expect("utf-8"),
    ]);

    assert!(
        default_doc["totals"]["rejected"].as_u64().unwrap_or(0) > 0,
        "default package should reject unsupported objects"
    );
    assert_eq!(kept_doc["totals"]["rejected"].as_u64(), Some(0));
    assert_eq!(
        kept_doc["totals"]["objects"],
        default_doc["totals"]["objects"]
    );
    assert!(
        kept_doc["assets"]
            .as_array()
            .expect("assets")
            .iter()
            .any(|a| a["note"]
                .as_str()
                .is_some_and(|n| n.starts_with("kept raw:"))),
        "kept package should include raw assets with 'kept raw:' notes"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
