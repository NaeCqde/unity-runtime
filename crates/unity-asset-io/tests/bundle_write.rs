//! UnityFS writer on the real sample bundles (offline, read-only): decomposition equality,
//! value equality, idempotence, resource hashes, whole-file identity and the edit path.

use std::path::PathBuf;
use unity_asset_io::sha256::sha256_hex;
use unity_asset_io::{Bundle, Compression, Edit, Val, WriteOptions};

/// Where a sample bundle is, or `None` (with a note) when it is not installed.
fn sample(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from("/tmp/sm4task").join(name);
    if !p.exists() {
        eprintln!("skipping: {} is missing", p.display());
        return None;
    }
    Some(p)
}

fn open(name: &str) -> Option<Bundle> {
    Some(Bundle::open(sample(name)?).expect("open"))
}

fn opts(compression: Compression) -> WriteOptions {
    WriteOptions {
        compression,
        reuse_blocks: false,
        ..WriteOptions::default()
    }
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

/// Every object of every file reads back as an identical `Val`.
fn assert_same_values(a: &Bundle, b: &Bundle) -> usize {
    assert_eq!(a.files().len(), b.files().len());
    let mut n = 0;
    for (fa, fb) in a.files().iter().zip(b.files()) {
        assert_eq!(fa.objects().len(), fb.objects().len());
        for (oa, ob) in fa.objects().iter().zip(fb.objects()) {
            assert_eq!((oa.path_id, oa.class_id), (ob.path_id, ob.class_id));
            let (va, vb) = (
                fa.read_object(oa).expect("a"),
                fb.read_object(ob).expect("b"),
            );
            assert!(va.identical(&vb), "object {} differs", oa.path_id);
            n += 1;
        }
    }
    n
}

#[test]
fn sample_b_decomposition_values_and_idempotence_for_every_compression() {
    let Some(orig) = open("sample_b.bundle") else {
        return;
    };
    for mode in [Compression::Lz4, Compression::None, Compression::Lzma] {
        let options = opts(mode);
        let bytes = orig.to_bytes(&options).expect("write");
        let again = Bundle::from_bytes(&bytes).expect("re-read");
        assert_same_nodes(&orig, &again);
        assert_eq!(assert_same_values(&orig, &again), 3330, "{mode:?}");
        assert_eq!(
            again.blocks()[0].flags & 0x3F,
            mode.flag_bits() as u16,
            "{mode:?} block compression"
        );
        let twice = again.to_bytes(&options).expect("write twice");
        assert!(
            twice == bytes,
            "{mode:?}: repacking twice is not deterministic"
        );
    }
}

/// SHA-256 of the sample_b nodes as extracted by `unity-asset extract` from the original bundle.
const SAMPLE_B_NODES: [(&str, &str); 2] = [
    (
        "CAB-7235b637e8c8b024c84a8c53ab4665cc.resS",
        "735a6118754512e425d7a8d673009283bee67d41aaa2d1422fb87e0fc5c73d4a",
    ),
    (
        "CAB-7235b637e8c8b024c84a8c53ab4665cc.resource",
        "628ce3e51356821d93bfa53c3158c0acc8cabbba470df9b61a082695dcc44757",
    ),
];

#[test]
fn sample_b_resource_hashes_survive_a_repack() {
    let Some(orig) = open("sample_b.bundle") else {
        return;
    };
    let bytes = orig.to_bytes(&WriteOptions::default()).expect("write");
    let again = Bundle::from_bytes(&bytes).expect("re-read");
    for (path, sha) in SAMPLE_B_NODES {
        let a = orig.resource(path).expect("original resource");
        let b = again.resource(path).expect("repacked resource");
        assert_eq!(sha256_hex(a), sha, "{path} (original)");
        assert_eq!(sha256_hex(b), sha, "{path} (repacked)");
    }
}

#[test]
fn sample_a_repack_keeps_the_known_node_hashes() {
    let Some(orig) = open("sample_a.bundle") else {
        return;
    };
    let bytes = orig.to_bytes(&opts(Compression::Lz4)).expect("write");
    let again = Bundle::from_bytes(&bytes).expect("re-read");
    assert_same_nodes(&orig, &again);
    assert_eq!(assert_same_values(&orig, &again), 4919);
    let res = again
        .resource("CAB-89e4d721a0084989f4ed6a3a51713885.resS")
        .expect("resS");
    assert_eq!(
        sha256_hex(res),
        "ac3c86a4d815a079a938a5447b40572c102e5753af2f184c8d7de455db82d371"
    );
}

/// Unity's LZMA output is reused block by block, so an unchanged bundle is written back
/// exactly as it was read.
fn assert_whole_file_identical(name: &str) {
    let Some(path) = sample(name) else {
        return;
    };
    let raw = std::fs::read(&path).expect("read");
    let b = Bundle::from_bytes(&raw).expect("open");
    let out = b.to_bytes(&WriteOptions::like(&b)).expect("write");
    let first = out.iter().zip(&raw).position(|(x, y)| x != y);
    assert_eq!(first, None, "{name}: first differing byte");
    assert_eq!(out.len(), raw.len(), "{name}: length");
}

#[test]
fn unchanged_samples_repack_byte_identically() {
    assert_whole_file_identical("sample_b.bundle");
    assert_whole_file_identical("sample_a.bundle");
}

fn field_mut<'a>(val: &'a mut Val, name: &str) -> &'a mut Val {
    let Val::Obj(fields) = val else {
        panic!("not a struct")
    };
    &mut fields.iter_mut().find(|(n, _)| n == name).expect(name).1
}

