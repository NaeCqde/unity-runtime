//! The async entry points of the retarget: the same bundle, the same report and the same
//! refusals as the blocking ones.
#![cfg(feature = "async")]

mod common;

use common::fixture;
use std::fs;
use std::path::PathBuf;
use unity_asset_retarget::retarget::{self, Options};
use unity_asset_retarget::version::Version;

/// A fresh temporary directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unity-asset-retarget-async-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

#[tokio::test]
async fn retarget_async_writes_the_same_bundle_and_report() {
    let dir = temp_dir("retarget");
    let input = fixture("uncompressed", Version::V2019);
    let options = Options {
        to: Version::V2022,
        force: true,
    };
    // Both runs write the same path (in turn), so the report's `output` names the same file.
    let out = dir.join("out.bundle");
    let sync_report = retarget::retarget(&input, &out, &options).expect("the blocking run");
    let sync_bytes = fs::read(&out).expect("the blocking bytes");
    let async_report = unity_asset_retarget::retarget_async(&input, &out, &options)
        .await
        .expect("the async run");
    assert_eq!(
        sync_bytes,
        fs::read(&out).expect("the async bytes"),
        "the two runs wrote different bundles"
    );
    assert_eq!(
        sync_report.to_json(),
        async_report.to_json(),
        "the two runs reported differently"
    );

    // The async markdown is the blocking markdown.
    let sync_md = dir.join("sync.md");
    let async_md = dir.join("async.md");
    sync_report
        .write_markdown(&sync_md)
        .expect("blocking report");
    async_report
        .write_markdown_async(&async_md)
        .await
        .expect("async report");
    assert_eq!(
        fs::read(&sync_md).expect("blocking markdown"),
        fs::read(&async_md).expect("async markdown")
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn check_path_async_answers_like_the_blocking_check() {
    let sync = retarget::check_path(&fixture("lz4", Version::V2022), Version::V2022)
        .expect("the blocking check");
    let asynchronous =
        unity_asset_retarget::check_path_async(&fixture("lz4", Version::V2022), Version::V2022)
            .await
            .expect("the async check");
    assert_eq!(sync.to_json(), asynchronous.to_json());
}

#[tokio::test]
async fn write_output_async_keeps_the_guard() {
    let dir = temp_dir("guard");
    let input = fixture("uncompressed", Version::V2019);
    let output = dir.join("out.bundle");
    // The output must not be the input, whatever the paths look like.
    let refused = unity_asset_retarget::write_output_async(&input, &input, b"x", true).await;
    assert!(refused.is_err(), "writing onto the input must be refused");
    // A write that passes the guard lands the bytes unchanged.
    unity_asset_retarget::write_output_async(&input, &output, b"payload", true)
        .await
        .expect("the guarded write");
    assert_eq!(fs::read(&output).expect("written bytes"), b"payload");
    // Nothing but the output is left behind.
    let mut names: Vec<String> = fs::read_dir(&dir)
        .expect("the directory")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names, vec!["out.bundle".to_owned()]);
    std::fs::remove_dir_all(&dir).ok();
}
