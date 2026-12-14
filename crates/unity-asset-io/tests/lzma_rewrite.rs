//! Repacking the real fixture bundles the way the avatar uploader does: one LZMA block with
//! the source's dictionary, the source's stream hash, the compressed block table Unity wrote,
//! and node renaming.
//!
//! The fixtures in `crates/unity-asset-retarget/tests/data` are Unity's own output (2019.4 and
//! 2022.3, blocked as LZ4, LZMA and stored), so their sizes are the yardstick: the old
//! literal-only `lzma-rs` encoder produced 135723 B for `lzma/2022.bundle` (2.93x the source),
//! the encoder here produces 47381 B (1.02x).

use std::path::PathBuf;
use unity_asset_io::{Bundle, Compression, LzmaSettings, WriteOptions};

/// The fixture bundles, by the directory they live in under `tests/data`.
const FIXTURES: [&str; 6] = [
    "lz4/2019.bundle",
    "lz4/2022.bundle",
    "lzma/2019.bundle",
    "lzma/2022.bundle",
    "uncompressed/2019.bundle",
    "uncompressed/2022.bundle",
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../unity-asset-retarget/tests/data")
        .join(name)
}

/// The uploader's rewrite: every node into one LZMA block, the source's dictionary.
fn uploader_options(bundle: &Bundle) -> WriteOptions {
    WriteOptions {
        compression: Compression::Lzma,
        block_size: 0,
        reuse_blocks: false,
        ..WriteOptions::like(bundle)
    }
}

fn assert_same_payloads(a: &Bundle, b: &Bundle) {
    assert_eq!(a.nodes().len(), b.nodes().len(), "node count");
    for (x, y) in a.nodes().iter().zip(b.nodes()) {
        assert_eq!((&x.path, x.flags, x.size), (&y.path, y.flags, y.size));
        assert!(
            a.node_bytes(x) == b.node_bytes(y),
            "payload of {} differs after the rewrite",
            x.path
        );
    }
}

#[test]
fn one_lzma_block_rewrite_keeps_every_node_and_the_size() {
    for name in FIXTURES {
        let path = fixture(name);
        let raw = std::fs::read(&path).expect("read fixture");
        let source = Bundle::open(&path).expect("open fixture");
        let options = uploader_options(&source);
        let (bytes, report) = source.to_bytes_report(&options).expect("write");
        let again = Bundle::from_bytes(&bytes).expect("re-read");
        assert_same_payloads(&source, &again);
        assert_eq!(again.blocks().len(), 1, "{name}: one block");
        assert_eq!(
            report.blocks_stored_raw, 0,
            "{name}: an LZMA block is never stored raw"
        );
        // The whole point of the rewrite: a real LZMA stream, and a file within a quarter of
        // Unity's own size (the literal-only encoder needed 1.10x to 2.93x of it).
        let ratio = bytes.len() as f64 / raw.len() as f64;
        assert!(ratio <= 1.25, "{name}: {ratio:.2}x of the source bundle");
        // The dictionary of the replaced block is inherited, so the decoder needs the same
        // memory as it did for Unity's file; a source with no LZMA block (LZ4, stored) falls
        // back to the default.
        let settings = report.lzma.expect("lzma settings");
        assert_eq!(
            Some(settings.dict_size),
            source
                .lzma_dict()
                .or(Some(LzmaSettings::default().dict_size)),
            "{name}: reported dictionary"
        );
        assert_eq!(
            again.lzma_dict(),
            Some(settings.dict_size),
            "{name}: written"
        );
    }
}

#[test]
fn the_block_table_stays_compressed_and_keeps_its_label() {
    for name in FIXTURES {
        let source = Bundle::open(fixture(name)).expect("open fixture");
        let (bytes, report) = source
            .to_bytes_report(&uploader_options(&source))
            .expect("write");
        // Unity writes LZ4 data labelled LZ4HC (`0x3`) for every fixture, whatever the blocks
        // use; VRChat fails a bundle whose table is stored (flag bits 0).
        assert_eq!(source.header().flags & 0x3F, 3, "{name}: source label");
        assert_eq!(report.info_flag_bits, 3, "{name}: written label");
        assert!(report.info_compression.is_lz4(), "{name}: table codec");
        assert!(
            report.info_packed_bytes < report.info_raw_bytes,
            "{name}: table did not shrink ({} -> {})",
            report.info_raw_bytes,
            report.info_packed_bytes
        );
        assert_eq!(
            Bundle::from_bytes(&bytes).expect("re-read").header().flags & 0x3F,
            3,
            "{name}: header label"
        );
    }
}

