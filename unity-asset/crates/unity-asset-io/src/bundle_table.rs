//! The block table (block info + directory), the compression it is written with, and the
//! record of what a write chose.
//!
//! The table is a small structure, so its compression is a policy decision rather than a
//! size one. Every Unity bundle measured carries header low bits `0x3` (LZ4 data under the
//! LZ4HC label) whether its storage blocks are LZ4, LZMA or stored — never `0x0`:
//!
//! | bundle | table plain -> stored | header low bits |
//! |---|---|---|
//! | `lz4/{2019,2022}.bundle` | 173 -> 103 B | 3 |
//! | `lzma/{2019,2022}.bundle` | 153 -> 89 B | 3 |
//! | `uncompressed/{2019,2022}.bundle` | 153 -> 87/86 B | 3 |
//! | the 12-98 MB avatar bundles (`/tmp/sm4task`) | 219 -> 111/112 B | 3 |
//!
//! A table that does not compress is therefore not the editor's own output, and whether that is
//! allowed is the caller's call: `WriteOptions::stored_table` defaults to
//! [`StoredTable::Allow`] (store the raw bytes, never fail) and a consumer that rejects a stored
//! table asks for [`StoredTable::Never`] (keep the compressed bytes, fail if they grew). VRChat's
//! upload scan is such a consumer — it fails a bundle whose table is stored — but nothing in
//! this crate assumes it.

use crate::bundle::{BlockInfo, Bundle, BundleNode};
use crate::bundle_write::StoredTable;
use crate::compression::{compress_with, Compression};
use crate::lzma::LzmaSettings;
use crate::version;
use crate::writer::Writer;
use anyhow::{bail, Context, Result};
use std::borrow::Cow;

/// The block table after compression: its bytes, the label and the outcome.
pub(crate) struct PackedInfo<'a> {
    /// The bytes as they go into the file.
    pub bytes: Cow<'a, [u8]>,
    /// The header's low six bits (the label, not necessarily the codec's natural one).
    pub bits: u32,
    /// The codec the bytes were compressed with.
    pub compression: Compression,
    /// `true` when the source's table was written back unchanged.
    pub reused: bool,
}

/// What a write chose: the compression of the storage blocks and of the block table.
///
/// Returned (and printable as JSON) by [`Bundle::to_bytes_report`], so the CLI or the uploader
/// can log why a file came out the size it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReport {
    /// Compression requested for the storage blocks.
    pub block_compression: Compression,
    /// Number of storage blocks written.
    pub blocks: usize,
    /// Blocks the LZ4 encoder did not shrink, so they were stored (`None`) instead.
    pub blocks_stored_raw: usize,
    /// Size of the decompressed node stream.
    pub stream_bytes: usize,
    /// Size of all storage blocks together.
    pub packed_bytes: usize,
    /// Codec the block table was compressed with.
    pub info_compression: Compression,
    /// Header low six bits actually written for the table.
    pub info_flag_bits: u32,
    /// `true` when the source's table was copied instead of recompressed.
    pub info_reused: bool,
    /// Size of the table before compression.
    pub info_raw_bytes: usize,
    /// Size of the table as written.
    pub info_packed_bytes: usize,
    /// LZMA settings, when either the blocks or the table were encoded with LZMA.
    pub lzma: Option<LzmaSettings>,
    /// The table's 16-byte stream hash.
    pub stream_hash: [u8; 16],
}

impl WriteReport {
    /// The report as JSON (the field names match the struct).
    pub fn to_json(&self) -> serde_json::Value {
        let lzma = self.lzma.map(|s| {
            serde_json::json!({
                "preset": s.preset,
                "dictSize": s.dict_size,
            })
        });
        serde_json::json!({
            "blockCompression": self.block_compression.name(),
            "blocks": self.blocks,
            "blocksStoredRaw": self.blocks_stored_raw,
            "streamBytes": self.stream_bytes,
            "packedBytes": self.packed_bytes,
            "info": {
                "compression": self.info_compression.name(),
                "flagBits": self.info_flag_bits,
                "reused": self.info_reused,
                "rawBytes": self.info_raw_bytes,
                "packedBytes": self.info_packed_bytes,
            },
            "lzma": lzma,
            "streamHash": self.stream_hash.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(""),
        })
    }
}

