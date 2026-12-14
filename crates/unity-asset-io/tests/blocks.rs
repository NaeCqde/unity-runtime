//! Reading a bundle one storage block at a time (the writer reuses the bytes of the blocks
//! whose contents did not change).

use unity_asset_io::{Bundle, Compression, LzmaSettings, WriteOptions};

fn be_u32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be_i32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
}

/// A UnityFS bundle of `chunks`, each one block, compressed the way `mode` says.
fn bundle_of(chunks: &[Vec<u8>], mode: Compression) -> (Vec<u8>, Vec<Vec<u8>>) {
    let settings = LzmaSettings::new(6, 1 << 20);
    let packed: Vec<Vec<u8>> = chunks
        .iter()
        .map(|chunk| match mode {
            Compression::None => chunk.clone(),
            _ => unity_asset_io::lzma::compress(chunk, settings).expect("compress"),
        })
        .collect();

    let stream_len: usize = chunks.iter().map(Vec::len).sum();
    let mut info = Vec::new();
    info.extend_from_slice(&[0; 16]); // stream hash
    info.extend_from_slice(&be_i32(chunks.len() as i32));
    for (chunk, bytes) in chunks.iter().zip(&packed) {
        info.extend_from_slice(&be_u32(chunk.len() as u32));
        info.extend_from_slice(&be_u32(bytes.len() as u32));
        info.extend_from_slice(&(u32::from(mode_byte(mode)) as u16).to_be_bytes());
    }
    info.extend_from_slice(&be_i32(1)); // one node
    info.extend_from_slice(&0i64.to_be_bytes());
    info.extend_from_slice(&(stream_len as i64).to_be_bytes());
    info.extend_from_slice(&be_u32(4)); // a SerializedFile
    info.extend_from_slice(b"CAB-blocks\0");

    let mut table = info.clone();
    if mode != Compression::None {
        table = unity_asset_io::lzma::compress(&info, settings).expect("compress the table");
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"UnityFS\0");
    out.extend_from_slice(&be_u32(8)); // UnityFS format version
    out.extend_from_slice(b"5.x.x\0");
    out.extend_from_slice(b"2022.3.22f1\0");
    let size_at = out.len();
    out.extend_from_slice(&0i64.to_be_bytes()); // file size, patched below
    out.extend_from_slice(&be_u32(table.len() as u32));
    out.extend_from_slice(&be_u32(info.len() as u32));
    out.extend_from_slice(&be_u32(mode_byte(mode) as u32)); // flags
    while out.len() % 16 != 0 {
        out.push(0);
    }
    out.extend_from_slice(&table);
    for bytes in &packed {
        out.extend_from_slice(bytes);
    }
    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    (out, packed)
}

fn mode_byte(mode: Compression) -> u8 {
    match mode {
        Compression::None => 0,
        Compression::Lzma => 1,
        Compression::Lz4 => 2,
        Compression::Lz4Hc => 3,
    }
}

#[test]
fn a_block_reads_back_the_way_it_was_stored() {
    let chunks = vec![b"the first block".to_vec(), b"the second one".to_vec()];
    let (bytes, packed) = bundle_of(&chunks, Compression::None);
    let bundle = Bundle::from_bytes_unparsed(&bytes).expect("open");

    assert_eq!(bundle.blocks().len(), 2);
    for (index, chunk) in chunks.iter().enumerate() {
        assert_eq!(bundle.block_bytes(index).as_deref(), Some(chunk.as_slice()));
        assert_eq!(bundle.packed_block(index), Some(packed[index].as_slice()));
    }
    assert_eq!(bundle.block_bytes(2), None, "there is no third block");
    assert_eq!(bundle.packed_block(2), None);
}

#[test]
fn an_lzma_block_is_decompressed_on_demand() {
    let chunks = vec![vec![7u8; 40_000], vec![9u8; 12_345]];
    let (bytes, packed) = bundle_of(&chunks, Compression::Lzma);
    let bundle = Bundle::from_bytes_unparsed(&bytes).expect("open");

    for (index, chunk) in chunks.iter().enumerate() {
        assert_eq!(
            bundle.block_bytes(index).as_deref(),
            Some(chunk.as_slice()),
            "block {index} decompresses to what it was"
        );
        assert!(
            packed[index].len() < chunk.len(),
            "the block really was compressed"
        );
        assert_eq!(bundle.packed_block(index), Some(packed[index].as_slice()));
    }
}

/// A codec that cannot beat the bytes it read stores the chunk and labels the block `None`
/// (LZMA included: pseudo-random data does not shrink).
#[test]
fn lzma_stores_chunks_it_cannot_shrink() {
    let mut x: u32 = 0x1234_5678;
    let chunk: Vec<u8> = (0..128 * 1024)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect();
    let (raw, _) = bundle_of(std::slice::from_ref(&chunk), Compression::Lzma);
    let bundle = Bundle::from_vec_unparsed(raw).expect("open");

    let options = WriteOptions {
        compression: Compression::Lzma,
        block_size: 0,
        reuse_blocks: false,
        ..WriteOptions::default()
    };
    let out = bundle.to_bytes(&options).expect("write");
    let again = Bundle::from_vec_unparsed(out).expect("re-open");

    let block = &again.blocks()[0];
    assert_eq!(
        block.flags & 0x3F,
        0,
        "a block that did not shrink is stored"
    );
    assert_eq!(block.compressed_size, chunk.len() as u32);
    assert_eq!(
        again.block_bytes(0).as_deref(),
        Some(chunk.as_slice()),
        "the stored bytes are the originals"
    );
}
