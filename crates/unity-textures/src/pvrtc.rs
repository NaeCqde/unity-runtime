//! PVRTC 2bpp / 4bpp via `texture2ddecoder::decode_pvrtc`.

use anyhow::{Result, anyhow, bail};

use crate::bc::bgra_u32_to_rgba;
use crate::format::Format;

fn pvrtc(is_2bpp: bool, w: u32, h: u32, data: &[u8]) -> Result<Vec<u8>> {
    let pixels = crate::limits::check_dims(w, h)?;
    let (bw, bh, _) = if is_2bpp {
        Format::Pvrtc2bpp
    } else {
        Format::Pvrtc4bpp
    }
    .block_layout();
    // The crate needs a power-of-two block grid (Unity PVRTC textures are
    // power-of-two squares); check here so bad input is an error, not a panic.
    if !w.div_ceil(bw).is_power_of_two() || !h.div_ceil(bh).is_power_of_two() {
        bail!("PVRTC {w}x{h}: block grid must be a power of two");
    }
    let mut buf = vec![0u32; pixels];
    texture2ddecoder::decode_pvrtc(
        data,
        usize::try_from(w)?,
        usize::try_from(h)?,
        &mut buf,
        is_2bpp,
    )
    .map_err(|e| anyhow!("PVRTC decode failed: {e}"))?;
    Ok(bgra_u32_to_rgba(&buf))
}

/// Decode PVRTC, or `None` if `format` is not PVRTC.
pub fn decode(format: Format, w: u32, h: u32, data: &[u8]) -> Option<Result<Vec<u8>>> {
    match format {
        Format::Pvrtc2bpp => Some(pvrtc(true, w, h, data)),
        Format::Pvrtc4bpp => Some(pvrtc(false, w, h, data)),
        _ => None,
    }
}