/// The block table + directory: stream hash, blocks, nodes.
///
/// `offsets[i]` is where block `i` starts inside the data area; a bundle version 9 table
/// stores it next to each block (see [`crate::version::BLOCK_OFFSETS`]).
pub(crate) fn encode_info(
    blocks: &[BlockInfo],
    nodes: &[BundleNode],
    stream_hash: [u8; 16],
    version: u32,
    offsets: &[u64],
) -> Result<Vec<u8>> {
    let mut w = Writer::new();
    w.bytes(&stream_hash);
    w.be_i32(i32::try_from(blocks.len()).context("block count")?);
    for (i, b) in blocks.iter().enumerate() {
        w.be_u32(b.uncompressed_size);
        w.be_u32(b.compressed_size);
        w.be_u16(b.flags);
        if version >= version::BLOCK_OFFSETS {
            w.be_u64(offsets.get(i).copied().unwrap_or(0));
        }
    }
    w.be_i32(i32::try_from(nodes.len()).context("node count")?);
    for n in nodes {
        if n.path.contains('\0') {
            bail!("node path {:?} contains a NUL", n.path);
        }
        w.be_i64(i64::try_from(n.offset).context("node offset")?);
        w.be_i64(i64::try_from(n.size).context("node size")?);
        w.be_u32(n.flags);
        w.cstr(&n.path);
    }
    Ok(w.into_vec())
}

impl Bundle {
    /// The compression the table is written with: the caller's choice, else the source's own
    /// flavour, else (no source flavour to keep) the LZ4HC label Unity writes.
    pub(crate) fn table_compression(&self, options: &crate::WriteOptions) -> Compression {
        let source = Compression::from_flags(self.header.flags & 0x3F).ok();
        options
            .info_compression
            .or_else(|| {
                options
                    .info_flag_bits
                    .and_then(|bits| Compression::from_flags(bits).ok())
            })
            .or(source.filter(|c| *c != Compression::None))
            .unwrap_or(Compression::Lz4Hc)
    }

    /// Compress the block table; returns its bytes, the header's compression bits and how it
    /// was produced.
    pub(crate) fn pack_info<'a>(
        &'a self,
        info_raw: &'a [u8],
        options: &crate::WriteOptions,
        lzma: LzmaSettings,
    ) -> Result<PackedInfo<'a>> {
        let old_bits = self.header.flags & 0x3F;
        let source = Compression::from_flags(old_bits).ok();
        let wanted = self.table_compression(options);
        // The label a caller asked for, when it names the same codec as the bytes.
        let label = options
            .info_flag_bits
            .map(|bits| bits & 0x3F)
            .filter(|bits| matches!(Compression::from_flags(*bits), Ok(c) if c.same_codec(wanted)));
        if options.reuse_blocks && self.source.info_raw == info_raw {
            if let Some(old) = source.filter(|c| c.same_codec(wanted)) {
                return Ok(PackedInfo {
                    bytes: Cow::Borrowed(&self.source.raw[self.source.info.clone()]),
                    bits: label.unwrap_or(old_bits),
                    compression: old,
                    reused: true,
                });
            }
        }
        let (bytes, compression) = pack_table(info_raw, wanted, options.stored_table, lzma)?;
        let bits = if compression != wanted {
            compression.flag_bits()
        } else {
            label.unwrap_or_else(|| wanted.flag_bits())
        };
        Ok(PackedInfo {
            bits,
            bytes,
            compression,
            reused: false,
        })
    }
}

/// Compress the block table, or store it raw when the caller allows that and compressing it
/// saves no bytes. Returns the bytes and the compression they are actually in.
fn pack_table(
    info_raw: &[u8],
    wanted: Compression,
    stored_table: StoredTable,
    lzma: LzmaSettings,
) -> Result<(Cow<'_, [u8]>, Compression)> {
    if wanted == Compression::None {
        return Ok((Cow::Borrowed(info_raw), Compression::None));
    }
    let packed = compress_with(info_raw, wanted, lzma)?;
    if packed.len() >= info_raw.len() {
        match stored_table {
            StoredTable::Allow => return Ok((Cow::Borrowed(info_raw), Compression::None)),
            StoredTable::Never if packed.len() > info_raw.len() => {
                bail!(
                    "the block table grew under {} ({} -> {} bytes) and a stored table \
                     (flag bits 0) is not allowed",
                    wanted.name(),
                    info_raw.len(),
                    packed.len()
                );
            }
            StoredTable::Never => {}
        }
    }
    Ok((Cow::Owned(packed), wanted))
}

#[cfg(test)]
mod tests {
    use super::{encode_info, pack_table, StoredTable};
    use crate::bundle::{BlockInfo, BundleNode};
    use crate::compression::Compression;
    use crate::lzma::LzmaSettings;
    use crate::version;

