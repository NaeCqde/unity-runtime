//! Unity 6000.0 retargeting, against the **real** Unity 6 container in
//! `crates/unity-asset-io/tests/data/unity6-hana-types.vrca`.
//!
//! That fixture is a real 200.2 MiB `.vrca` (UnityFS v8, header `6000.0.67f1-DWR`, 42 types,
//! 5143 objects) with every object and resource node dropped by
//! `crates/unity-asset-io/examples/make_unity6_fixture.rs`; what is left is the container
//! header, the SerializedFile header and the 42 type trees the editor wrote. Its
//! SerializedFile header itself says `2022.3.22f1`, which is why these tests separate the
//! two halves of the 6000.0 step: the container (provable from the file) and the engine
//! string (a rewrite, reported as a mismatch by `check`).

use std::path::{Path, PathBuf};
use unity_asset_io::Bundle;
use unity_asset_retarget::check::check;
use unity_asset_retarget::trees;
use unity_asset_retarget::version::{Step, Version};

fn real_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../unity-asset-io/tests/data/unity6-hana-types.vrca")
}

fn real() -> Bundle {
    Bundle::open(real_fixture()).expect("the real Unity 6 fixture opens")
}

#[test]
fn real_unity6_type_trees_match_the_committed_snapshot() {
    let bundle = real();
    let file = bundle.files().first().expect("one SerializedFile");
    let mut compared = 0;
    for t in file.types() {
        // A `MonoBehaviour` tree belongs to a script, which is why no snapshot is kept.
        let Some(snapshot) = trees::snapshot(Version::V6000, t.class_id) else {
            continue;
        };
        assert_eq!(
            t.old_type_hash, snapshot.old_type_hash,
            "class {}: the real tree and data/trees/6000 disagree",
            t.class_id
        );
        compared += 1;
    }
    assert!(compared >= 20, "only {compared} classes compared");
}

#[test]
fn real_unity6_bundle_is_a_six_thousand_container() {
    let bundle = real();
    let header = bundle.header();
    assert_eq!(header.version, Version::V6000.bundle_format());
    assert_eq!(header.unity_revision, "6000.0.67f1-DWR");
}

#[test]
fn six_thousand_check_reports_the_engine_string_only() {
    let bundle = real();
    let summary = check(&bundle, Version::V6000);
    assert!(!summary.verified());
    // Nothing is unknown: the fixture has no objects, and every type has a measured tree.
    assert!(summary.unknown.is_empty(), "{:?}", summary.unknown);
    let text: Vec<String> = summary
        .problems
        .iter()
        .map(|p| format!("{} {}", p.class, p.problem))
        .collect();
    assert!(
        text.iter()
            .all(|p| p.contains("unityVersion") || p.contains("0x200")),
        "{text:?}"
    );
}

#[test]
fn six_thousand_is_one_step_from_2022() {
    assert_eq!(
        Step::between(Version::V2022, Version::V6000).ok(),
        Some(Step::Up6)
    );
    assert_eq!(
        Step::between(Version::V6000, Version::V2022).ok(),
        Some(Step::Down6)
    );
    // 2019.4 and 6000.0 are two steps apart and are refused rather than guessed.
    assert!(Step::between(Version::V2019, Version::V6000).is_err());
    assert!(Version::parse("6000.0").is_ok());
    assert!(Version::parse("6000.1").is_err());
}

#[test]
fn six_thousand_target_is_reported_for_every_class_without_a_tree() {
    let bundle = real();
    let file = bundle.files().first().expect("one SerializedFile");
    for t in file.types() {
        let known = unity_asset_retarget::rules::unity6::delta(t.class_id).is_some();
        assert_eq!(
            known,
            trees::snapshot(Version::V6000, t.class_id).is_some()
                || unity_asset_retarget::rules::unconvertible(t.class_id).is_some(),
            "class {}: delta and tree disagree",
            t.class_id
        );
    }
}
