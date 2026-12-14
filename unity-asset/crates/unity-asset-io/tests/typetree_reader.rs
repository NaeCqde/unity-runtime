//! Unit tests for the generic type-tree value reader, on hand-built trees and byte streams.

use unity_asset_io::typetree::META_FLAG_ALIGN;
use unity_asset_io::{Node, Reader, TypeTree, Val};

const ALIGN: i32 = META_FLAG_ALIGN;

/// Build a tree from `(level, type, name, meta_flag)` rows in pre-order.
fn tree(rows: &[(u8, &str, &str, i32)]) -> TypeTree {
    TypeTree::from_nodes(
        rows.iter()
            .map(|&(level, typ, name, flag)| Node::new(level, typ, name, flag))
            .collect(),
    )
}

fn i32le(v: i32) -> [u8; 4] {
    v.to_le_bytes()
}

/// Rows for `vector<elem>` named `name` at `level`, with the element node rows appended.
fn vector_rows<'a>(
    level: u8,
    name: &'a str,
    elem: &[(u8, &'a str, &'a str, i32)],
) -> Vec<(u8, &'a str, &'a str, i32)> {
    let mut rows = vec![
        (level, "vector", name, 0),
        (level + 1, "Array", "Array", ALIGN),
        (level + 2, "int", "size", 0),
    ];
    rows.extend_from_slice(elem);
    rows
}

fn read(t: &TypeTree, bytes: &[u8]) -> (Val, usize) {
    let mut r = Reader::new(bytes);
    let v = t.read_root(&mut r).expect("tree must read");
    (v, r.remaining())
}

#[test]
fn string_is_length_prefixed_and_aligned() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "string", "m_Name", ALIGN),
        (2, "Array", "Array", ALIGN),
        (3, "int", "size", 0),
        (3, "char", "data", 0),
        (1, "int", "m_After", 0),
    ]);
    let mut b = Vec::new();
    b.extend(i32le(5));
    b.extend(b"hello");
    b.extend([0, 0, 0]); // pad to 4
    b.extend(i32le(77));
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    assert_eq!(v.get("m_Name").and_then(Val::as_str), Some("hello"));
    assert_eq!(v.get("m_After").and_then(Val::as_i64), Some(77));
}

#[test]
fn vector_of_ints() {
    let mut rows = vec![(0, "Base", "Base", 0)];
    rows.extend(vector_rows(1, "m_Items", &[(3, "int", "data", 0)]));
    let t = tree(&rows);
    let mut b = Vec::new();
    for x in [3, 10, 20, 30] {
        b.extend(i32le(x));
    }
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    let items = v.get("m_Items").and_then(Val::as_arr).expect("array");
    let got: Vec<i64> = items.iter().filter_map(Val::as_i64).collect();
    assert_eq!(got, [10, 20, 30]);
}

#[test]
fn typed_data_is_raw_bytes_with_alignment() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "TypelessData", "m_Image", ALIGN),
        (2, "int", "size", 0),
        (2, "UInt8", "data", 0),
        (1, "int", "m_After", 0),
    ]);
    let mut b = Vec::new();
    b.extend(i32le(3));
    b.extend([1, 2, 3, 0]); // 3 bytes + 1 pad
    b.extend(i32le(9));
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    assert_eq!(
        v.get("m_Image").and_then(Val::as_bytes),
        Some(&[1u8, 2, 3][..])
    );
    assert_eq!(v.get("m_After").and_then(Val::as_i64), Some(9));
}

#[test]
fn pptr_pair() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "PPtr<Mesh>", "m_Mesh", 0),
        (2, "int", "m_FileID", 0),
        (2, "SInt64", "m_PathID", 0),
    ]);
    let mut b = Vec::new();
    b.extend(i32le(2));
    b.extend((-123_456_789_012i64).to_le_bytes());
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    assert_eq!(
        v.get("m_Mesh").and_then(Val::pptr),
        Some((2, -123_456_789_012))
    );
}

#[test]
fn offset_ptr_wraps_a_struct() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "OffsetPtr", "m_Blob", 0),
        (2, "Blob", "data", 0),
        (3, "unsigned int", "m_Version", 0),
        (3, "float", "m_Scale", 0),
    ]);
    let mut b = Vec::new();
    b.extend(7u32.to_le_bytes());
    b.extend(1.5f32.to_le_bytes());
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    let data = v.dig(&["m_Blob", "data"]).expect("nested data");
    assert_eq!(data.get("m_Version").and_then(Val::as_u32), Some(7));
    assert_eq!(data.get("m_Scale").and_then(Val::as_f32), Some(1.5));
}

#[test]
fn array_of_structs() {
    let mut rows = vec![(0, "Base", "Base", 0)];
    rows.extend(vector_rows(
        1,
        "m_Pairs",
        &[
            (3, "pair", "data", 0),
            (4, "int", "first", 0),
            (4, "float", "second", 0),
        ],
    ));
    let t = tree(&rows);
    let mut b = Vec::new();
    b.extend(i32le(2));
    for (a, f) in [(1i32, 0.5f32), (2, 2.5)] {
        b.extend(i32le(a));
        b.extend(f.to_le_bytes());
    }
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    let pairs = v.get("m_Pairs").and_then(Val::as_arr).expect("array");
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[1].get("first").and_then(Val::as_i64), Some(2));
    assert_eq!(pairs[1].get("second").and_then(Val::as_f32), Some(2.5));
}

#[test]
fn k_align_bytes_pads_after_a_small_value() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "bool", "m_Flag", ALIGN),
        (1, "bool", "m_Packed", 0),
        (1, "int", "m_Next", 0),
    ]);
    // m_Flag (1) + 3 pad, m_Packed (1, no pad), then m_Next directly after.
    let b = [1, 0, 0, 0, 1, 9, 0, 0, 0];
    let (v, left) = read(&t, &b);
    assert_eq!(left, 0);
    assert_eq!(v.get("m_Flag").and_then(Val::as_bool), Some(true));
    assert_eq!(v.get("m_Packed").and_then(Val::as_bool), Some(true));
    assert_eq!(v.get("m_Next").and_then(Val::as_i64), Some(9));
}

#[test]
fn truncated_input_is_an_error_not_a_panic() {
    let t = tree(&[
        (0, "Base", "Base", 0),
        (1, "string", "m_Name", ALIGN),
        (2, "Array", "Array", ALIGN),
        (3, "int", "size", 0),
        (3, "char", "data", 0),
    ]);
    let mut b = Vec::new();
    b.extend(i32le(50));
    b.extend(b"short");
    assert!(t.read_root(&mut Reader::new(&b)).is_err());
}
