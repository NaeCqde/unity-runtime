//! The async entry points of the package: the same archive and the same extracted layout as
//! the blocking ones, produced through the runtime.
#![cfg(feature = "async")]

use unity_asset_package::{AssetEntry, Guid, Meta, Package};

/// A GUID from one repeated byte, e.g. `0x0a` -> `0a0a...`.
fn guid(byte: u8) -> Guid {
    Guid::parse(&format!("{byte:02x}").repeat(16)).expect("test guid")
}

fn asset(guid: Guid, pathname: &str, bytes: &[u8]) -> AssetEntry {
    AssetEntry {
        asset_bytes: Some(bytes.to_vec()),
        meta: Meta::prefab(&guid),
        pathname: pathname.to_owned(),
        preview: None,
    }
}

/// A package with two assets and a folder, one of them with a preview image.
fn sample_package() -> Package {
    let mut pkg = Package::new();
    pkg.add_asset(guid(0xaa), asset(guid(0xaa), "Assets/A.prefab", b"a"))
        .expect("add A");
    pkg.add_asset(guid(0xbb), asset(guid(0xbb), "Assets/B.prefab", b"b"))
        .expect("add B");
    pkg.add_folder(guid(0xcc), "Assets/Folder")
        .expect("add folder");
    pkg
}

/// A fresh temporary directory for one test.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unity-asset-package-async-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

#[tokio::test]
async fn write_and_read_async_keep_the_archive() {
    let dir = temp_dir("archive");
    let pkg = sample_package();
    let path = dir.join("out.unitypackage");
    pkg.write_async(&path).await.expect("write");
    // The async write is the blocking write: same archive, same bytes.
    let sync_path = dir.join("sync.unitypackage");
    pkg.write(&sync_path).expect("sync write");
    assert_eq!(
        std::fs::read(&path).expect("async bytes"),
        std::fs::read(&sync_path).expect("sync bytes")
    );
    let again = Package::read_async(&path).await.expect("read");
    assert_eq!(again.len(), pkg.len());
    for (g, e) in pkg.entries() {
        let back = again.get(g).expect("the entry is there");
        assert_eq!(back.pathname, e.pathname);
        assert_eq!(back.asset_bytes, e.asset_bytes);
        assert_eq!(back.meta.text(), e.meta.text());
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn unpack_and_from_dir_async_agree_with_the_blocking_ones() {
    let dir = temp_dir("layout");
    let pkg = sample_package();
    let sync_dir = dir.join("sync");
    let async_dir = dir.join("async");
    pkg.unpack(&sync_dir).expect("sync unpack");
    pkg.unpack_async(&async_dir).await.expect("async unpack");

    // The layout is the same file for file and byte for byte.
    let list = |root: &std::path::Path| {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for (guid, _) in pkg.entries() {
            let d = root.join(guid.as_str());
            for name in ["asset", "asset.meta", "pathname", "preview.png"] {
                let p = d.join(name);
                if p.exists() {
                    files.push((
                        format!("{}/{name}", guid.as_str()),
                        std::fs::read(&p).expect("read back"),
                    ));
                }
            }
        }
        files.sort();
        files
    };
    assert_eq!(list(&sync_dir), list(&async_dir));

    let from_dir = Package::from_dir_async(&async_dir).await.expect("from_dir");
    assert_eq!(from_dir.len(), pkg.len());
    for (g, e) in pkg.entries() {
        let back = from_dir.get(g).expect("the entry is there");
        assert_eq!(back.pathname, e.pathname);
        assert_eq!(back.asset_bytes, e.asset_bytes);
    }
    std::fs::remove_dir_all(&dir).ok();
}
