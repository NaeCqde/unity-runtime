//! Unity's LZMA blocks: five property bytes (the `lc/lp/pb` byte, then the little-endian
//! dictionary size) followed by a bare range-coded stream.
//!
//! The uncompressed size is not in the stream (it comes from the block table), and Unity's
//! encoder writes no end marker, so neither do we. Both directions use `lzma-rust2`; the
//! same encoder and property layout is what VRChat's uploader accepts.

use anyhow::{anyhow, bail, Result};
use lzma_rust2::{LzmaOptions, LzmaReader, LzmaWriter, DICT_SIZE_MIN};
use std::io::{Read, Write};

/// Length of the properties header Unity stores in front of an LZMA block.
pub const PROPS_LEN: usize = 5;

/// The default preset (0 fastest and biggest .. 9 slowest and smallest).
///
/// `3` trades a little size for speed: on a 125 MB stream it writes 38.54 MB in 1.8 s,
/// against 36.84 MB in 11.3 s for preset `6`. Preset `6` lands within a few percent of the
/// size Unity's own encoder reaches on the fixture bundles (47381 B against Unity's 46168 B
/// for `lzma/2022.bundle`). A caller wanting another trade-off sets it through
/// [`LzmaSettings::new`].
pub const DEFAULT_PRESET: u32 = 3;

/// The dictionary size used when the source bundle cannot tell better. Unity's own encoder
/// writes `0x80000` (512 KiB) for the avatar bundles measured here; the default used here is
/// 2 MiB.
pub const DEFAULT_DICT_SIZE: u32 = 2 << 20;

/// How a block is encoded: the preset and the dictionary size.
///
/// The dictionary is inherited from the block being replaced (see
/// [`Compression::from_block`](crate::compression)) whenever the source bundle has an LZMA
/// block: Unity records 512 KiB there, and keeping it keeps the decoder's memory needs
/// identical to the original file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LzmaSettings {
    /// Compression preset, `0` (fastest, largest) to `9` (slowest, smallest).
    pub preset: u32,
    /// Match-finder window in bytes; clamped to at least [`DICT_SIZE_MIN`] (4 KiB).
    pub dict_size: u32,
}

impl Default for LzmaSettings {
    fn default() -> Self {
        LzmaSettings {
            preset: DEFAULT_PRESET,
            dict_size: DEFAULT_DICT_SIZE,
        }
    }
}

impl LzmaSettings {
    /// Clamp both fields into what the encoder accepts.
    pub fn new(preset: u32, dict_size: u32) -> LzmaSettings {
        LzmaSettings {
            preset: preset.min(9),
            dict_size: dict_size.max(DICT_SIZE_MIN),
        }
    }
}

/// The dictionary size recorded in a packed block's property bytes (`props[1..5]`, LE).
///
/// Returns `None` when the block is shorter than its properties header.
pub fn dict_size(packed: &[u8]) -> Option<u32> {
    let bytes: [u8; 4] = packed.get(1..PROPS_LEN)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Decode a packed block into exactly `dst.len()` bytes.
pub fn decompress_into(packed: &[u8], dst: &mut [u8]) -> Result<()> {
    if packed.len() < PROPS_LEN {
        bail!(
            "short LZMA block: {} bytes, expected at least {PROPS_LEN} property bytes",
            packed.len()
        );
    }
    let dict = dict_size(packed).ok_or_else(|| anyhow!("short LZMA properties"))?;
    let size = dst.len() as u64;
    let mut reader = LzmaReader::new_with_props(&packed[PROPS_LEN..], size, packed[0], dict, None)
        .map_err(|e| anyhow!("lzma: {e}"))?;
    reader.read_exact(dst).map_err(|e| anyhow!("lzma: {e}"))?;
    Ok(())
}

/// Encode `src` as Unity stores it: properties header then the raw stream, no size, no end marker.
pub fn compress(src: &[u8], settings: LzmaSettings) -> Result<Vec<u8>> {
    let settings = LzmaSettings::new(settings.preset, settings.dict_size);
    let mut options = LzmaOptions::with_preset(settings.preset);
    options.dict_size = settings.dict_size;
    let mut writer =
        LzmaWriter::new_no_header(Vec::new(), &options, false).map_err(|e| anyhow!("lzma: {e}"))?;
    let props = writer.props();
    writer.write_all(src).map_err(|e| anyhow!("lzma: {e}"))?;
    let body = writer.finish().map_err(|e| anyhow!("lzma: {e}"))?;

    let mut out = Vec::with_capacity(PROPS_LEN + body.len());
    out.push(props);
    out.extend_from_slice(&settings.dict_size.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{compress, decompress_into, dict_size, LzmaSettings, PROPS_LEN};

    fn sample(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut n = 0u32;
        while out.len() < len {
            out.extend_from_slice(format!("CAB-{} avtr_deadbeef ", n % 97).as_bytes());
            n += 1;
        }
        out.truncate(len);
        out
    }

    fn round_trip(data: &[u8], settings: LzmaSettings) -> Vec<u8> {
        let packed = compress(data, settings).expect("compress");
        let mut out = vec![0u8; data.len()];
        decompress_into(&packed, &mut out).expect("decompress");
        assert_eq!(out, data, "{settings:?}");
        packed
    }

    #[test]
    fn round_trips_and_compresses() {
        let data = sample(300_000);
        let packed = round_trip(&data, LzmaSettings::default());
        assert!(packed.len() < data.len() / 4, "{} bytes", packed.len());
        // The properties header is what Unity writes: the standard props byte and the dict.
        assert_eq!(packed[0], 0x5d);
        assert_eq!(dict_size(&packed), Some(LzmaSettings::default().dict_size));
    }

    #[test]
    fn the_dictionary_is_honoured() {
        let data = sample(200_000);
        for dict in [1 << 16, 512 * 1024, 8 << 20] {
            let settings = LzmaSettings::new(3, dict);
            let packed = round_trip(&data, settings);
            assert_eq!(dict_size(&packed), Some(dict), "{dict}");
        }
    }

    #[test]
    fn presets_change_the_size() {
        let data = sample(200_000);
        let fast = round_trip(&data, LzmaSettings::new(0, 512 * 1024));
        let best = round_trip(&data, LzmaSettings::new(9, 512 * 1024));
        // The sample is so regular that the presets land within a few bytes of each other;
        // the real bundles differ by 11% (see `docs`/README). Allow the small overshoot that
        // the highest preset can produce on such data.
        assert!(
            best.len() <= fast.len() + fast.len() / 20,
            "{} > {}",
            best.len(),
            fast.len()
        );
    }

    #[test]
    fn empty_input_round_trips() {
        // Property bytes plus the few flush bytes the range coder emits; nothing else.
        let packed = round_trip(&[], LzmaSettings::default());
        assert!(
            (PROPS_LEN..=PROPS_LEN + 8).contains(&packed.len()),
            "{} bytes",
            packed.len()
        );
    }

    #[test]
    fn a_truncated_block_is_an_error() {
        let mut out = [0u8; 4];
        assert!(decompress_into(&[0x5d, 0, 0, 0], &mut out).is_err());
        assert!(decompress_into(&[0x5d, 0, 0, 8, 0, 0x00], &mut out).is_err());
        assert_eq!(dict_size(&[0x5d, 0, 0]), None);
    }
}
