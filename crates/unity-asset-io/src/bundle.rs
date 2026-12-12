//! The UnityFS container: header, block table, directory and the nodes inside.

use crate::compression::{decompress, decompress_blocks, BlockJob, Compression};
use crate::reader::Reader;
use crate::serialized::SerializedFile;
use crate::version;
use anyhow::{anyhow, bail, Context, Result};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// Directory-node flag: the node is a SerializedFile (otherwise a loose resource).
pub const NODE_FLAG_SERIALIZED: u32 = 4;
/// Header flag: the block table and directory sit at the end of the file.
const FLAG_INFO_AT_END: u32 = 0x80;
/// Header flag: pad to 16 bytes after the inline block table.
const FLAG_INFO_PADDED: u32 = 0x200;
/// Sanity limit for the compressed directory (it is a few kilobytes in practice).
const MAX_INFO_SIZE: usize = 1 << 28;

/// The fixed fields at the start of a UnityFS file.
#[derive(Clone, Debug)]
pub struct BundleHeader {
    /// UnityFS format version (6, 7 or 8 in the wild).
    pub version: u32,
    /// Engine version string for the bundle format, e.g. `5.x.x`.
    pub unity_version: String,
    /// Engine revision that wrote the bundle, e.g. `2022.3.22f1`.
    pub unity_revision: String,
    /// Total file size declared by the header.
    pub size: i64,
    /// Compressed size of the block table + directory.
    pub compressed_info_size: u32,
    /// Uncompressed size of the block table + directory.
    pub uncompressed_info_size: u32,
    /// Header flags; the low six bits are the directory's compression type.
    pub flags: u32,
}

/// One compressed storage block.
#[derive(Clone, Copy, Debug)]
pub struct BlockInfo {
    /// Decoded size in bytes.
    pub uncompressed_size: u32,
    /// Stored size in bytes.
    pub compressed_size: u32,
    /// Block flags; the low six bits are the compression type.
    pub flags: u16,
}

/// One entry of the bundle directory: a SerializedFile or a loose resource.
#[derive(Clone, Debug)]
pub struct BundleNode {
    /// Node path, e.g. `CAB-0123.../CAB-0123...resS` or `CAB-0123...`.
    pub path: String,
    /// Node flags; see [`NODE_FLAG_SERIALIZED`].
    pub flags: u32,
    /// Offset inside the decompressed data stream.
    pub offset: u64,
    /// Size in bytes.
    pub size: u64,
}

impl BundleNode {
    /// `true` when the node holds a SerializedFile.
    pub fn is_serialized(&self) -> bool {
        self.flags & NODE_FLAG_SERIALIZED != 0
    }
}

/// The file as it was read: kept so unchanged compressed blocks can be written back as is.
pub(crate) struct Source {
    /// The whole input file.
    pub raw: Vec<u8>,
    /// The compressed block table + directory inside `raw`.
    pub info: Range<usize>,
    /// The block table + directory, decompressed.
    pub info_raw: Vec<u8>,
    /// The compressed bytes of each storage block inside `raw`.
    pub blocks: Vec<Range<usize>>,
}

/// An opened UnityFS bundle.
///
/// [`Bundle::header`], [`Bundle::blocks`], [`Bundle::nodes`] and [`Bundle::node_bytes`]
/// describe the container as it was read; edits (see `Bundle::edit`) change the
/// SerializedFiles returned by [`Bundle::files`] and show up in [`Bundle::to_bytes`].
/// A bundle opened with [`Bundle::from_vec_unparsed`] has no parsed files, and its
/// SerializedFile nodes are written back as the bytes they were read from.
pub struct Bundle {
    pub(crate) header: BundleHeader,
    pub(crate) blocks: Vec<BlockInfo>,
    pub(crate) nodes: Vec<BundleNode>,
    pub(crate) data: Arc<Vec<u8>>,
    pub(crate) files: Vec<SerializedFile>,
    pub(crate) source: Source,
    /// Whether the SerializedFiles were parsed (and should be re-serialized on write).
    pub(crate) parsed: bool,
}

