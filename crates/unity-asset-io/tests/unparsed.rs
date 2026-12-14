//! Opening a bundle without parsing its SerializedFiles.

use unity_asset_io::{Bundle, WriteOptions};

fn be_i32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be_u32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be_i64(v: i64) -> [u8; 8] {
    v.to_be_bytes()
}

/// A stored UnityFS bundle whose only node is a SerializedFile node with invalid contents.
fn malformed_serialized_bundle() -> Vec<u8> {
    let data = b"not a SerializedFile";
    let mut info = Vec::new();
    info.extend_from_slice(&[0; 16]); // stream hash
    info.extend_from_slice(&be_i32(1)); // one block
    info.extend_from_slice(&be_u32(data.len() as u32));
    info.extend_from_slice(&be_u32(data.len() as u32));
    info.extend_from_slice(&0u16.to_be_bytes()); // stored
    info.extend_from_slice(&be_i32(1)); // one node
    info.extend_from_slice(&be_i64(0)); // offset in the stream
    info.extend_from_slice(&be_i64(data.len() as i64));
    info.extend_from_slice(&be_u32(4)); // node flags: a SerializedFile
    info.extend_from_slice(b"CAB-malformed\0");

    let mut out = Vec::new();
    out.extend_from_slice(b"UnityFS\0");
    out.extend_from_slice(&be_u32(8)); // UnityFS format version
    out.extend_from_slice(b"5.x.x\0");
    out.extend_from_slice(b"2022.3.22f1\0");
    let size_at = out.len();
    out.extend_from_slice(&be_i64(0)); // file size (patched below)
    out.extend_from_slice(&be_u32(info.len() as u32));
    out.extend_from_slice(&be_u32(info.len() as u32));
    out.extend_from_slice(&be_u32(0)); // stored table at the start
    while out.len() % 16 != 0 {
        out.push(0);
    }
    out.extend_from_slice(&info);
    out.extend_from_slice(data);
    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&be_i64(total));
    out
}

#[test]
fn unparsed_constructors_skip_invalid_serialized_files_and_write_them_back() {
    let bytes = malformed_serialized_bundle();
    assert!(Bundle::from_bytes(&bytes).is_err(), "the file is invalid");

    let bundle = Bundle::from_bytes_unparsed(&bytes).expect("open the container only");
    assert_eq!(bundle.nodes().len(), 1);
    assert!(bundle.files().is_empty());
    let node = &bundle.nodes()[0];
    assert_eq!(
        bundle.node_bytes(node).expect("node bytes"),
        b"not a SerializedFile"
    );

    let out = bundle
        .to_bytes(&WriteOptions::default())
        .expect("write an unparsed bundle");
    let again = Bundle::from_bytes_unparsed(&out).expect("re-read");
    assert!(again.files().is_empty());
    assert_eq!(
        again.node_bytes(&again.nodes()[0]).expect("node bytes"),
        b"not a SerializedFile"
    );
}
