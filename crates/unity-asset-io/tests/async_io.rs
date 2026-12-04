//! The async entry points of the bundle: the same bytes as the blocking ones, read and
//! written through the runtime, with the parse and the repack on the blocking pool.
#![cfg(feature = "async")]

use std::path::PathBuf;
use unity_asset_io::{Bundle, Edit, Val, WriteOptions};

/// Where a sample bundle is, or `None` (with a note) when it is not installed.
fn sample(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from("/tmp/sm4task").join(name);
    if !p.exists() {
        eprintln!("skipping: {} is missing", p.display());
        return None;
    }
    Some(p)
}

/// A fresh temporary directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unity-asset-io-async-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

/// Same node list (names, flags, sizes) and byte-identical node payloads.
fn assert_same_nodes(a: &Bundle, b: &Bundle) {
    assert_eq!(a.nodes().len(), b.nodes().len());
    for (x, y) in a.nodes().iter().zip(b.nodes()) {
        assert_eq!((&x.path, x.flags, x.size), (&y.path, y.flags, y.size));
        assert!(
            a.node_bytes(x) == b.node_bytes(y),
            "payload of {} differs",
            x.path
        );
    }
}

fn field_mut<'a>(val: &'a mut Val, name: &str) -> &'a mut Val {
    let Val::Obj(fields) = val else {
        panic!("not a struct")
    };
    &mut fields.iter_mut().find(|(n, _)| n == name).expect(name).1
}

#[tokio::test]
async fn open_and_write_async_keep_the_bytes() {
    let Some(path) = sample("reference_b.bundle") else {
        return;
    };
    let dir = temp_dir("roundtrip");
    let bundle = Bundle::open_async(&path).await.expect("open");
    let options = WriteOptions::like(&bundle);
    let out = dir.join("copy.bundle");
    bundle.write_async(&out, &options).await.expect("write");
    let again = Bundle::open_async(&out).await.expect("re-open");
    assert_same_nodes(&bundle, &again);
    // The async write is the blocking write: same options, same bytes.
    let sync_out = dir.join("sync.bundle");
    bundle.write(&sync_out, &options).expect("sync write");
    assert_eq!(
        std::fs::read(&out).expect("async bytes"),
        std::fs::read(&sync_out).expect("sync bytes")
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn edit_path_async_writes_the_edited_bundle() {
    let Some(source) = sample("sample_b.bundle") else {
        return;
    };
    let dir = temp_dir("edit");
    // A private copy: `edit_path_async` replaces the file it edits.
    let path = dir.join("edited.bundle");
    std::fs::copy(&source, &path).expect("the sample is copied");
    let bundle = Bundle::open_async(&path).await.expect("open");
    let (file, go) = {
        let f = &bundle.files()[0];
        let go = f.objects().iter().find(|o| o.class_id == 1).expect("go");
        (0, go.path_id)
    };
    let mut val = {
        let f = &bundle.files()[file];
        let o = f.objects().iter().find(|o| o.path_id == go).expect("go");
        f.read_object(o).expect("val")
    };
    *field_mut(&mut val, "m_Name") = Val::Str("renamed by the async path".to_owned());
    Bundle::edit_path_async(
        &path,
        &[Edit::value(file, go, val)],
        &WriteOptions::default(),
    )
    .await
    .expect("edit_path_async");
    let again = Bundle::open_async(&path).await.expect("re-open");
    let first = &again.files()[0];
    let object = first
        .objects()
        .iter()
        .find(|o| o.path_id == go)
        .expect("the object is still there");
    let name = first
        .read_object(object)
        .expect("read")
        .get("m_Name")
        .and_then(Val::as_str)
        .map(str::to_owned);
    assert_eq!(name.as_deref(), Some("renamed by the async path"));
    assert!(
        !path
            .with_file_name("edited.bundle.unity-asset-tmp")
            .exists(),
        "the temporary file is gone"
    );
    std::fs::remove_dir_all(&dir).ok();
}
