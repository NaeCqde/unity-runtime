//! Uncompressed formats -> RGBA8.

use crate::format::Format;

/// Convert an IEEE half float (bits) to f32.
fn half_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = match (exp, man) {
        (0, 0) => sign,
        (0, _) => {
            // subnormal: normalise
            let shift = man.leading_zeros() - 21; // man has 10 bits
            let man = (man << shift) & 0x3ff;
            sign | ((113 - shift) << 23) | (man << 13)
        }
        (0x1f, _) => sign | 0x7f80_0000 | (man << 13),
        _ => sign | ((exp + 112) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

fn float_to_u8(v: f32) -> u8 {
    // NaN -> 0 via clamp semantics below; value is within 0..=255 so cast is exact.
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    (v * 255.0).round() as u8
}

/// Expand an n-bit channel value to 8 bits by bit replication.
fn expand(v: u16, bits: u32) -> u8 {
    let max = (1u32 << bits) - 1;
    u8::try_from((u32::from(v) * 255 + max / 2) / max).unwrap_or(255)
}

fn map_pixels(data: &[u8], n: usize, out: &mut Vec<u8>, f: impl Fn(&[u8]) -> [u8; 4]) {
    for px in data.chunks_exact(n) {
        out.extend_from_slice(&f(px));
    }
}

fn half(px: &[u8], i: usize) -> u8 {
    float_to_u8(half_to_f32(le16(&px[i * 2..])))
}

fn float(px: &[u8], i: usize) -> u8 {
    let b = &px[i * 4..i * 4 + 4];
    float_to_u8(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn le16(px: &[u8]) -> u16 {
    u16::from_le_bytes([px[0], px[1]])
}

/// Decode an uncompressed format. `pixels` is `width * height`.
pub fn decode(format: Format, pixels: usize, data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(pixels * 4);
    match format {
        Format::Alpha8 => map_pixels(data, 1, &mut out, |p| [255, 255, 255, p[0]]),
        Format::R8 => map_pixels(data, 1, &mut out, |p| [p[0], 0, 0, 255]),
        Format::Rgb24 => map_pixels(data, 3, &mut out, |p| [p[0], p[1], p[2], 255]),
        Format::Rgba32 => map_pixels(data, 4, &mut out, |p| [p[0], p[1], p[2], p[3]]),
        // ARGB32 stores A,R,G,B in memory (AssetStudio DecodeARGB32, Pillow unpackARGB).
        Format::Argb32 => map_pixels(data, 4, &mut out, |p| [p[1], p[2], p[3], p[0]]),
        Format::Bgra32 => map_pixels(data, 4, &mut out, |p| [p[2], p[1], p[0], p[3]]),
        // Confirmed against primary sources (see LAYOUT_FACTS.md): a little-endian u16 with
        // R in bits 15..12, G in 11..8, B in 7..4 and A in 3..0, each nibble expanded by *17.
        // AssetStudio DecodeRGBA4444 (`0xf000 >> 12`) and UnityPy's Pillow "RGBA;4B" unpack
        // with the (3, 2, 1, 0) swap agree.
        Format::Rgba4444 => map_pixels(data, 2, &mut out, |p| {
            let v = le16(p);
            [
                expand(v >> 12, 4),
                expand((v >> 8) & 15, 4),
                expand((v >> 4) & 15, 4),
                expand(v & 15, 4),
            ]
        }),
        Format::Rgb565 => map_pixels(data, 2, &mut out, |p| {
            let v = le16(p);
            [
                expand(v >> 11, 5),
                expand((v >> 5) & 63, 6),
                expand(v & 31, 5),
                255,
            ]
        }),
        Format::R16 => map_pixels(data, 2, &mut out, |p| [p[1], 0, 0, 255]),
        Format::RgbaHalf => map_pixels(data, 8, &mut out, |p| {
            [half(p, 0), half(p, 1), half(p, 2), half(p, 3)]
        }),
        Format::Rg16 => map_pixels(data, 2, &mut out, |p| [p[0], p[1], 0, 255]),
        Format::RHalf => map_pixels(data, 2, &mut out, |p| [half(p, 0), 0, 0, 255]),
        Format::RgHalf => map_pixels(data, 4, &mut out, |p| [half(p, 0), half(p, 1), 0, 255]),
        Format::RFloat => map_pixels(data, 4, &mut out, |p| [float(p, 0), 0, 0, 255]),
        Format::RgFloat => map_pixels(data, 8, &mut out, |p| [float(p, 0), float(p, 1), 0, 255]),
        Format::RgbaFloat => map_pixels(data, 16, &mut out, |p| {
            [float(p, 0), float(p, 1), float(p, 2), float(p, 3)]
        }),
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_values() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24)); // smallest subnormal
        assert!(half_to_f32(0x7e00).is_nan());
        assert_eq!(half_to_f32(0x7c00), f32::INFINITY);
    }

    #[test]
    fn rgba_half_clamps() {
        // R=1.0, G=0.5, B=-2.0 (clamp 0), A=inf (clamp 255)
        let data = [0x00, 0x3c, 0x00, 0x38, 0x00, 0xc0, 0x00, 0x7c];
        assert_eq!(
            decode(Format::RgbaHalf, 1, &data).unwrap(),
            [255, 128, 0, 255]
        );
    }

    #[test]
    fn byte_orders() {
        let d = [1, 2, 3, 4];
        assert_eq!(decode(Format::Rgba32, 1, &d).unwrap(), [1, 2, 3, 4]);
        assert_eq!(decode(Format::Argb32, 1, &d).unwrap(), [2, 3, 4, 1]);
        assert_eq!(decode(Format::Bgra32, 1, &d).unwrap(), [3, 2, 1, 4]);
        assert_eq!(decode(Format::Rgb24, 1, &d[..3]).unwrap(), [1, 2, 3, 255]);
        assert_eq!(decode(Format::R8, 1, &[9]).unwrap(), [9, 0, 0, 255]);
        assert_eq!(decode(Format::Alpha8, 1, &[9]).unwrap(), [255, 255, 255, 9]);
    }

    #[test]
    fn packed_16_bit() {
        // 0xF800 = pure red 565
        assert_eq!(
            decode(Format::Rgb565, 1, &[0x00, 0xf8]).unwrap(),
            [255, 0, 0, 255]
        );
        // 0x07E0 = pure green
        assert_eq!(
            decode(Format::Rgb565, 1, &[0xe0, 0x07]).unwrap(),
            [0, 255, 0, 255]
        );
        // 0xF00F = R=15, A=15 -> red opaque
        assert_eq!(
            decode(Format::Rgba4444, 1, &[0x0f, 0xf0]).unwrap(),
            [255, 0, 0, 255]
        );
        // 0x8421: R=8 -> 136, G=4 -> 68, B=2 -> 34, A=1 -> 17
        assert_eq!(
            decode(Format::Rgba4444, 1, &[0x21, 0x84]).unwrap(),
            [136, 68, 34, 17]
        );
        // R16 0xABCD -> high byte
        assert_eq!(
            decode(Format::R16, 1, &[0xcd, 0xab]).unwrap(),
            [0xab, 0, 0, 255]
        );
    }
}
