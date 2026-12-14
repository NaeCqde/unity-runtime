//! Deleting objects drops their rows and their bytes, and leaves the rest of the file readable.

use std::path::Path;
use unity_asset_io::{Bundle, Compression, WriteOptions};

/// A real fixture shared with the retarget tests.
fn fixture() -> Option<std::path::PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../unity-asset-retarget/tests/data/lz4/2022.bundle");
    path.exists().then_some(path)
}

#[test]
fn a_deleted_object_body_leaves_the_data_section() {
    let Some(path) = fixture() else {
        eprintln!("skipping: the 2022 fixture bundle is missing");
        return;
    };
    let mut bundle = Bundle::open(path).expect("open");
    let (path_id, body_len) = {
        let file = &bundle.files()[0];
        let object = file
            .objects()
            .iter()
            .max_by_key(|object| object.byte_size)
            .expect("an object");
        (object.path_id, object.byte_size as usize)
    };
    let original_len = bundle.files()[0].raw().len();

    let removed = bundle
        .delete_objects(&[(0, path_id)])
        .expect("delete the object");
    assert_eq!(removed, 1);

    let options = WriteOptions {
        compression: Compression::Lz4,
        block_size: 0,
        reuse_blocks: false,
        ..WriteOptions::default()
    };
    let bytes = bundle.to_bytes(&options).expect("write");
    let again = Bundle::from_bytes(&bytes).expect("read back");
    let file = &again.files()[0];
    assert!(file
        .objects()
        .iter()
        .all(|object| object.path_id != path_id));
    assert!(
        file.raw().len() + body_len <= original_len,
        "the deleted body ({body_len} B) is still in the data section: {} -> {}",
        original_len,
        file.raw().len()
    );
    assert!(
        file.layout_issues().is_empty(),
        "{:?}",
        file.layout_issues()
    );
}