impl Bundle {
    /// Read and parse the bundle at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Bundle> {
        let path = path.as_ref();
        let raw =
            std::fs::read(path).with_context(|| format!("reading bundle {}", path.display()))?;
        Bundle::from_vec(raw).with_context(|| format!("parsing bundle {}", path.display()))
    }

    /// Parse a bundle held in memory (the bytes are copied; see [`Bundle::from_vec`]).
    pub fn from_bytes(raw: &[u8]) -> Result<Bundle> {
        Bundle::from_vec(raw.to_vec())
    }

    /// Parse a bundle but leave its SerializedFiles unparsed: [`Bundle::files`] is empty and the nodes are
    /// read on demand with [`Bundle::node_bytes`].
    ///
    /// The container — the header, the block table, the nodes and the bytes they point at — is all some
    /// callers need, and a SerializedFile this crate cannot read (a newer version, a file a test built, a
    /// truncated one) would otherwise keep the whole bundle from opening. [`Bundle::to_bytes`] writes the
    /// SerializedFile nodes back from their original bytes.
    pub fn from_bytes_unparsed(raw: &[u8]) -> Result<Bundle> {
        Bundle::from_vec_unparsed(raw.to_vec())
    }

    /// The same, taking ownership of the bytes.
    pub fn from_vec_unparsed(raw: Vec<u8>) -> Result<Bundle> {
        Bundle::from_vec_with(raw, false)
    }

    /// Parse a bundle, taking ownership of its bytes (kept to reuse unchanged blocks).
    pub fn from_vec(raw: Vec<u8>) -> Result<Bundle> {
        Bundle::from_vec_with(raw, true)
    }

    /// The body of the two constructors: `read_files` decides whether the SerializedFiles are parsed now.
    fn from_vec_with(raw: Vec<u8>, read_files: bool) -> Result<Bundle> {
        let c = read_container(&raw)?;
        let (header, blocks, nodes) = (c.header, c.blocks, c.nodes);
        let source = Source {
            info: c.info,
            info_raw: c.info_raw,
            blocks: c.block_ranges,
            raw,
        };
        let data = Arc::new(c.data);
        let mut files = Vec::new();
        for node in nodes.iter().filter(|n| read_files && n.is_serialized()) {
            let range = node_range(node, data.len())?;
            let file = SerializedFile::parse_shared(&node.path, Arc::clone(&data), range)
                .with_context(|| format!("parsing SerializedFile {}", node.path))?;
            files.push(file);
        }
        Ok(Bundle {
            header,
            blocks,
            nodes,
            data,
            files,
            source,
            parsed: read_files,
        })
    }

    /// The bundle header.
    pub fn header(&self) -> &BundleHeader {
        &self.header
    }

    /// The storage block table.
    pub fn blocks(&self) -> &[BlockInfo] {
        &self.blocks
    }

    /// Every directory node (SerializedFiles and loose resources) in file order.
    pub fn nodes(&self) -> &[BundleNode] {
        &self.nodes
    }

    /// The parsed SerializedFiles, in directory order.
    pub fn files(&self) -> &[SerializedFile] {
        &self.files
    }

    /// Drop the directory nodes the callback gives `true` for, so their bytes are not written
    /// again (for example the `.resS` / `.resource` streams of a file whose objects are gone).
    ///
    /// Only loose resource nodes may be dropped: a SerializedFile node keeps its place so
    /// [`Bundle::files`] stays aligned with the directory. Returns how many nodes went.
    pub fn remove_resource_nodes<F>(&mut self, mut drop: F) -> usize
    where
        F: FnMut(&BundleNode) -> bool,
    {
        let resources = |nodes: &[BundleNode]| nodes.iter().filter(|n| !n.is_serialized()).count();
        let before = resources(&self.nodes);
        self.nodes.retain(|n| n.is_serialized() || !drop(n));
        before - resources(&self.nodes)
    }

    /// The raw bytes of a directory node.
    pub fn node_bytes(&self, node: &BundleNode) -> Option<&[u8]> {
        self.data.get(node_range(node, self.data.len()).ok()?)
    }

    /// The loose resource node called `name` (for example a `.resS` file).
    ///
    /// Matches the full node path first, then the last path component, so both
    /// `CAB-x.resS` and Unity's `archive:/CAB-x/CAB-x.resS` references resolve.
    pub fn resource(&self, name: &str) -> Option<&[u8]> {
        let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
        let wanted = base(name);
        let loose = || self.nodes.iter().filter(|n| !n.is_serialized());
        let node = loose()
            .find(|n| n.path == name)
            .or_else(|| loose().find(|n| base(&n.path) == wanted))?;
        self.node_bytes(node)
    }

    /// The 16-byte hash of the decompressed data stream that the block table carries.
    ///
    /// Unity 2022 writes zeros in the bundles measured here; [`crate::WriteOptions`] can
    /// copy a source's value back (the uploader keeps it, and so does the writer here).
    pub fn stream_hash(&self) -> Option<[u8; 16]> {
        self.source.info_raw.get(..16)?.try_into().ok()
    }

    /// The dictionary size recorded in the source's first LZMA block.
    ///
    /// This is the block the writer replaces when it repacks the bundle, so it is the
    /// dictionary the new block should be encoded with (Unity writes 512 KiB in the
    /// avatar bundles measured here, not the 8 MiB `lzma-rs` used to hard-code).
    pub fn lzma_dict(&self) -> Option<u32> {
        let index = self.blocks.iter().position(|b| {
            matches!(
                Compression::from_flags(u32::from(b.flags)),
                Ok(Compression::Lzma)
            )
        })?;
        let range = self.source.blocks.get(index)?;
        let packed = self.source.raw.get(range.clone())?;
        crate::lzma::dict_size(packed)
    }

    /// The compressed bytes of storage block `index`, as they were read.
    ///
    /// A writer that rebuilds the data stream can write a block whose contents did not
    /// change back exactly as it came instead of compressing it again; [`Bundle::block_bytes`]
    /// is the decoded form to compare against.
    #[must_use]
    pub fn packed_block(&self, index: usize) -> Option<&[u8]> {
        let range = self.source.blocks.get(index)?;
        self.source.raw.get(range.clone())
    }

    /// Block `index`, decompressed, as it was read.
    pub fn block_bytes(&self, index: usize) -> Option<Vec<u8>> {
        let block = self.blocks.get(index)?;
        let mode = Compression::from_flags(u32::from(block.flags)).ok()?;
        decompress(
            self.packed_block(index)?,
            block.uncompressed_size as usize,
            mode,
        )
        .ok()
    }

    /// Loose (non-SerializedFile) nodes with their bytes.
    pub fn resources(&self) -> impl Iterator<Item = (&BundleNode, &[u8])> {
        self.nodes
            .iter()
            .filter(|n| !n.is_serialized())
            .filter_map(|n| Some((n, self.node_bytes(n)?)))
    }
}

