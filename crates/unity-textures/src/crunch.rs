//! Unity-crunched DXT1/DXT5 via `texture2ddecoder::decode_unity_crunch`.
//!
//! The crate unpacks the whole crunch stream (mip 0) and runs the matching
//! BC1/BC3 decoder, so it fits the whole-image API used here.

use anyhow::{Result, anyhow};

use crate::bc::bgra_u32_to_rgba;
use crate::format::Format;

pub fn decode(format: Format, w: u32, h: u32, data: &[u8]) -> Result<Vec<u8>> {
    let pixels = crate::limits::check_dims(w, h)?;
    let mut buf = vec![0u32; pixels];
    texture2ddecoder::decode_unity_crunch(data, usize::try_from(w)?, usize::try_from(h)?, &mut buf)
        .map_err(|e| anyhow!("{format:?} (crunch) decode failed: {e}"))?;
    Ok(bgra_u32_to_rgba(&buf))
}
