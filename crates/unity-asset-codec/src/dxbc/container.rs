//! DXBC container: header, chunk table and the scan for containers inside a blob.

use anyhow::{anyhow, bail, Result};

pub const MAGIC: [u8; 4] = *b"DXBC";

/// A DXBC container: checksum, declared size, chunk table.
#[derive(Clone, Debug)]
pub struct Container<'a> {
    pub checksum: [u8; 16],
    pub total_size: u32,
    pub chunks: Vec<Chunk<'a>>,
}

#[derive(Clone, Debug)]
pub struct Chunk<'a> {
    pub fourcc: [u8; 4],
    pub data: &'a [u8],
}

impl Container<'_> {
    /// Payload of the chunk with the given four-character code.
    pub fn chunk(&self, fourcc: &[u8; 4]) -> Option<&[u8]> {
        self.chunks
            .iter()
            .find(|c| &c.fourcc == fourcc)
            .map(|c| c.data)
    }

    /// Offset and size of every chunk, as read from the table.
    pub fn chunk_table(&self) -> Vec<([u8; 4], usize)> {
        self.chunks
            .iter()
            .map(|c| (c.fourcc, c.data.len()))
            .collect()
    }
}

fn word(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Parse the container starting at `at` (`d` must start with `DXBC`).
pub fn parse_container(d: &[u8], at: usize) -> Result<Container<'_>> {
    let d = d
        .get(at..)
        .ok_or_else(|| anyhow!("container offset {at} beyond input"))?;
    if d.len() < 32 || d[..4] != MAGIC {
        bail!("no DXBC magic at {at}");
    }
    let mut checksum = [0u8; 16];
    checksum.copy_from_slice(&d[4..20]);
    let marker = word(d, 20).ok_or_else(|| anyhow!("truncated header"))?;
    if marker != 1 {
        bail!("unexpected header word {marker:#x}");
    }
    let total_size = word(d, 24).ok_or_else(|| anyhow!("truncated size"))?;
    let count = word(d, 28).ok_or_else(|| anyhow!("truncated chunk count"))? as usize;
    if count > 64 {
        bail!("implausible chunk count {count}");
    }
    let end = (total_size as usize).min(d.len());
    let mut chunks = Vec::with_capacity(count);
    for i in 0..count {
        let off = word(d, 32 + 4 * i).ok_or_else(|| anyhow!("truncated chunk table"))? as usize;
        if off + 8 > end {
            bail!("chunk {i} offset {off} outside container");
        }
        let mut fourcc = [0u8; 4];
        fourcc.copy_from_slice(&d[off..off + 4]);
        let size = word(d, off + 4).ok_or_else(|| anyhow!("truncated chunk {i}"))? as usize;
        if off + 8 + size > end {
            bail!("chunk {i} payload {size} outside container");
        }
        chunks.push(Chunk {
            fourcc,
            data: &d[off + 8..off + 8 + size],
        });
    }
    Ok(Container {
        checksum,
        total_size,
        chunks,
    })
}

/// Every valid container in `d`, found by the magic (the shader blob is a packed stream of
/// keyword strings and programs, so the programs are not at fixed offsets).
pub fn find_containers(d: &[u8]) -> Vec<Container<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = find_magic(d, at) {
        match parse_container(d, i) {
            Ok(c) => {
                let step = (c.total_size as usize).max(4);
                out.push(c);
                at = i + step;
            }
            Err(_) => at = i + 4,
        }
    }
    out
}

fn find_magic(d: &[u8], from: usize) -> Option<usize> {
    if from >= d.len() {
        return None;
    }
    d[from..]
        .windows(4)
        .position(|w| w == MAGIC)
        .map(|i| from + i)
}