pub(crate) fn node_range(node: &BundleNode, len: usize) -> Result<std::ops::Range<usize>> {
    let start = usize::try_from(node.offset).ok();
    let end = node
        .offset
        .checked_add(node.size)
        .and_then(|e| usize::try_from(e).ok());
    match (start, end) {
        (Some(s), Some(e)) if s <= e && e <= len => Ok(s..e),
        _ => bail!(
            "node {} (offset {}, size {}) lies outside the data stream",
            node.path,
            node.offset,
            node.size
        ),
    }
}

struct Container {
    header: BundleHeader,
    blocks: Vec<BlockInfo>,
    nodes: Vec<BundleNode>,
    data: Vec<u8>,
    info: Range<usize>,
    info_raw: Vec<u8>,
    block_ranges: Vec<Range<usize>>,
}

fn read_container(raw: &[u8]) -> Result<Container> {
    let mut r = Reader::new(raw);
    let signature = r.cstr().context("reading the bundle signature")?;
    match signature.as_str() {
        "UnityFS" => {}
        "UnityWeb" | "UnityRaw" => {
            bail!("{signature} bundles (pre-5.3 container) are not supported; only UnityFS")
        }
        other => bail!("not a Unity bundle (signature {other:?})"),
    }
    let version = r.be_u32()?;
    let unity_version = r.cstr()?;
    let unity_revision = r.cstr()?;
    let size = r.be_i64()?;
    let compressed_info_size = r.be_u32()?;
    let uncompressed_info_size = r.be_u32()?;
    let flags = r.be_u32()?;
    if version >= 7 {
        r.align(16);
    }
    let header = BundleHeader {
        version,
        unity_version,
        unity_revision,
        size,
        compressed_info_size,
        uncompressed_info_size,
        flags,
    };
    let comp = compressed_info_size as usize;
    let uncomp = uncompressed_info_size as usize;
    if comp > MAX_INFO_SIZE || uncomp > MAX_INFO_SIZE {
        bail!("implausible block table size ({comp} compressed, {uncomp} uncompressed)");
    }
    let info_range = if flags & FLAG_INFO_AT_END != 0 {
        let start = raw
            .len()
            .checked_sub(comp)
            .ok_or_else(|| anyhow!("block table larger than the file"))?;
        start..raw.len()
    } else {
        let start = r.pos();
        r.take(comp)?;
        start..start + comp
    };
    let info_raw = &raw[info_range.clone()];
    if flags & FLAG_INFO_PADDED != 0 {
        r.align(16);
    }
    let info = decompress(info_raw, uncomp, Compression::from_flags(flags)?)
        .context("decompressing the block table")?;
    let BlockTable {
        blocks,
        nodes,
        offsets,
    } = read_block_table(&info, version)?;
    let data_base = r.pos();
    let mut jobs = Vec::with_capacity(blocks.len());
    let mut block_ranges = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        if let Some(offset) = offsets[i] {
            // Unity 6 (bundle version 9): every block records where it starts, so the gap
            // between blocks (alignment padding) is skipped instead of read as a block.
            // Source: UnityPy `BundleFile.decompress_block` (see `crate::version`).
            let target = usize::try_from(offset).context("block offset")?;
            let here = r.pos() - data_base;
            if target < here {
                bail!("block {i} starts at {target}, behind the previous block ({here})");
            }
            r.skip(target - here)?;
        }
        block_ranges.push(r.pos()..r.pos() + b.compressed_size as usize);
        jobs.push(BlockJob {
            src: r
                .take(b.compressed_size as usize)
                .context("reading a storage block")?,
            size: b.uncompressed_size as usize,
            mode: Compression::from_flags(u32::from(b.flags))?,
        });
    }
    let data = decompress_blocks(&jobs).context("decompressing storage blocks")?;
    Ok(Container {
        header,
        blocks,
        nodes,
        data,
        info: info_range,
        info_raw: info,
        block_ranges,
    })
}

