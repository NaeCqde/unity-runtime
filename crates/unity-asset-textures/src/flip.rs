//! Row flipping for RGBA8 output.

use anyhow::{Result, anyhow, bail};

/// Flip an RGBA8 image vertically in place (bottom-up <-> top-down).
///
/// `buf` must hold exactly `width * height * 4` bytes.
pub fn flip_rows(buf: &mut [u8], width: u32, height: u32) -> Result<()> {
    let stride = usize::try_from(width)?
        .checked_mul(4)
        .ok_or_else(|| anyhow!("row size overflows"))?;
    let rows = usize::try_from(height)?;
    let total = stride
        .checked_mul(rows)
        .ok_or_else(|| anyhow!("image size overflows"))?;
    if buf.len() != total {
        bail!(
            "flip_rows: buffer is {} bytes, expected {total} for {width}x{height}",
            buf.len()
        );
    }
    if stride == 0 {
        return Ok(());
    }
    for y in 0..rows / 2 {
        let (top, bottom) = buf.split_at_mut((rows - 1 - y) * stride);
        top[y * stride..(y + 1) * stride].swap_with_slice(&mut bottom[..stride]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flips_odd_and_even_heights() {
        let mut a: Vec<u8> = (0..3u8).flat_map(|r| [r; 8]).collect(); // 2x3
        flip_rows(&mut a, 2, 3).unwrap();
        assert_eq!(&a[..8], &[2; 8]);
        assert_eq!(&a[8..16], &[1; 8]);
        assert_eq!(&a[16..], &[0; 8]);
        let mut b: Vec<u8> = (0..2u8).flat_map(|r| [r; 4]).collect(); // 1x2
        flip_rows(&mut b, 1, 2).unwrap();
        assert_eq!(b, [1, 1, 1, 1, 0, 0, 0, 0]);
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(flip_rows(&mut [0; 7], 1, 2).is_err());
    }
}
