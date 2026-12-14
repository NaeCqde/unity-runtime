//! UnityFS block compression: none, LZMA, LZ4 and LZ4HC, decoded in parallel.

use crate::lzma::{self, LzmaSettings};
use anyhow::{anyhow, bail, Result};
use std::sync::Mutex;

/// Compression type stored in the low six bits of the bundle and block flags.
///
/// `Lz4` and `Lz4Hc` decode identically; they differ only in the label the file carries
/// (Unity writes `3` for the table of every measured bundle, whatever the blocks use) and,
/// on the compressing side, in how hard the encoder is asked to work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// Stored as is.
    None,
    /// Unity's LZMA variant: five property bytes then the raw stream.
    Lzma,
    /// LZ4 block format.
    Lz4,
    /// The same LZ4 block format, labelled as written by the high-compression encoder.
    Lz4Hc,
}

impl Compression {
    /// Decode the `flags & 0x3F` compression field.
    pub fn from_flags(flags: u32) -> Result<Compression> {
        match flags & 0x3F {
            0 => Ok(Compression::None),
            1 => Ok(Compression::Lzma),
            2 => Ok(Compression::Lz4),
            3 => Ok(Compression::Lz4Hc),
            m => bail!("unknown compression type {m}"),
        }
    }

    /// `true` for both LZ4 labels, which share one decoder and one encoder.
    pub fn is_lz4(self) -> bool {
        matches!(self, Compression::Lz4 | Compression::Lz4Hc)
    }

    /// `true` when the two labels mean the same codec (`Lz4` vs `Lz4Hc`).
    pub fn same_codec(self, other: Compression) -> bool {
        self == other || (self.is_lz4() && other.is_lz4())
    }

    /// The value stored in the low six bits of flags.
    pub fn flag_bits(self) -> u32 {
        match self {
            Compression::None => 0,
            Compression::Lzma => 1,
            Compression::Lz4 => 2,
            Compression::Lz4Hc => 3,
        }
    }

    /// A short name for reports: `none`, `lzma`, `lz4` or `lz4hc`.
    pub fn name(self) -> &'static str {
        match self {
            Compression::None => "none",
            Compression::Lzma => "lzma",
            Compression::Lz4 => "lz4",
            Compression::Lz4Hc => "lz4hc",
        }
    }
}

/// Decompress `src` into exactly `dst.len()` bytes.
///
/// A zero-length block that unpacks to zero bytes is accepted for every mode: a compressed flag on
/// an empty node carries no stream, and opening such a bundle should not fail.
pub fn decompress_into(src: &[u8], dst: &mut [u8], mode: Compression) -> Result<()> {
    if src.is_empty() && dst.is_empty() {
        return Ok(());
    }
    match mode {
        Compression::None => {
            if src.len() != dst.len() {
                bail!(
                    "stored block is {} bytes, expected {}",
                    src.len(),
                    dst.len()
                );
            }
            dst.copy_from_slice(src);
        }
        mode if mode.is_lz4() => {
            let n = lz4_flex::block::decompress_into(src, dst).map_err(|e| anyhow!("lz4: {e}"))?;
            if n != dst.len() {
                bail!("lz4 block produced {n} bytes, expected {}", dst.len());
            }
        }
        _ => lzma::decompress_into(src, dst)?,
    }
    Ok(())
}

/// Decompress `src` into a new vector of `size` bytes.
pub fn decompress(src: &[u8], size: usize, mode: Compression) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| anyhow!("cannot allocate {size} bytes for a decompressed block"))?;
    out.resize(size, 0);
    decompress_into(src, &mut out, mode)?;
    Ok(out)
}

/// One block of a bundle: its compressed bytes, its decoded size and its compression.
pub struct BlockJob<'a> {
    /// Compressed bytes.
    pub src: &'a [u8],
    /// Decoded size in bytes.
    pub size: usize,
    /// How `src` is compressed.
    pub mode: Compression,
}