/// A block table as read: the blocks, the directory, and each block's recorded offset
/// (`Some` from bundle version 9 on, where every block says where it starts).
struct BlockTable {
    blocks: Vec<BlockInfo>,
    nodes: Vec<BundleNode>,
    offsets: Vec<Option<u64>>,
}

/// The block table + directory, plus each block's recorded offset (bundle version 9+).
fn read_block_table(info: &[u8], version: u32) -> Result<BlockTable> {
    let mut r = Reader::new(info);
    r.skip(16)?; // hash of the uncompressed data stream
    let block_count = r.be_i32()?;
    if block_count < 0 || block_count as usize > info.len() {
        bail!("implausible block count {block_count}");
    }
    let mut blocks = Vec::with_capacity(block_count as usize);
    let mut offsets = Vec::with_capacity(block_count as usize);
    for _ in 0..block_count {
        blocks.push(BlockInfo {
            uncompressed_size: r.be_u32()?,
            compressed_size: r.be_u32()?,
            flags: r.be_u16()?,
        });
        // Unity 6 (bundle version 9): a `u64` absolute offset follows the flags.
        offsets.push(if version >= version::BLOCK_OFFSETS {
            Some(r.be_u64()?)
        } else {
            None
        });
    }
    let node_count = r.be_i32()?;
    if node_count < 0 || node_count as usize > info.len() {
        bail!("implausible node count {node_count}");
    }
    let mut nodes = Vec::with_capacity(node_count as usize);
    for _ in 0..node_count {
        let offset = r.be_i64()?;
        let size = r.be_i64()?;
        let flags = r.be_u32()?;
        let path = r.cstr()?;
        if offset < 0 || size < 0 {
            bail!("node {path} has a negative offset or size");
        }
        nodes.push(BundleNode {
            path,
            flags,
            offset: offset as u64,
            size: size as u64,
        });
    }
    Ok(BlockTable {
        blocks,
        nodes,
        offsets,
    })
}