    /// Bytes no compressor can shrink: a table that size is the growing case.
    fn incompressible(len: usize) -> Vec<u8> {
        let mut state = 0x1234_5678u32;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn a_table_that_compresses_stays_compressed() {
        // A real table is mostly zeros and node names: LZ4 always shrinks it.
        let raw = vec![0u8; 4_096];
        let (bytes, compression) = pack_table(
            &raw,
            Compression::Lz4,
            StoredTable::Allow,
            LzmaSettings::default(),
        )
        .expect("packed");
        assert_eq!(compression, Compression::Lz4);
        assert!(bytes.len() < raw.len());
    }

    #[test]
    fn allow_stores_a_table_that_does_not_get_smaller() {
        let raw = incompressible(256);
        let (bytes, compression) = pack_table(
            &raw,
            Compression::Lz4,
            StoredTable::Allow,
            LzmaSettings::default(),
        )
        .expect("storing the table raw never fails");
        assert_eq!(compression, Compression::None);
        assert_eq!(&bytes[..], &raw[..]);
    }

    #[test]
    fn never_fails_on_a_table_that_grows() {
        let raw = incompressible(256);
        let error = pack_table(
            &raw,
            Compression::Lz4,
            StoredTable::Never,
            LzmaSettings::default(),
        )
        .expect_err("a growing table is an error when storing is not allowed");
        let message = error.to_string();
        assert!(message.contains("grew under lz4"), "{message}");
        assert!(message.contains("not allowed"), "{message}");
    }

    #[test]
    fn never_keeps_the_compressed_bytes_when_they_only_tie() {
        // `Compression::None` is the caller asking for a stored table on purpose: it is not a
        // compressor that failed to save anything, so `Never` has nothing to refuse here.
        let raw = incompressible(64);
        let (bytes, compression) = pack_table(
            &raw,
            Compression::None,
            StoredTable::Never,
            LzmaSettings::default(),
        )
        .expect("an explicit stored table is not an error");
        assert_eq!(compression, Compression::None);
        assert_eq!(&bytes[..], &raw[..]);
    }

    #[test]
    fn info_layout_is_hash_blocks_nodes() {
        let blocks = [BlockInfo {
            uncompressed_size: 0x1122_3344,
            compressed_size: 0x5566_7788,
            flags: 0x0041,
        }];
        let nodes = [BundleNode {
            path: "CAB-x".to_owned(),
            flags: 4,
            offset: 0,
            size: 0x0A,
        }];
        let hash = [0xAB; 16];
        let info = encode_info(&blocks, &nodes, hash, 8, &[0]).expect("info");
        assert_eq!(&info[..16], &hash);
        assert_eq!(&info[16..20], &1i32.to_be_bytes());
        assert_eq!(&info[20..24], &0x1122_3344u32.to_be_bytes());
        assert_eq!(&info[24..28], &0x5566_7788u32.to_be_bytes());
        assert_eq!(&info[28..30], &0x0041u16.to_be_bytes());
        assert_eq!(&info[30..34], &1i32.to_be_bytes());
        assert_eq!(&info[34..42], &0i64.to_be_bytes());
        assert_eq!(&info[42..50], &0x0Ai64.to_be_bytes());
        assert_eq!(&info[50..54], &4u32.to_be_bytes());
        assert_eq!(&info[54..], b"CAB-x\0");
    }

    #[test]
    fn a_nul_in_a_node_path_is_refused() {
        let nodes = [BundleNode {
            path: "CAB\0x".to_owned(),
            flags: 4,
            offset: 0,
            size: 1,
        }];
        assert!(encode_info(&[], &nodes, [0; 16], 8, &[]).is_err());
    }

    #[test]
    fn version_9_block_entries_carry_their_offset() {
        let blocks = [
            BlockInfo {
                uncompressed_size: 0x10,
                compressed_size: 0x0A,
                flags: 0,
            },
            BlockInfo {
                uncompressed_size: 0x20,
                compressed_size: 0x12,
                flags: 0,
            },
        ];
        let info =
            encode_info(&blocks, &[], [0; 16], version::BLOCK_OFFSETS, &[0, 0x10]).expect("info");
        // hash, count, then per block: uncompressed, compressed, flags, `u64` offset.
        assert_eq!(&info[16..20], &2i32.to_be_bytes());
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x10u32.to_be_bytes());
        expected.extend_from_slice(&0x0Au32.to_be_bytes());
        expected.extend_from_slice(&0u16.to_be_bytes());
        expected.extend_from_slice(&0u64.to_be_bytes());
        expected.extend_from_slice(&0x20u32.to_be_bytes());
        expected.extend_from_slice(&0x12u32.to_be_bytes());
        expected.extend_from_slice(&0u16.to_be_bytes());
        expected.extend_from_slice(&0x10u64.to_be_bytes());
        assert_eq!(&info[20..56], &expected[..]);
    }
}
