//! The input bundle is read only: these tests hold the retarget pipeline to that promise.
//!
//! `unity-asset retarget` may only ever create a *new* file. The input must come out of a run
//! byte for byte identical with its modification time untouched, an output path equal to
//! the input must be refused even with `--force`, an existing output is only replaced with
//! `--force`, and `retarget-check` must not write at all.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unity_asset_io::sha256::sha256_hex;
use unity_asset_retarget::retarget::{self, Options};
use unity_asset_retarget::version::Version;

/// A file name plus its sha256 hex and modification time.
struct Snapshot {
    hash: String,
    modified: Option<SystemTime>,
}

fn snapshot(path: &Path) -> Snapshot {
    let bytes = fs::read(path).expect("the file is readable");
    Snapshot {
        hash: sha256_hex(&bytes),
        modified: fs::metadata(path).expect("metadata").modified().ok(),
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unity-asset-retarget-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

/// A private copy of the 2019 fixture, so a test can never touch `tests/data`.
fn copy_in(dir: &Path, version: Version) -> PathBuf {
    let src = common::fixture("uncompressed", version);
    let dst = dir.join("in.bundle");
    fs::copy(&src, &dst).expect("the fixture is copied");
    dst
}

#[test]
fn the_input_is_never_modified() {
    let dir = temp_dir("readonly");
    let input = copy_in(&dir, Version::V2019);
    let before = snapshot(&input);
    let output = dir.join("out.bundle");
    let report = retarget::retarget(
        &input,
        &output,
        &Options {
            to: Version::V2022,
            force: false,
        },
    )
    .expect("the 2019 fixture converts");
    let after = snapshot(&input);
    assert_eq!(
        before.hash,
        after.hash,
        "the input bytes changed: {}",
        input.display()
    );
    assert_eq!(
        before.modified,
        after.modified,
        "the input mtime changed: {}",
        input.display()
    );
    assert!(output.exists(), "the output was not written");
    assert_eq!(report.input, input.display().to_string());
    assert_ne!(
        before.hash,
        snapshot(&output).hash,
        "the output must be a converted bundle, not a copy of the input"
    );
    fs::remove_dir_all(&dir).expect("the temporary directory is removed");
}

#[test]
fn the_input_is_never_modified_downwards_either() {
    let dir = temp_dir("readonly-down");
    let input = copy_in(&dir, Version::V2022);
    let before = snapshot(&input);
    let output = dir.join("out.bundle");
    retarget::retarget(
        &input,
        &output,
        &Options {
            to: Version::V2019,
            force: false,
        },
    )
    .expect("the 2022 fixture converts");
    let after = snapshot(&input);
    assert_eq!(before.hash, after.hash);
    assert_eq!(before.modified, after.modified);
    fs::remove_dir_all(&dir).expect("the temporary directory is removed");
}

#[test]
fn an_output_path_equal_to_the_input_is_refused_even_with_force() {
    let dir = temp_dir("inplace");
    let input = copy_in(&dir, Version::V2022);
    let before = snapshot(&input);
    for force in [false, true] {
        let err = retarget::retarget(
            &input,
            &input,
            &Options {
                to: Version::V2019,
                force,
            },
        )
        .expect_err("in-place conversion must fail");
        let text = err.to_string();
        assert!(
            text.contains("same file") || text.contains("input"),
            "unexpected message: {text}"
        );
    }
    let after = snapshot(&input);
    assert_eq!(before.hash, after.hash, "the input was rewritten in place");
    assert_eq!(before.modified, after.modified);
    // A second spelling of the same path is refused as well.
    let alias = dir.join(".").join("in.bundle");
    retarget::retarget(
        &input,
        &alias,
        &Options {
            to: Version::V2019,
            force: true,
        },
    )
    .expect_err("a disguised in-place conversion must fail");
    assert_eq!(before.hash, snapshot(&input).hash);
    fs::remove_dir_all(&dir).expect("the temporary directory is removed");
}

#[test]
fn an_existing_output_needs_force() {
    let dir = temp_dir("exists");
    let input = copy_in(&dir, Version::V2019);
    let output = dir.join("out.bundle");
    fs::write(&output, b"keep me").expect("the placeholder is written");
    let err = retarget::retarget(
        &input,
        &output,
        &Options {
            to: Version::V2022,
            force: false,
        },
    )
    .expect_err("an existing output must be refused without --force");
    assert!(err.to_string().contains("--force"), "{err}");
    assert_eq!(fs::read(&output).expect("readable"), b"keep me");
    retarget::retarget(
        &input,
        &output,
        &Options {
            to: Version::V2022,
            force: true,
        },
    )
    .expect("--force replaces the output");
    assert_ne!(fs::read(&output).expect("readable"), b"keep me");
    fs::remove_dir_all(&dir).expect("the temporary directory is removed");
}

#[test]
fn check_never_writes() {
    let dir = temp_dir("check");
    let input = copy_in(&dir, Version::V2022);
    let before = snapshot(&input);
    let summary = retarget::check_path(&input, Version::V2019).expect("the check runs");
    assert!(!summary.ok, "a 2022 bundle must not match 2019.4");
    let summary = retarget::check_path(&input, Version::V2022).expect("the check runs");
    assert!(summary.ok, "a 2022 bundle matches 2022.3: {:#?}", summary);
    let after = snapshot(&input);
    assert_eq!(before.hash, after.hash);
    assert_eq!(before.modified, after.modified);
    fs::remove_dir_all(&dir).expect("the temporary directory is removed");
}

/// Guard against a second write path creeping in: only the two functions that create a
/// result may open a file for writing, and neither may touch the input path.
#[test]
fn only_the_output_writers_open_a_file_for_writing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .to_path_buf();
    let mut offenders: Vec<String> = Vec::new();
    for entry in [
        "unity-asset-retarget/src",
        "../../crates/unity-toolkit-cli/src/asset/cmd",
    ] {
        let dir = root.join(entry);
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("the source directory is readable")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "rs"))
            .collect();
        files.sort();
        for file in files {
            let name = file
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_owned();
            let text = fs::read_to_string(&file).expect("the source file is readable");
            for (number, line) in text.lines().enumerate() {
                let writes = [
                    "File::create",
                    "OpenOptions",
                    "remove_file",
                    "rename(",
                    "set_len",
                ]
                .iter()
                .any(|needle| line.contains(needle));
                if !writes {
                    continue;
                }
                let allowed = (entry == "unity-asset-retarget/src"
                    && (name == "retarget.rs"
                        || name == "report.rs"
                        || (name == "retarget_async.rs" && cfg!(feature = "async"))))
                    || (entry == "../../crates/unity-toolkit-cli/src/asset/cmd"
                        && (name == "retarget.rs" || name == "retarget_check.rs"));
                if !allowed {
                    offenders.push(format!(
                        "{}:{}: {}",
                        file.display(),
                        number + 1,
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "unexpected write calls (move them next to `retarget::write_output`):\n{}",
        offenders.join("\n")
    );
}
