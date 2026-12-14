//! Dimension and allocation limits shared by all decoders.

use anyhow::{Result, anyhow, bail};

/// Largest accepted width or height.
pub const MAX_DIM: u32 = 16384;
/// Largest accepted pixel count (2^28).
pub const MAX_PIXELS: usize = 1 << 28;

/// Validate dimensions and return the pixel count (`width * height`).
pub fn check_dims(width: u32, height: u32) -> Result<usize> {
    if width == 0 || height == 0 {
        bail!("zero-sized texture {width}x{height}");
    }
    if width > MAX_DIM || height > MAX_DIM {
        bail!("texture {width}x{height} exceeds the {MAX_DIM} per-axis limit");
    }
    let px = usize::try_from(width)?
        .checked_mul(usize::try_from(height)?)
        .ok_or_else(|| anyhow!("pixel count of {width}x{height} overflows"))?;
    if px > MAX_PIXELS {
        bail!("texture {width}x{height} exceeds the {MAX_PIXELS} pixel limit");
    }
    Ok(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert_eq!(check_dims(16384, 16384).unwrap(), 1 << 28);
        assert!(check_dims(16385, 1).is_err());
        assert!(check_dims(1, 16385).is_err());
        assert!(check_dims(0, 1).is_err());
        assert!(check_dims(u32::MAX, u32::MAX).is_err());
    }
}
