//! The public API a CLI needs: path lookup, mutation, merge, and the deterministic write.

use std::io::Read;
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

#[test]
fn by_path_follows_add_remove_and_set_pathname() {
    let a = guid(0xaa);
    let b = guid(0xbb);
    let mut pkg = Package::new();
    pkg.add_asset(a, asset(a, "Assets/A.prefab", b"a")).unwrap();
    pkg.add_folder(b, "Assets/Folder").unwrap();

    assert_eq!(pkg.by_path().len(), 2);
    assert_eq!(
        pkg.get_by_path("Assets/A.prefab")
            .map(|e| e.pathname.as_str()),
        Some("Assets/A.prefab")
    );
    assert_eq!(
        pkg.get_by_path("Assets/Folder")
            .map(|e| e.asset_bytes.clone()),
        Some(None)
    );
    assert!(pkg.get_by_path("Assets/Missing").is_none());
    assert_eq!(pkg.folders().count(), 1);

    pkg.set_pathname(&a, "Assets/Moved/A.prefab").unwrap();
    assert!(pkg.get_by_path("Assets/A.prefab").is_none());
    assert!(pkg.get_by_path("Assets/Moved/A.prefab").is_some());
    assert_eq!(pkg.by_path().len(), 2);

    assert_eq!(
        pkg.remove(&a).map(|e| e.pathname),
        Some("Assets/Moved/A.prefab".to_owned())
    );
    assert!(pkg.get_by_path("Assets/Moved/A.prefab").is_none());
    assert_eq!(pkg.by_path().len(), 1);
    assert_eq!(pkg.remove(&a), None);
    assert_eq!(pkg.len(), 1);
}