/// Invert the first eight bytes of `m_IndexBuffer`; returns the buffer length.
fn flip_index_bytes(mesh: &mut Val) -> usize {
    match field_mut(mesh, "m_IndexBuffer") {
        Val::Bytes(v) | Val::Typeless(v) => {
            assert!(v.len() >= 8, "index buffer too short");
            for byte in v.iter_mut().take(8) {
                *byte ^= 0xFF;
            }
            v.len()
        }
        other => panic!("index buffer is {other:?}"),
    }
}

#[test]
fn edit_path_changes_a_name_and_a_mesh_buffer_and_nothing_else() {
    let Some(mut b) = open("sample_b.bundle") else {
        return;
    };
    let (file, go, mesh) = {
        let f = &b.files()[0];
        let go = f.objects().iter().find(|o| o.class_id == 1).expect("go");
        let mesh = f.objects().iter().find(|o| o.class_id == 43).expect("mesh");
        (0, go.path_id, mesh.path_id)
    };
    let f = &b.files()[file];
    let mut go_val = f.object(go).expect("go").read_val().expect("val");
    *field_mut(&mut go_val, "m_Name") = Val::Str("renamed by unity-asset".to_owned());
    let mut mesh_val = f.object(mesh).expect("mesh").read_val().expect("val");
    let old_len = flip_index_bytes(&mut mesh_val);
    let Some(orig) = open("sample_b.bundle") else {
        return;
    };
    b.edit(&[
        Edit::value(file, go, go_val),
        Edit::value(file, mesh, mesh_val),
    ])
    .expect("edit");
    let bytes = b.to_bytes(&WriteOptions::default()).expect("write");
    let after = Bundle::from_bytes(&bytes).expect("re-read");
    let (fa, fb) = (&orig.files()[0], &after.files()[0]);
    assert_eq!(fa.objects().len(), fb.objects().len());
    for (oa, ob) in fa.objects().iter().zip(fb.objects()) {
        let (va, vb) = (
            fa.read_object(oa).expect("a"),
            fb.read_object(ob).expect("b"),
        );
        if oa.path_id == go {
            let name = vb.get("m_Name").and_then(Val::as_str);
            assert_eq!(name, Some("renamed by unity-asset"));
        } else if oa.path_id == mesh {
            let mut expected = va.clone();
            assert_eq!(flip_index_bytes(&mut expected), old_len);
            assert!(
                expected.identical(&vb),
                "mesh differs beyond the index buffer"
            );
        } else {
            assert!(va.identical(&vb), "object {} changed", oa.path_id);
        }
    }
    assert!(fb.layout_issues().is_empty(), "{:?}", fb.layout_issues());
    for (x, y) in orig.nodes().iter().zip(after.nodes()).skip(1) {
        assert!(
            orig.node_bytes(x) == after.node_bytes(y),
            "{} changed",
            x.path
        );
    }
}
