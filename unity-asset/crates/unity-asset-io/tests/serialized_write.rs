//! SerializedFile writer: `Val -> bytes -> Val` identity and whole-file round trips on the
//! real sample bundles (offline, read-only).

use std::path::PathBuf;
use unity_asset_io::{Bundle, ObjectEdit, SerializedFile, Val};

/// Where a sample bundle is, or `None` (with a note) when it is not installed.
fn sample(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from("/tmp/sm4task").join(name);
    if !p.exists() {
        eprintln!("skipping: {} is missing", p.display());
        return None;
    }
    Some(p)
}

/// Every object: `Val -> bytes -> Val` is strictly identical and the byte length is kept.
fn check_objects(name: &str, objects: usize) {
    let Some(path) = sample(name) else {
        return;
    };
    let b = Bundle::open(path).expect("open");
    let (mut total, mut length_diff, mut byte_diff) = (0, 0, 0);
    for f in b.files() {
        for o in f.objects() {
            total += 1;
            let orig = f.object_bytes(o).expect("bytes");
            let val = f.read_object(o).expect("read");
            let bytes = f.encode_object(o, &val).expect("encode");
            if bytes.len() != orig.len() {
                length_diff += 1;
            }
            if bytes != orig {
                byte_diff += 1;
            }
            let again = f.type_tree_of(o).expect("tree");
            let mut r = unity_asset_io::Reader::new(&bytes);
            let back = again.read_root(&mut r).expect("re-read");
            assert!(val.identical(&back), "{name}: object {} differs", o.path_id);
        }
    }
    assert_eq!(total, objects);
    assert_eq!(length_diff, 0, "{name}: objects whose length changed");
    assert_eq!(byte_diff, 0, "{name}: objects whose bytes changed");
}

#[test]
fn sample_b_objects_round_trip() {
    check_objects("sample_b.bundle", 3330);
}

#[test]
fn sample_a_objects_round_trip() {
    check_objects("sample_a.bundle", 4919);
}

fn check_file_identity(name: &str) {
    let Some(path) = sample(name) else {
        return;
    };
    let b = Bundle::open(path).expect("open");
    for f in b.files() {
        let out = f.to_bytes().expect("to_bytes");
        let orig = f.raw();
        let first = out.iter().zip(orig).position(|(a, b)| a != b);
        assert_eq!(first, None, "{name}: first differing byte");
        assert_eq!(out.len(), orig.len(), "{name}: length");
    }
}

#[test]
fn serialized_files_are_byte_identical_after_to_bytes() {
    check_file_identity("sample_b.bundle");
    check_file_identity("sample_a.bundle");
}

#[test]
fn same_size_edit_changes_only_that_object() {
    let Some(path) = sample("sample_b.bundle") else {
        return;
    };
    let b = Bundle::open(path).expect("open");
    let f = &b.files()[0];
    let go = f
        .objects()
        .iter()
        .find(|o| o.class_id == 1)
        .expect("a GameObject");
    let mut val = f.read_object(go).expect("read");
    let Some(Val::Obj(fields)) = Some(&mut val) else {
        panic!("not a struct")
    };
    let name = fields
        .iter_mut()
        .find(|(n, _)| n == "m_Name")
        .expect("m_Name");
    let old = name.1.as_str().expect("string").to_owned();
    name.1 = Val::Str(format!("{old}!"));
    let out = f
        .write_with(&[ObjectEdit {
            path_id: go.path_id,
            value: val,
        }])
        .expect("write");
    let g = SerializedFile::from_bytes("x", out).expect("parse");
    assert_eq!(g.objects().len(), f.objects().len());
    for (a, o) in f.objects().iter().zip(g.objects()) {
        let (x, y) = (f.read_object(a).expect("a"), g.read_object(o).expect("b"));
        if a.path_id == go.path_id {
            assert_eq!(
                y.get("m_Name").and_then(Val::as_str),
                Some(format!("{old}!").as_str())
            );
        } else {
            assert!(x.identical(&y), "object {} changed", a.path_id);
        }
    }
    assert!(g.layout_issues().is_empty(), "{:?}", g.layout_issues());
}
