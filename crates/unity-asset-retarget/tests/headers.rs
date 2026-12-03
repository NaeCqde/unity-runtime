//! Header gate: the sizes a retargeted bundle writes must be the ones the target editor
//! writes, because Unity refuses the file otherwise ("Invalid serialized file header").
//!
//! Measured on the editors' own bundles: format 8 (2022.3) stores
//! `metadataSize = dataOffset - 48` and a 64-bit `fileSize` equal to the node length;
//! format 7 (2019.4) stores `metadataSize = dataOffset - 28` — eight bytes less than the
//! metadata spans — and a 32-bit `fileSize`. Both are asserted here, so a regression fails
//! in CI instead of on a Windows editor.

mod common;

use std::fs;
use std::path::PathBuf;
use unity_asset_retarget::retarget::{self, Options};
use unity_asset_retarget::version::Version;

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn be64(bytes: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[at..at + 8]);
    u64::from_be_bytes(b)
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unity-asset-retarget-hdr-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the temporary directory is created");
    dir
}

fn serialized_node(bundle: &unity_asset_io::Bundle) -> Vec<u8> {
    bundle.files()[0].to_bytes().expect("the file serializes")
}

#[test]
fn an_upgraded_bundle_writes_a_format_8_header() {
    let dir = temp_dir("up");
    let output = dir.join("up.bundle");
    retarget::retarget(
        &common::fixture("uncompressed", Version::V2019),
        &output,
        &Options {
            to: Version::V2022,
            force: false,
        },
    )
    .expect("the upgrade runs");
    let bundle = unity_asset_io::Bundle::open(&output).expect("the output opens");
    assert_eq!(bundle.header().version, 8, "UnityFS format");
    assert_eq!(bundle.files()[0].version(), 22, "SerializedFile version");
    let node = serialized_node(&bundle);
    let metadata = u64::from(be32(&node, 0x14));
    let file_size = be64(&node, 0x18);
    let data_offset = be64(&node, 0x20);
    assert_eq!(file_size, node.len() as u64, "declared file size");
    assert_eq!(metadata + 48, data_offset, "metadata size");
    fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn a_downgraded_bundle_writes_a_format_7_header() {
    let dir = temp_dir("down");
    let output = dir.join("down.bundle");
    retarget::retarget(
        &common::fixture("uncompressed", Version::V2022),
        &output,
        &Options {
            to: Version::V2019,
            force: false,
        },
    )
    .expect("the downgrade runs");
    let bundle = unity_asset_io::Bundle::open(&output).expect("the output opens");
    assert_eq!(bundle.header().version, 7, "UnityFS format");
    assert_eq!(bundle.header().flags & 0x3F, 0x03, "block table flags");
    assert_eq!(bundle.files()[0].version(), 21, "SerializedFile version");
    let node = serialized_node(&bundle);
    let metadata = u64::from(be32(&node, 0));
    let file_size = u64::from(be32(&node, 4));
    let data_offset = u64::from(be32(&node, 0x0C));
    assert_eq!(file_size, node.len() as u64, "declared file size");
    assert_eq!(
        metadata + 28,
        data_offset,
        "2019.4 stores eight bytes less than the metadata spans"
    );
    fs::remove_dir_all(&dir).expect("cleanup");
}
