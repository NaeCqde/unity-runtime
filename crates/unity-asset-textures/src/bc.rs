//! BCn (DXT) decoding via the `texture2ddecoder` crate.

use anyhow::{Result, anyhow};

use crate::format::Format;

type BlockFn = fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;

/// Convert the crate's packed little-endian BGRA `u32` pixels to RGBA8 bytes.
pub(crate) fn bgra_u32_to_rgba(pixels: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for p in pixels {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    out
}

/// Run a `texture2ddecoder` image decoder and convert to RGBA8.
pub(crate) fn run(f: BlockFn, w: u32, h: u32, data: &[u8]) -> Result<Vec<u8>> {
    let pixels = crate::limits::check_dims(w, h)?;
    let (w, h) = (usize::try_from(w)?, usize::try_from(h)?);
    let mut buf = vec![0u32; pixels];
    f(data, w, h, &mut buf).map_err(|e| anyhow!("texture decode failed: {e}"))?;
    Ok(bgra_u32_to_rgba(&buf))
}

fn bc6h(data: &[u8], w: usize, h: usize, img: &mut [u32]) -> std::result::Result<(), &'static str> {
    texture2ddecoder::decode_bc6_unsigned(data, w, h, img)
}

/// Decode a BCn format, or `None` if `format` is not a BC format.
pub fn decode(format: Format, w: u32, h: u32, data: &[u8]) -> Option<Result<Vec<u8>>> {
    let f: BlockFn = match format {
        Format::Bc1 => texture2ddecoder::decode_bc1,
        Format::Bc2 => texture2ddecoder::decode_bc2,
        Format::Bc3 => texture2ddecoder::decode_bc3,
        Format::Bc4 => texture2ddecoder::decode_bc4,
        Format::Bc5 => texture2ddecoder::decode_bc5,
        Format::Bc6h => bc6h,
        Format::Bc7 => texture2ddecoder::decode_bc7,
        _ => return None,
    };
    Some(run(f, w, h, data))
}