/// Decode all blocks into one contiguous buffer using up to `available_parallelism` threads.
pub fn decompress_blocks(jobs: &[BlockJob<'_>]) -> Result<Vec<u8>> {
    let total = jobs
        .iter()
        .try_fold(0usize, |a, j| a.checked_add(j.size))
        .ok_or_else(|| anyhow!("block sizes overflow"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(total)
        .map_err(|_| anyhow!("cannot allocate {total} bytes for the decompressed stream"))?;
    out.resize(total, 0);
    let mut work: Vec<(&BlockJob<'_>, &mut [u8])> = Vec::with_capacity(jobs.len());
    let mut rest: &mut [u8] = &mut out;
    for job in jobs {
        let (head, tail) = rest.split_at_mut(job.size);
        work.push((job, head));
        rest = tail;
    }
    work.reverse();
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(work.len().max(1));
    let queue = Mutex::new(work);
    let failure: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let run = || loop {
        let item = queue.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let Some((job, dst)) = item else { break };
        if let Err(e) = decompress_into(job.src, dst, job.mode) {
            let mut slot = failure.lock().unwrap_or_else(|e| e.into_inner());
            slot.get_or_insert(e);
            break;
        }
    };
    if threads <= 1 {
        run();
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(run);
            }
        });
    }
    match failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// Compress `src` into one storage block of the given type, with the default LZMA settings.
///
/// LZ4 uses `lz4_flex`'s block encoder; the `Lz4Hc` label only changes the flag bits, not the
/// bytes. LZMA uses `lzma-rust2` (the encoder we verified against VRChat's uploader); its
/// output is the five property bytes followed by the raw stream, without the `.lzma` size.
pub fn compress(src: &[u8], mode: Compression) -> Result<Vec<u8>> {
    compress_with(src, mode, LzmaSettings::default())
}

/// [`compress`] with explicit LZMA settings (preset and dictionary size).
pub fn compress_with(src: &[u8], mode: Compression, settings: LzmaSettings) -> Result<Vec<u8>> {
    match mode {
        Compression::None => Ok(src.to_vec()),
        mode if mode.is_lz4() => Ok(lz4_flex::block::compress(src)),
        _ => lzma::compress(src, settings),
    }
}

/// Compress every chunk with `mode`, one result per input, using all cores.
pub fn compress_chunks(chunks: &[&[u8]], mode: Compression) -> Result<Vec<Vec<u8>>> {
    compress_chunks_with(chunks, mode, LzmaSettings::default())
}

/// [`compress_chunks`] with explicit LZMA settings.
pub fn compress_chunks_with(
    chunks: &[&[u8]],
    mode: Compression,
    settings: LzmaSettings,
) -> Result<Vec<Vec<u8>>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<Vec<u8>>>>> =
        Mutex::new((0..chunks.len()).map(|_| None).collect());
    let run = || loop {
        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(chunk) = chunks.get(i) else { break };
        let packed = compress_with(chunk, mode, settings);
        let mut slots = results.lock().unwrap_or_else(|e| e.into_inner());
        slots[i] = Some(packed);
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(chunks.len().max(1));
    if threads <= 1 {
        run();
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(run);
            }
        });
    }
    let slots = results.into_inner().unwrap_or_else(|e| e.into_inner());
    slots
        .into_iter()
        .map(|slot| slot.unwrap_or_else(|| Err(anyhow!("a compression worker did not finish"))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{decompress, decompress_blocks, BlockJob, Compression};

    #[test]
    fn an_empty_compressed_block_decompresses_to_nothing() {
        let out = decompress(&[], 0, Compression::Lz4).unwrap();
        assert!(out.is_empty());
        let out = decompress(&[], 0, Compression::Lzma).unwrap();
        assert!(out.is_empty());
    }
    use crate::lzma::{dict_size, LzmaSettings};

    #[test]
    fn stored_blocks_round_trip() {
        let a = [1u8, 2, 3];
        let b = [4u8, 5];
        let jobs = [
            BlockJob {
                src: &a,
                size: 3,
                mode: Compression::None,
            },
            BlockJob {
                src: &b,
                size: 2,
                mode: Compression::None,
            },
        ];
        assert_eq!(decompress_blocks(&jobs).unwrap(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn lz4_block_round_trip() {
        let raw = b"hello hello hello hello hello".to_vec();
        let packed = lz4_flex::block::compress(&raw);
        assert_eq!(
            decompress(&packed, raw.len(), Compression::Lz4).unwrap(),
            raw
        );
        assert_eq!(
            decompress(&packed, raw.len(), Compression::Lz4Hc).unwrap(),
            raw
        );
        assert!(decompress(&packed, raw.len() + 1, Compression::Lz4).is_err());
    }

    #[test]
    fn every_mode_round_trips() {
        let raw: Vec<u8> = (0..5000u32).flat_map(|i| (i % 97).to_le_bytes()).collect();
        for mode in [
            Compression::None,
            Compression::Lz4,
            Compression::Lz4Hc,
            Compression::Lzma,
        ] {
            let packed = super::compress(&raw, mode).unwrap();
            assert_eq!(
                decompress(&packed, raw.len(), mode).unwrap(),
                raw,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn lzma_uses_the_given_dictionary() {
        let raw: Vec<u8> = (0..5000u32).flat_map(|i| (i % 97).to_le_bytes()).collect();
        let settings = LzmaSettings::new(1, 1 << 16);
        let packed = super::compress_with(&raw, Compression::Lzma, settings).unwrap();
        assert_eq!(dict_size(&packed), Some(1 << 16));
        assert_eq!(
            decompress(&packed, raw.len(), Compression::Lzma).unwrap(),
            raw
        );
    }

    #[test]
    fn chunks_keep_their_order() {
        let a = vec![1u8; 1000];
        let b = vec![2u8; 10];
        let out = super::compress_chunks(&[&a, &b], Compression::Lz4).unwrap();
        assert_eq!(decompress(&out[0], 1000, Compression::Lz4).unwrap(), a);
        assert_eq!(decompress(&out[1], 10, Compression::Lz4).unwrap(), b);
    }

    #[test]
    fn flags_keep_the_lz4_label() {
        assert_eq!(Compression::from_flags(2).unwrap(), Compression::Lz4);
        assert_eq!(Compression::from_flags(3).unwrap(), Compression::Lz4Hc);
        assert_eq!(Compression::Lz4Hc.flag_bits(), 3);
        assert!(Compression::Lz4.same_codec(Compression::Lz4Hc));
        assert!(!Compression::Lz4.same_codec(Compression::Lzma));
    }

    #[test]
    fn unknown_mode_is_an_error() {
        assert!(Compression::from_flags(9).is_err());
    }
}
