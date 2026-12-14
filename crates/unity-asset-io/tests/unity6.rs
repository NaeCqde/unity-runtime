//! Unity 6 (6000.0) format handling, on synthetic bytes.
//!
//! No Unity 6000.0.67f1 editor is installed on this machine, so there is no exported bundle
//! to round-trip here: these tests pin the layout that changed, built by hand from the
//! sources recorded in `crates/unity-asset-io/src/version.rs`. A real sample, when one is available,
//! belongs in `tests/samples.rs`-style tests that skip when the file is missing.

use unity_asset_io::{Bundle, SerializedFile, WriteOptions};

/// A little-endian serializer for the synthetic metadata sections.
#[derive(Default)]
struct Le(Vec<u8>);

impl Le {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn cstr(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
        self.0.push(0);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn be_u32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be_i32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be_i64(v: i64) -> [u8; 8] {
    v.to_be_bytes()
}

/// A SerializedFile header for version 22+ (48 bytes) followed by `metadata`.
fn serialized_file(version: i32, metadata: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&be_u32(0)); // metadata size (patched)
    out.extend_from_slice(&be_u32(0)); // file size (unused for 22+)
    out.extend_from_slice(&be_i32(version));
    out.extend_from_slice(&be_u32(0)); // data offset (unused for 22+)
    out.push(0); // little endian
    out.extend_from_slice(&[0; 3]); // reserved
    out.extend_from_slice(&be_u32(0)); // metadata size (patched)
    out.extend_from_slice(&be_i64(0)); // file size (patched)
    out.extend_from_slice(&be_i64(0)); // data offset (patched)
    out.extend_from_slice(&[0; 8]); // unknown
    assert_eq!(out.len(), 48);
    out.extend_from_slice(metadata);
    while out.len() % 16 != 0 {
        out.push(0);
    }
    let metadata_size = (out.len() - 48) as u32;
    let total = out.len() as i64;
    // Bytes 0..4 (the version-21 metadata size) stay zero: version 22+ carries the size in
    // the extended header and Unity leaves the legacy field empty.
    out[20..24].copy_from_slice(&be_u32(metadata_size));
    out[24..32].copy_from_slice(&be_i64(total));
    out[32..40].copy_from_slice(&be_i64(total)); // data offset: no objects
    out
}

/// A one-node type-tree blob (`GameObject Base`), the shape a version 19+ blob has.
fn type_tree_blob() -> Vec<u8> {
    let strings = b"GameObject\0Base\0";
    let mut out = Vec::new();
    out.extend_from_slice(&1i32.to_le_bytes()); // node count
    out.extend_from_slice(&(strings.len() as i32).to_le_bytes());
    // m_Version h, m_Level B, m_TypeFlags B, type offset I, name offset I,
    // byte size i, index i, meta flag i, ref type hash Q
    out.extend_from_slice(&1u16.to_le_bytes());
    out.push(0); // level
    out.push(0); // type flags
    out.extend_from_slice(&0u32.to_le_bytes()); // type str offset
    out.extend_from_slice(&11u32.to_le_bytes()); // name str offset
    out.extend_from_slice(&0x10i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes()); // ref type hash
    out.extend_from_slice(strings);
    out
}

/// The `"mhtt"` payload a version 23+ entry stores: magic, blob version, blob, ref hashes.
fn mhtt_payload(blob_version: i32, ref_hashes: &[[u8; 16]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"mhtt");
    out.extend_from_slice(&blob_version.to_le_bytes());
    out.extend_from_slice(&type_tree_blob());
    out.extend_from_slice(&(ref_hashes.len() as u32).to_le_bytes());
    for h in ref_hashes {
        out.extend_from_slice(h);
    }
    out
}

/// Unity 6 metadata with one type (carrying a type tree) and one shared subtree.
fn unity_6_metadata() -> Vec<u8> {
    let payload = mhtt_payload(19, &[]);
    let shared_hash = [0x5A; 16];
    let shared_payload = mhtt_payload(19, &[]);
    let mut m = Le::default();
    m.cstr("6000.0.67f1");
    m.i32(19); // target platform: StandaloneWindows64
    m.u8(1); // enable type tree
    m.i32(1); // one type
    m.i32(1); // class id: GameObject
    m.u8(0); // is stripped
    m.i16(0); // script type index
    m.bytes(&[0; 16]); // old type hash
    m.bytes(&[0x11; 16]); // tree content hash (version 23+)
    m.u32(payload.len() as u32);
    m.bytes(&payload);
    m.i32(0); // type dependencies
    m.i32(0); // objects
    m.i32(0); // scripts
    m.i32(0); // externals
    m.i32(0); // reference types
    m.i32(1); // shared subtrees (version 26)
    m.bytes(&shared_hash);
    m.u32(shared_payload.len() as u32);
    m.bytes(&shared_payload);
    m.cstr(""); // user information
    m.0
}

#[test]
fn a_version_26_file_keeps_its_shared_subtree_table() {
    let bytes = serialized_file(26, &unity_6_metadata());
    let file = SerializedFile::from_bytes("CAB-unity6", bytes.clone()).expect("parse");
    assert_eq!(file.version(), 26);
    assert_eq!(file.unity_version(), "6000.0.67f1");
    assert_eq!(file.types().len(), 1);
    assert_eq!(file.types()[0].tree_hash, [0x11; 16]);
    assert_eq!(file.types()[0].tree_bytes, mhtt_payload(19, &[]));
    let tree = file.types()[0].tree.as_ref().expect("type tree parsed");
    assert_eq!(tree.nodes().len(), 1);
    assert_eq!(tree.nodes()[0].name, "Base");
    assert_eq!(tree.nodes()[0].typ, "GameObject");
    assert_eq!(file.shared_subtrees().len(), 1);
    assert_eq!(file.shared_subtrees()[0].hash, [0x5A; 16]);
    assert_eq!(file.shared_subtrees()[0].bytes, mhtt_payload(19, &[]));
    // The writer must reproduce the file it read, table included.
    assert_eq!(file.to_bytes().expect("write"), bytes);
}

#[test]
fn a_version_26_file_without_type_trees_round_trips() {
    let mut m = Le::default();
    m.cstr("6000.0.67f1");
    m.i32(19);
    m.u8(0); // no type trees
    m.i32(0); // types
    m.i32(0); // objects
    m.i32(0); // scripts
    m.i32(0); // externals
    m.i32(0); // reference types
    m.i32(0); // shared subtrees
    m.cstr("");
    let bytes = serialized_file(26, &m.0);
    let file = SerializedFile::from_bytes("CAB-unity6-plain", bytes.clone()).expect("parse");
    assert_eq!(file.version(), 26);
    assert!(file.shared_subtrees().is_empty());
    assert_eq!(file.to_bytes().expect("write"), bytes);
}

#[test]
fn a_version_22_file_is_unaffected() {
    // The same metadata layout as 2019-2022: no hash + size before the tree, no shared
    // subtrees. Guards the backward compatibility of the version branches.
    let blob = type_tree_blob();
    let mut m = Le::default();
    m.cstr("2022.3.22f1");
    m.i32(19);
    m.u8(1);
    m.i32(1); // one type
    m.i32(1);
    m.u8(0);
    m.i16(0);
    m.bytes(&[0; 16]);
    m.bytes(&blob); // bare blob, no hash and no size
    m.i32(0); // dependencies
    m.i32(0); // objects
    m.i32(0); // scripts
    m.i32(0); // externals
    m.i32(0); // reference types
    m.cstr("");
    let bytes = serialized_file(22, &m.0);
    let file = SerializedFile::from_bytes("CAB-2022", bytes.clone()).expect("parse");
    assert_eq!(file.version(), 22);
    assert_eq!(file.types()[0].tree_bytes, blob);
    assert!(file.types()[0].tree_hash == [0; 16]);
    assert!(file.shared_subtrees().is_empty());
    assert_eq!(file.to_bytes().expect("write"), bytes);
}

/// A minimal UnityFS bundle: one stored block, one resource node.
///
/// `block_offset` is what the block table records; the bytes before it are padding that a
/// sequential reader would mistake for data.
fn unityfs(version: u32, block_offset: u64) -> Vec<u8> {
    let data = b"unity-6-resource";
    let mut info = Vec::new();
    info.extend_from_slice(&[0; 16]); // stream hash
    info.extend_from_slice(&be_i32(1)); // one block
    info.extend_from_slice(&be_u32(data.len() as u32));
    info.extend_from_slice(&be_u32(data.len() as u32));
    info.extend_from_slice(&0u16.to_be_bytes()); // stored
    if version >= 9 {
        info.extend_from_slice(&block_offset.to_be_bytes());
    }
    info.extend_from_slice(&be_i32(1)); // one node
    info.extend_from_slice(&be_i64(0)); // offset in the stream
    info.extend_from_slice(&be_i64(data.len() as i64));
    info.extend_from_slice(&be_u32(0)); // node flags: a loose resource, not a SerializedFile
    info.extend_from_slice(b"CAB-unity6.resS\0");

    let mut out = Vec::new();
    out.extend_from_slice(b"UnityFS\0");
    out.extend_from_slice(&be_u32(version));
    out.extend_from_slice(b"5.x.x\0");
    out.extend_from_slice(b"6000.0.67f1\0");
    let size_at = out.len();
    out.extend_from_slice(&be_i64(0)); // file size (patched)
    out.extend_from_slice(&be_u32(info.len() as u32));
    out.extend_from_slice(&be_u32(info.len() as u32));
    out.extend_from_slice(&be_u32(0)); // flags: stored table at the start
    if version >= 7 {
        while out.len() % 16 != 0 {
            out.push(0);
        }
    }
    out.extend_from_slice(&info);
    let data_start = out.len();
    // Pad up to the offset the table declares, then the block itself.
    while ((out.len() - data_start) as u64) < block_offset {
        out.push(0xAA);
    }
    out.extend_from_slice(data);
    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&be_i64(total));
    out
}

