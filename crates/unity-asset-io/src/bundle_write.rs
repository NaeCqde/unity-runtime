//! Writing a UnityFS bundle: node stream, storage blocks, block table, header.
//!
//! Layout rules, as observed in Unity 2022.3 bundles and followed here: the header is
//! padded to 16 bytes (version 7+), the compressed block table follows, the data blocks
//! start on a 16-byte boundary when the `0x200` flag is set, and blocks are stored back to
//! back with no padding between them. Directory nodes tile the decompressed stream with no
//! gaps, in directory order.

use crate::bundle::{node_range, BlockInfo, Bundle, BundleNode};
use crate::bundle_table::{encode_info, WriteReport};
use crate::compression::{compress_chunks_with, Compression};
use crate::lzma::LzmaSettings;
use crate::writer::Writer;
use anyhow::{anyhow, Context, Result};
use std::borrow::Cow;
use std::path::Path;

/// Header flag: the block table sits at the end of the file (never written).
const FLAG_INFO_AT_END: u32 = 0x80;
/// Header flag: align the first data block to 16 bytes.
const FLAG_INFO_PADDED: u32 = 0x200;
/// Unity's LZ4 chunk size.
pub const DEFAULT_BLOCK_SIZE: usize = 128 * 1024;

/// What to write when compressing the block table saves no bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoredTable {
    /// Store the table raw (flag bits 0) when the compressed bytes are not smaller. Nothing is
    /// lost: the stored table is never longer than the compressed one, and the write succeeds.
    #[default]
    Allow,
    /// Never write a stored table. The compressed bytes are kept even when they save nothing,
    /// and a table that actually grows is an error. A consumer that rejects a stored table
    /// (VRChat's upload scan does) needs this.
    Never,
}

/// How a bundle is written.
#[derive(Clone, Debug)]
pub struct WriteOptions {
    /// Compression of the storage blocks. The block table keeps the source's flavour (see
    /// `info_compression`), which for every measured bundle is the LZ4HC label.
    pub compression: Compression,
    /// Uncompressed bytes per storage block; `0` stores the whole stream as one block.
    pub block_size: usize,
    /// Keep the directory order of the source; otherwise SerializedFiles come first.
    pub preserve_node_order: bool,
    /// Write unchanged blocks (and an unchanged block table) back exactly as they were read,
    /// when their boundaries and compression type match. This keeps untouched data
    /// byte-identical to the original compressor's output and skips recompressing it.
    pub reuse_blocks: bool,
    /// Compression type to *label* the block table with, overriding the one the writer would
    /// use. LZ4 (2) and LZ4HC (3) are decoded by the same routine and only differ on the
    /// compressing side, so a caller that wants the editor's header flags (`0x43`, `0x243`)
    /// can relabel LZ4 data. A label naming a different codec is ignored, and a table that is
    /// copied unchanged (`reuse_blocks`) keeps the label it was read with. `None` keeps the
    /// writer's choice.
    pub info_flag_bits: Option<u32>,
    /// Compress the block table with this format instead of keeping the source's flavour.
    /// Unity LZ4-compresses the table even when the storage blocks are stored (its header
    /// flags keep the low bits `0x3`). `None` keeps the writer's choice; a caller that wants
    /// the table stored raw asks for `Some(Compression::None)` on purpose. What happens when
    /// the chosen compression saves nothing is [`WriteOptions::stored_table`]'s decision.
    pub info_compression: Option<Compression>,
    /// Whether the table may be written uncompressed when compressing it saves no bytes.
    ///
    /// `Allow` (the default) writes the raw bytes with flag bits 0 instead: a table that does
    /// not get smaller costs nothing to store, and nothing fails. `Never` keeps the compressed
    /// bytes even when they save nothing and fails when they are larger, which a caller whose
    /// consumer rejects a stored table (VRChat's upload scan does) asks for.
    pub stored_table: StoredTable,
    /// LZMA preset and dictionary size for blocks and for an LZMA-compressed table.
    pub lzma: LzmaSettings,
    /// Take the dictionary size from the source bundle's first LZMA block instead of
    /// `lzma.dict_size`. This is what [`WriteOptions::like`] wants: the replaced block keeps
    /// the window it was encoded with (Unity writes 512 KiB in the bundles measured here).
    pub inherit_lzma_dict: bool,
    /// The block table's 16-byte stream hash; `None` writes zeros (what Unity 2022 writes in
    /// the bundles measured here). [`WriteOptions::like`] copies the source's value.
    pub stream_hash: Option<[u8; 16]>,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            compression: Compression::Lz4,
            block_size: 0,
            preserve_node_order: true,
            reuse_blocks: true,
            info_flag_bits: None,
            info_compression: None,
            stored_table: StoredTable::default(),
            lzma: LzmaSettings::default(),
            inherit_lzma_dict: true,
            stream_hash: None,
        }
    }
}

