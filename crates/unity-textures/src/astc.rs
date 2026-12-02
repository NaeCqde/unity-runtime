//! ASTC (LDR), ETC/EAC and ATC decoding via the `texture2ddecoder` crate.

use anyhow::{Result, anyhow};

use crate::bc::{bgra_u32_to_rgba, run};
use crate::format::Format;

fn astc(n: usize, w: u32, h: u32, data: &[u8]) -> Result<Vec<u8>> {
    let pixels = crate::limits::check_dims(w, h)?;
    let (w, h) = (usize::try_from(w)?, usize::try_from(h)?);
    let mut buf = vec![0u32; pixels];
    texture2ddecoder::decode_astc(data, w, h, n, n, &mut buf)
        .map_err(|e| anyhow!("ASTC decode failed: {e}"))?;
    Ok(bgra_u32_to_rgba(&buf))
}

/// Decode ASTC / ETC2, or `None` if `format` is not one of them.
pub fn decode(format: Format, w: u32, h: u32, data: &[u8]) -> Option<Result<Vec<u8>>> {
    Some(match format {
        f if f.astc_footprint().is_some() => astc(f.astc_footprint()?, w, h, data),
        Format::Etc1 => run(texture2ddecoder::decode_etc1, w, h, data),
        Format::EacR => run(texture2ddecoder::decode_eacr, w, h, data),
        Format::EacRSigned => run(texture2ddecoder::decode_eacr_signed, w, h, data),
        Format::EacRg => run(texture2ddecoder::decode_eacrg, w, h, data),
        Format::AtcRgb4 => run(texture2ddecoder::decode_atc_rgb4, w, h, data),
        Format::AtcRgba8 => run(texture2ddecoder::decode_atc_rgba8, w, h, data),
        Format::Etc2Rgb => run(texture2ddecoder::decode_etc2_rgb, w, h, data),
        Format::Etc2Rgba1 => run(texture2ddecoder::decode_etc2_rgba1, w, h, data),
        Format::Etc2Rgba8 => run(texture2ddecoder::decode_etc2_rgba8, w, h, data),
        _ => return None,
    })
}
