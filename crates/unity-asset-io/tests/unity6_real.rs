//! A **real** Unity 6 bundle, trimmed to its metadata.
//!
//! Provenance (measured 2026-12-11): the source is `/Users/qwo/Downloads/HanaAvatar.vrca`,
//! 200.2 MiB — a UnityFS v8 container whose header says `5.x.x` / `6000.0.67f1-DWR`, with
//! 1820 storage blocks labelled LZ4, the block table at the end, and one SerializedFile of
//! 42 types and 5143 objects. The SerializedFile's own header says SerializedFile version
//! 22 and engine version `2022.3.22f1`: the asset file was serialized by a 2022.3 editor and
//! repacked into a 6000.0 container, which is what a Unity 6 `.vrca` pack looks like here.
//!
//! `examples/make_unity6_fixture.rs` re-writes that bundle with every object row and both
//! resource nodes dropped, which is `tests/data/unity6-hana-types.vrca` (106 KiB). What is
//! left is Unity 6 container + SerializedFile metadata: the 48-byte format-22 header, the
//! type table with the 42 real trees in their `Hash128 + u32 sized blob` payload, and no
//! object, mesh or texture bytes at all. No part of the avatar asset is in the fixture.
//!
//! Until this file existed the Unity 6 paths below had synthetic bytes only
//! (`tests/unity6.rs` says so in its header).

use unity_asset_io::{Bundle, WriteOptions};

/// The trimmed real bundle; see the file comment for where it comes from.
const FIXTURE: &[u8] = include_bytes!("data/unity6-hana-types.vrca");

/// Class ids the real SerializedFile declares, measured from its type table.
const CLASSES: &[i32] = &[
    1, 4, 21, 28, 43, 48, 74, 82, 83, 89, 90, 91, 95, 108, 114, 115, 137, 142, 198, 199, 319,
];

#[test]
fn real_unity6_container_header() {
    let bundle = Bundle::from_bytes(FIXTURE).expect("parse the trimmed real bundle");
    let header = bundle.header();
    assert_eq!(header.version, 8);
    assert_eq!(header.unity_version, "5.x.x");
    assert_eq!(header.unity_revision, "6000.0.67f1-DWR");
    assert_eq!(bundle.nodes().len(), 1);
    assert!(bundle.nodes()[0].is_serialized());
    assert!(bundle.files().len() == 1);
}

#[test]
fn real_unity6_serialized_header_and_type_trees() {
    let bundle = Bundle::from_bytes(FIXTURE).expect("parse the trimmed real bundle");
    let file = bundle.files().first().expect("one SerializedFile");
    assert_eq!(file.version(), 22);
    assert!(file.has_type_trees());
    assert_eq!(file.unity_version(), "2022.3.22f1");
    assert_eq!(file.target_platform(), 19);
    assert!(file.objects().is_empty());

    let types = file.types();
    assert_eq!(types.len(), 42, "the real type table size");
    let mut classes: Vec<i32> = types.iter().map(|t| t.class_id).collect();
    classes.sort_unstable();
    classes.dedup();
    assert_eq!(classes, CLASSES);

    // Every entry carries a stored tree blob (version 22: the old type hash followed by the
    // tree, no `mhtt` wrapper) and the blob parses into nodes.
    for t in types {
        assert!(!t.tree_bytes.is_empty(), "class {} has no tree", t.class_id);
        assert_ne!(t.old_type_hash, [0u8; 16], "class {}", t.class_id);
        let tree = t.tree.as_ref().expect("tree parsed while reading");
        assert!(
            !tree.nodes().is_empty(),
            "class {} has no nodes",
            t.class_id
        );
    }
}

#[test]
fn real_unity6_rewrite_is_stable() {
    let bundle = Bundle::from_bytes(FIXTURE).expect("parse the trimmed real bundle");
    let options = WriteOptions::like(&bundle);
    let first = bundle.to_bytes(&options).expect("write");
    let again = Bundle::from_bytes(&first).expect("re-read");
    let second = again.to_bytes(&options).expect("write again");
    assert_eq!(
        first, second,
        "metadata-only rewrites of the real type table stay byte-identical"
    );
    let header = again.header();
    assert_eq!(header.version, 8);
    assert_eq!(header.unity_revision, "6000.0.67f1-DWR");
}

#[test]
fn real_unity6_classes_round_trip_their_name() {
    let bundle = Bundle::from_bytes(FIXTURE).expect("parse the trimmed real bundle");
    let file = bundle.files().first().expect("one SerializedFile");
    for t in file.types() {
        let name = file.class_name(t.class_id);
        assert!(!name.is_empty());
        if t.class_id != 114 {
            assert_ne!(name, format!("class {}", t.class_id));
        }
    }
}