impl WriteOptions {
    /// The settings the source bundle was written with: its block compression, its block
    /// size, its stream hash and (through `inherit_lzma_dict`) its LZMA dictionary. Writing
    /// an unchanged bundle with these reproduces the original file exactly.
    pub fn like(bundle: &Bundle) -> WriteOptions {
        let compression = bundle
            .blocks
            .first()
            .and_then(|b| Compression::from_flags(u32::from(b.flags)).ok())
            .unwrap_or(Compression::Lz4);
        let block_size = if bundle.blocks.len() <= 1 {
            0
        } else {
            bundle
                .blocks
                .iter()
                .map(|b| b.uncompressed_size as usize)
                .max()
                .unwrap_or(0)
        };
        WriteOptions {
            compression,
            block_size,
            stream_hash: bundle.stream_hash(),
            ..WriteOptions::default()
        }
    }

    /// The LZMA settings a write actually uses: the source block's dictionary when present.
    pub fn lzma_for(&self, bundle: &Bundle) -> LzmaSettings {
        let dict = if self.inherit_lzma_dict {
            bundle.lzma_dict().unwrap_or(self.lzma.dict_size)
        } else {
            self.lzma.dict_size
        };
        LzmaSettings::new(self.lzma.preset, dict)
    }
}

/// A storage block ready to be written.
struct Packed<'a> {
    info: BlockInfo,
    bytes: Cow<'a, [u8]>,
}

impl Bundle {
    /// Serialize the bundle: parsed SerializedFiles are re-serialized (so edits are included),
    /// unparsed ones and resources are copied byte-for-byte, then everything is repacked per
    /// `options`.
    pub fn to_bytes(&self, options: &WriteOptions) -> Result<Vec<u8>> {
        Ok(self.to_bytes_report(options)?.0)
    }

    /// [`Bundle::to_bytes`], plus the record of what the writer chose (see [`WriteReport`]).
    pub fn to_bytes_report(&self, options: &WriteOptions) -> Result<(Vec<u8>, WriteReport)> {
        let (nodes, stream) = self.build_stream(options)?;
        let lzma = options.lzma_for(self);
        let (blocks, blocks_stored_raw) = self.pack_blocks(&stream, options, lzma)?;
        let infos: Vec<BlockInfo> = blocks.iter().map(|b| b.info).collect();
        let stream_hash = options.stream_hash.unwrap_or([0; 16]);
        // Unity 6 (bundle version 9) stores each block's offset in the table; the writer lays
        // the blocks out contiguously, so the offsets are the running sum of their sizes.
        let mut offsets = Vec::with_capacity(blocks.len());
        let mut cursor = 0u64;
        for b in &blocks {
            offsets.push(cursor);
            cursor += b.bytes.len() as u64;
        }
        let info_raw = encode_info(&infos, &nodes, stream_hash, self.header.version, &offsets)?;
        let info = self.pack_info(&info_raw, options, lzma)?;
        let flags = (self.header.flags & !0x3F & !FLAG_INFO_AT_END) | info.bits;
        let data_len: usize = blocks.iter().map(|b| b.bytes.len()).sum();
        let mut w = Writer::with_capacity(data_len + info.bytes.len() + 256);
        w.bytes(b"UnityFS\0");
        w.be_u32(self.header.version);
        w.cstr(&self.header.unity_version);
        w.cstr(&self.header.unity_revision);
        let size_at = w.len();
        w.be_i64(0);
        w.be_u32(u32::try_from(info.bytes.len()).context("block table size")?);
        w.be_u32(u32::try_from(info_raw.len()).context("block table size")?);
        w.be_u32(flags);
        if self.header.version >= 7 {
            w.align(16);
        }
        w.bytes(&info.bytes);
        if flags & FLAG_INFO_PADDED != 0 {
            w.align(16);
        }
        for b in &blocks {
            w.bytes(&b.bytes);
        }
        let total = (w.len() as i64).to_be_bytes();
        w.as_mut_slice()[size_at..size_at + 8].copy_from_slice(&total);
        let report = WriteReport {
            block_compression: options.compression,
            blocks: blocks.len(),
            blocks_stored_raw,
            stream_bytes: stream.len(),
            packed_bytes: data_len,
            info_compression: info.compression,
            info_flag_bits: info.bits,
            info_reused: info.reused,
            info_raw_bytes: info_raw.len(),
            info_packed_bytes: info.bytes.len(),
            lzma: (options.compression == Compression::Lzma
                || info.compression == Compression::Lzma)
                .then_some(lzma),
            stream_hash,
        };
        Ok((w.into_vec(), report))
    }

