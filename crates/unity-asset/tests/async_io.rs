//! The async entry points of a text asset: the same bytes as the blocking ones, read and
//! written through the runtime.
#![cfg(feature = "async")]

use std::path::{Path, PathBuf};
use unity_asset::TextAsset;

/// A fixture written by Unity, relative to `tests/data`.
fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(rel)
}

/// A fresh temporary directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unity-asset-async-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

#[tokio::test]
async fn read_and_write_async_keep_the_bytes() {
    let dir = temp_dir("roundtrip");
    for rel in [
        "2022/scene_prefab_instance.unity",
        "2019/fixture_prefab.prefab",
    ] {
        let source = data(rel);
        let expected = std::fs::read(&source).expect("the fixture is readable");
        let asset = TextAsset::read_async(&source).await.expect("read");
        let blocking = TextAsset::read(&source).expect("blocking read");
        assert_eq!(
            asset.documents().len(),
            blocking.documents().len(),
            "{rel}: document count"
        );
        assert_eq!(asset.to_text(), blocking.to_text(), "{rel}: written text");

        let out = dir.join(rel.replace('/', "_"));
        asset.write_async(&out).await.expect("write");
        assert_eq!(
            std::fs::read(&out).expect("written bytes"),
            expected,
            "{rel}: file bytes"
        );
        // The async write is the blocking write: same bytes.
        let sync_out = dir.join(format!("{}.sync", rel.replace('/', "_")));
        asset.write(&sync_out).expect("blocking write");
        assert_eq!(
            std::fs::read(&out).expect("async bytes"),
            std::fs::read(&sync_out).expect("sync bytes"),
            "{rel}: the two writes differ"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}