#[test]
fn duplicate_pathname_lookup_is_order_independent() {
    let small = guid(0x01);
    let big = guid(0xff);
    let mut pkg = Package::new();
    pkg.add_asset(big, asset(big, "Assets/same.prefab", b"big"))
        .unwrap();
    pkg.add_asset(small, asset(small, "Assets/same.prefab", b"small"))
        .unwrap();
    assert_eq!(pkg.by_path().get("Assets/same.prefab"), Some(&small));
    assert_eq!(
        pkg.get_by_path("Assets/same.prefab")
            .unwrap()
            .asset_bytes
            .as_deref(),
        Some(b"small".as_slice())
    );
    assert!(
        pkg.problems()
            .iter()
            .any(|p| p.contains("duplicate pathname")),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn set_pathname_validates() {
    let a = guid(0xaa);
    let b = guid(0xbb);
    let mut pkg = Package::new();
    pkg.add_asset(a, asset(a, "Assets/A.prefab", b"a")).unwrap();
    pkg.add_asset(b, asset(b, "Assets/B.prefab", b"b")).unwrap();

    for bad in [
        "",
        "A.prefab",
        "Assets/",
        "Other/a.prefab",
        "Assets\\a.prefab",
        "Assets/a\r\n",
        "Assets//a.prefab",
        "Assets/./a.prefab",
        "Assets/../a.prefab",
        "Assets/dir/",
    ] {
        assert!(pkg.set_pathname(&a, bad).is_err(), "{bad:?} was accepted");
    }
    // A pathname another entry owns is rejected, the entry itself unchanged.
    assert!(pkg.set_pathname(&a, "Assets/B.prefab").is_err());
    assert_eq!(
        pkg.get_by_path("Assets/A.prefab")
            .map(|e| e.meta.text().to_owned()),
        Some(Meta::prefab(&a).text().to_owned())
    );
    // An unknown GUID is an error, not a panic.
    assert!(pkg.set_pathname(&guid(0xcc), "Assets/c.prefab").is_err());
    // Setting the path it already has is a no-op.
    pkg.set_pathname(&a, "Assets/A.prefab").unwrap();
    assert_eq!(pkg.len(), 2);
}

#[test]
fn merge_adds_only_the_new_guids() {
    let a = guid(0xaa);
    let b = guid(0xbb);
    let c = guid(0xcc);
    let mut here = Package::new();
    here.add_asset(a, asset(a, "Assets/a.prefab", b"a"))
        .unwrap();
    let mut there = Package::new();
    there
        .add_asset(a, asset(a, "Assets/a.prefab", b"a"))
        .unwrap();
    there
        .add_asset(b, asset(b, "Assets/b.prefab", b"b"))
        .unwrap();
    there.add_folder(c, "Assets/Folder").unwrap();

    let report = here.merge(&there).unwrap();
    assert_eq!(report.unchanged, vec![a]);
    assert_eq!(report.added, vec![b, c]);
    assert!(report.conflicts.is_empty(), "{:?}", report.conflicts);
    assert_eq!(here.len(), 3);
    assert!(here.get_by_path("Assets/Folder").is_some());
    assert_eq!(here.by_path().len(), 3);

    // Merging the same package again changes nothing.
    let again = here.merge(&there).unwrap();
    assert_eq!(again.unchanged, vec![a, b, c]);
    assert!(again.added.is_empty() && again.conflicts.is_empty());
    assert_eq!(here.len(), 3);
}

#[test]
fn merge_reports_conflicts_and_never_overwrites() {
    let a = guid(0xaa);
    let b = guid(0xbb);
    let mut here = Package::new();
    here.add_asset(a, asset(a, "Assets/a.prefab", b"mine"))
        .unwrap();
    here.add_asset(b, asset(b, "Assets/b.prefab", b"same"))
        .unwrap();
    let mut there = Package::new();
    there
        .add_asset(a, asset(a, "Assets/a.prefab", b"theirs"))
        .unwrap();
    there
        .add_asset(b, asset(b, "Assets/moved.prefab", b"same"))
        .unwrap();

    let report = here.merge(&there).unwrap();
    assert!(report.added.is_empty() && report.unchanged.is_empty());
    assert_eq!(report.conflicts.len(), 2, "{:?}", report.conflicts);
    let first = &report.conflicts[0];
    assert_eq!(first.guid, a);
    assert_eq!(first.pathname, "Assets/a.prefab");
    assert_eq!(first.reason, "asset bytes differ");
    let second = &report.conflicts[1];
    assert_eq!(second.guid, b);
    assert!(
        second.reason.contains("pathname differs"),
        "{}",
        second.reason
    );
    assert_eq!(
        here.get(&a).unwrap().asset_bytes.as_deref(),
        Some(b"mine".as_slice())
    );
    assert_eq!(here.get(&b).unwrap().pathname, "Assets/b.prefab");
    assert!(here.get_by_path("Assets/moved.prefab").is_none());
}

#[test]
fn output_is_byte_deterministic() {
    let a = guid(0xaa);
    let b = guid(0xbb);
    let mut forward = Package::new();
    forward
        .add_asset(a, asset(a, "Assets/a.prefab", b"a"))
        .unwrap();
    forward
        .add_asset(b, asset(b, "Assets/b.prefab", b"b"))
        .unwrap();
    let mut backward = Package::new();
    backward
        .add_asset(b, asset(b, "Assets/b.prefab", b"b"))
        .unwrap();
    backward
        .add_asset(a, asset(a, "Assets/a.prefab", b"a"))
        .unwrap();

    let bytes = forward.to_bytes().unwrap();
    assert_eq!(bytes, forward.to_bytes().unwrap());
    assert_eq!(bytes, backward.to_bytes().unwrap());
    // gzip: magic, no header flags (no name/comment), mtime 0.
    assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    assert_eq!(bytes[3], 0);
    assert_eq!(&bytes[4..8], &[0, 0, 0, 0]);
    // Reading and writing again keeps the bytes.
    let again = Package::from_bytes(&bytes).unwrap();
    assert_eq!(again.to_bytes().unwrap(), bytes);

    // Tar names are `guid` and `guid/<file>`: short enough for the ustar name field, which
    // is why a package never needs the prefix field.
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_end(&mut raw)
        .unwrap();
    let names = tar_names(&raw);
    assert!(names.len() >= 6, "{names:?}");
    for name in &names {
        assert!(name.len() <= 44, "long tar name {name:?}");
        let dir = name.split('/').next().unwrap_or_default();
        assert_eq!(
            dir.len(),
            32,
            "tar name {name:?} is not inside a GUID directory"
        );
    }
}

/// The names of a plain tar archive: 512-byte headers, data padded to 512, two zero blocks.
fn tar_names(raw: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    let mut pos = 0;
    while pos + 512 <= raw.len() && raw[pos..pos + 512].iter().any(|&b| b != 0) {
        let field = &raw[pos..pos + 100];
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        names.push(String::from_utf8(field[..end].to_vec()).unwrap());
        let size = &raw[pos + 124..pos + 136];
        let size = std::str::from_utf8(size)
            .unwrap()
            .trim_end_matches('\0')
            .trim();
        let size = usize::from_str_radix(size, 8).unwrap();
        pos += 512 + size.div_ceil(512) * 512;
    }
    names
}