    /// Serialize and write the bundle to `path`.
    pub fn write(&self, path: impl AsRef<Path>, options: &WriteOptions) -> Result<()> {
        let path = path.as_ref();
        let bytes = self.to_bytes(options)?;
        std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
    }

    /// The new directory and the concatenated, decompressed node stream.
    fn build_stream(&self, options: &WriteOptions) -> Result<(Vec<BundleNode>, Vec<u8>)> {
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        if !options.preserve_node_order {
            order.sort_by_key(|&i| !self.nodes[i].is_serialized());
        }
        let file_of: Vec<Option<usize>> = {
            let mut k = 0;
            self.nodes
                .iter()
                .map(|n| {
                    n.is_serialized().then(|| {
                        k += 1;
                        k - 1
                    })
                })
                .collect()
        };
        let mut stream = Vec::with_capacity(self.data.len());
        let mut nodes = Vec::with_capacity(order.len());
        for i in order {
            let node = &self.nodes[i];
            let offset = stream.len() as u64;
            match file_of[i] {
                Some(k) if self.parsed => {
                    let file = self
                        .files
                        .get(k)
                        .ok_or_else(|| anyhow!("no SerializedFile for node {}", node.path))?;
                    stream.extend_from_slice(&file.to_bytes()?);
                }
                _ => {
                    let range = node_range(node, self.data.len())?;
                    stream.extend_from_slice(&self.data[range]);
                }
            }
            nodes.push(BundleNode {
                path: node.path.clone(),
                flags: node.flags,
                offset,
                size: stream.len() as u64 - offset,
            });
        }
        Ok((nodes, stream))
    }

    /// Pack the stream into storage blocks; also reports how many were stored uncompressed.
    fn pack_blocks<'a>(
        &'a self,
        stream: &[u8],
        options: &WriteOptions,
        lzma: LzmaSettings,
    ) -> Result<(Vec<Packed<'a>>, usize)> {
        let size = if options.block_size == 0 {
            stream.len().max(1)
        } else {
            options.block_size
        };
        let streamed = self.blocks.first().map_or(0, |b| b.flags & !0x3F);
        let mut original_start = Vec::with_capacity(self.blocks.len());
        let mut at = 0usize;
        for b in &self.blocks {
            original_start.push(at);
            at += b.uncompressed_size as usize;
        }
        let mut slots: Vec<Option<Packed<'a>>> = Vec::new();
        let mut todo: Vec<(usize, &[u8])> = Vec::new();
        for (n, chunk) in stream.chunks(size).enumerate() {
            let start = n * size;
            let reused = options
                .reuse_blocks
                .then(|| original_start.binary_search(&start).ok())
                .flatten()
                .filter(|&j| {
                    let b = &self.blocks[j];
                    // A block labelled LZ4HC is LZ4 data: keep it as stored when LZ4 is asked
                    // for, and keep its label (the encoder that produced it was the HC one).
                    b.uncompressed_size as usize == chunk.len()
                        && Compression::from_flags(u32::from(b.flags))
                            .is_ok_and(|c| c.same_codec(options.compression))
                        && self.data.get(start..start + chunk.len()) == Some(chunk)
                });
            match reused {
                Some(j) => slots.push(Some(Packed {
                    info: self.blocks[j],
                    bytes: Cow::Borrowed(&self.source.raw[self.source.blocks[j].clone()]),
                })),
                None => {
                    slots.push(None);
                    todo.push((n, chunk));
                }
            }
        }
        let chunks: Vec<&[u8]> = todo.iter().map(|(_, c)| *c).collect();
        let packed = compress_chunks_with(&chunks, options.compression, lzma)?;
        let mut stored_raw = 0;
        for ((n, chunk), bytes) in todo.into_iter().zip(packed) {
            // A codec that cannot beat the bytes it read wastes time and space: store the
            // chunk and label the block `None`, for every codec (LZMA included).
            let (mode, bytes) =
                if options.compression != Compression::None && bytes.len() >= chunk.len() {
                    stored_raw += 1;
                    (Compression::None, chunk.to_vec())
                } else {
                    (options.compression, bytes)
                };
            slots[n] = Some(Packed {
                info: BlockInfo {
                    uncompressed_size: u32::try_from(chunk.len()).context("block size")?,
                    compressed_size: u32::try_from(bytes.len()).context("block size")?,
                    flags: streamed | mode.flag_bits() as u16,
                },
                bytes: Cow::Owned(bytes),
            });
        }
        let blocks = slots
            .into_iter()
            .map(|s| s.ok_or_else(|| anyhow!("a block was not packed")))
            .collect::<Result<Vec<_>>>()?;
        Ok((blocks, stored_raw))
    }
}