#[test]
fn a_version_9_bundle_reads_blocks_by_their_offsets() {
    let bytes = unityfs(9, 0x20);
    let bundle = Bundle::from_bytes(&bytes).expect("parse a version 9 bundle");
    assert_eq!(bundle.header().version, 9);
    let node = &bundle.nodes()[0];
    assert_eq!(
        bundle.node_bytes(node).expect("node bytes"),
        b"unity-6-resource"
    );
}

#[test]
fn a_version_9_bundle_keeps_its_version_when_written() {
    let bytes = unityfs(9, 0x20);
    let bundle = Bundle::from_bytes(&bytes).expect("parse");
    let out = bundle
        .to_bytes(&WriteOptions::default())
        .expect("write a version 9 bundle");
    let back = Bundle::from_bytes(&out).expect("re-parse what the writer produced");
    assert_eq!(back.header().version, 9);
    let node = &back.nodes()[0];
    assert_eq!(
        back.node_bytes(node).expect("node bytes"),
        b"unity-6-resource"
    );
}

#[test]
fn unity_6_is_recognised_by_its_engine_version() {
    assert!(unity_asset_io::version::is_unity_6(
        unity_asset_io::version::UNITY_6_LTS
    ));
    assert!(unity_asset_io::version::is_unity_6("6000.0"));
    assert!(!unity_asset_io::version::is_unity_6("2022.3.22f1"));
    assert!(!unity_asset_io::version::is_unity_6("2019.4.31f1"));
    assert!(!unity_asset_io::version::is_unity_6(""));
}

#[test]
fn a_version_8_bundle_is_unaffected() {
    let bytes = unityfs(8, 0);
    let bundle = Bundle::from_bytes(&bytes).expect("parse a version 8 bundle");
    assert_eq!(bundle.header().version, 8);
    let node = &bundle.nodes()[0];
    assert_eq!(
        bundle.node_bytes(node).expect("node bytes"),
        b"unity-6-resource"
    );
}
