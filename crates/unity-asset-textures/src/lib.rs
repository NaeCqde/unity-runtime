//! Decode Unity texture formats to tightly packed RGBA8.
//!
//! # Orientation
//!
//! [`decode`] returns rows in Unity's memory order: **bottom-up** (row 0 is
//! the bottom of the image). PNG and most image APIs want **top-down** rows,
//! so call [`flip_rows`] on the output before encoding.

mod astc;
mod bc;
mod crunch;
mod flip;
mod format;
mod limits;
mod pvrtc;
mod simple;

#[cfg(test)]
mod tests;

pub use flip::flip_rows;
pub use format::Format;

use anyhow::{Result, bail};

/// Decode `data` of `format` into RGBA8 rows (`width * height * 4` bytes, no padding).
///
/// Input is one mip level in Unity's memory layout (rows bottom-up; this
/// function does not flip, see [`flip_rows`]). Dimensions above 16384 per axis
/// or 2^28 pixels are rejected.
pub fn decode(format: Format, width: u32, height: u32, data: &[u8]) -> Result<Vec<u8>> {
    let pixels = limits::check_dims(width, height)?;
    let need = format.data_len(width, height)?;
    if data.len() < need {
        bail!(
            "{format:?} {width}x{height} needs {need} bytes, got {}",
            data.len()
        );
    }
    if format.is_crunched() {
        return crunch::decode(format, width, height, data);
    }
    if let Some(out) = simple::decode(format, pixels, &data[..need]) {
        return Ok(out);
    }
    if let Some(out) = pvrtc::decode(format, width, height, data) {
        return out;
    }
    if let Some(out) = bc::decode(format, width, height, data) {
        return out;
    }
    match astc::decode(format, width, height, data) {
        Some(out) => out,
        None => bail!("unsupported format {format:?}"),
    }
}