#[test]
fn an_explicit_lz4_table_is_honoured_and_reported() {
    let source = Bundle::open(fixture("lzma/2022.bundle")).expect("open fixture");
    let options = WriteOptions {
        // No label override: the writer has to pick LZ4 itself and say so.
        info_flag_bits: None,
        info_compression: Some(Compression::Lz4),
        ..uploader_options(&source)
    };
    let (bytes, report) = source.to_bytes_report(&options).expect("write");
    assert_eq!(report.info_compression, Compression::Lz4);
    assert_eq!(report.info_flag_bits, 2);
    assert!(!report.info_reused);
    let json = report.to_json();
    assert_eq!(json["info"]["flagBits"], 2);
    assert_eq!(json["info"]["compression"], "lz4");
    assert_eq!(json["blockCompression"], "lzma");
    assert_eq!(json["blocks"], 1);
    assert_eq!(
        Bundle::from_bytes(&bytes).expect("re-read").header().flags & 0x3F,
        2
    );
}

#[test]
fn the_source_stream_hash_is_kept_when_asked_for() {
    let source = Bundle::open(fixture("lz4/2022.bundle")).expect("open fixture");
    let (bytes, report) = source
        .to_bytes_report(&uploader_options(&source))
        .expect("write");
    assert_eq!(report.stream_hash, source.stream_hash().unwrap_or([0; 16]));
    assert_eq!(
        Bundle::from_bytes(&bytes).expect("re-read").stream_hash(),
        source.stream_hash()
    );
    // The default (`None`) writes zeros, which is what Unity 2022 writes for these bundles.
    let zeroed = WriteOptions {
        stream_hash: None,
        ..uploader_options(&source)
    };
    let (bytes, report) = source.to_bytes_report(&zeroed).expect("write");
    assert_eq!(report.stream_hash, [0; 16]);
    assert_eq!(
        Bundle::from_bytes(&bytes).expect("re-read").stream_hash(),
        Some([0; 16])
    );
}

#[test]
fn a_node_can_be_renamed() {
    let mut bundle = Bundle::open(fixture("lzma/2022.bundle")).expect("open fixture");
    let old = bundle
        .nodes()
        .iter()
        .map(|n| n.path.clone())
        .collect::<Vec<_>>();
    let mut renamed = 0;
    for path in &old {
        let new = path.replace("CAB-", "CAB-patched-");
        assert!(bundle.rename_node(path, &new).expect("rename"));
        renamed += 1;
    }
    assert!(renamed > 0);
    let bytes = bundle.to_bytes(&uploader_options(&bundle)).expect("write"); // the bundle was moved out
    let again = Bundle::from_bytes(&bytes).expect("re-read");
    let paths: Vec<&str> = again.nodes().iter().map(|n| n.path.as_str()).collect();
    assert!(paths.iter().all(|p| p.starts_with("CAB-patched-")));
    assert_eq!(again.nodes().len(), old.len());
    // The payloads are untouched: only the directory changed.
    let source = Bundle::open(fixture("lzma/2022.bundle")).expect("open fixture");
    for (i, node) in again.nodes().iter().enumerate() {
        assert_eq!(
            source.node_bytes(&source.nodes()[i]),
            again.node_bytes(node)
        );
    }
}

#[test]
fn an_unknown_node_rename_is_an_error() {
    let mut bundle = Bundle::open(fixture("lzma/2022.bundle")).expect("open fixture");
    assert!(!bundle.rename_node("CAB-nope", "CAB-x").expect("rename"));
    let err = bundle
        .rename_nodes(&[("CAB-nope".to_owned(), "CAB-x".to_owned())])
        .expect_err("unknown path");
    assert!(format!("{err}").contains("CAB-nope"), "{err}");
}

#[test]
fn the_preset_knob_reproduces_the_fast_uploader_setting() {
    let source = Bundle::open(fixture("lzma/2022.bundle")).expect("open fixture");
    let small = source
        .to_bytes(&WriteOptions {
            lzma: LzmaSettings::new(6, 512 * 1024),
            ..uploader_options(&source)
        })
        .expect("preset 6");
    let fast = source
        .to_bytes(&WriteOptions {
            lzma: LzmaSettings::new(2, 512 * 1024),
            ..uploader_options(&source)
        })
        .expect("preset 2");
    assert!(
        small.len() <= fast.len(),
        "preset 6 ({} B) should not beat preset 2 ({} B)",
        small.len(),
        fast.len()
    );
    for bytes in [&small, &fast] {
        let again = Bundle::from_bytes(bytes).expect("re-read");
        assert_same_payloads(&source, &again);
        assert_eq!(again.lzma_dict(), Some(512 * 1024));
    }
}
