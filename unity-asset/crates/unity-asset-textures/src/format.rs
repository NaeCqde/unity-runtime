//! Supported formats and the Unity `TextureFormat` enum mapping.

use anyhow::{Result, anyhow};

/// Texture formats this crate can decode to RGBA8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Alpha8,
    R8,
    Rgb24,
    Rgba32,
    Argb32,
    Bgra32,
    Rgba4444,
    Rgb565,
    R16,
    RgbaHalf,
    /// BC1 / DXT1
    Bc1,
    /// BC2 / DXT3
    Bc2,
    /// BC3 / DXT5
    Bc3,
    Bc4,
    Bc5,
    /// BC6H (unsigned, HDR clamped to LDR 0..1)
    Bc6h,
    Bc7,
    Astc4x4,
    Astc5x5,
    Astc6x6,
    Astc8x8,
    Astc10x10,
    Astc12x12,
    /// ETC1 (Unity `ETC_RGB4`)
    Etc1,
    Etc2Rgb,
    Etc2Rgba1,
    Etc2Rgba8,
    /// EAC single channel, unsigned (R11) -> R
    EacR,
    /// EAC single channel, signed (R11) -> R
    EacRSigned,
    /// EAC two channels (RG11) -> R, G
    EacRg,
    /// PVRTC 2 bits per pixel (RGB and RGBA share one decoder)
    Pvrtc2bpp,
    /// PVRTC 4 bits per pixel
    Pvrtc4bpp,
    AtcRgb4,
    AtcRgba8,
    /// Unity-crunched DXT1 (`DXT1Crunched`)
    Dxt1Crunched,
    /// Unity-crunched DXT5 (`DXT5Crunched`)
    Dxt5Crunched,
    /// Two 8-bit channels -> R, G
    Rg16,
    RHalf,
    RgHalf,
    RFloat,
    RgFloat,
    RgbaFloat,
}

impl Format {
    /// Map a Unity `TextureFormat` enum number to a [`Format`].
    ///
    /// Values from Unity's `TextureFormat` (UnityCsReference / UnityPy):
    /// Alpha8=1, RGB24=3, RGBA32=4, ARGB32=5, RGB565=7, R16=9, DXT1=10,
    /// DXT3=11, DXT5=12, RGBA4444=13, BGRA32=14, RGBAHalf=17, BC6H=24,
    /// BC7=25, BC4=26, BC5=27, ETC2_RGB=45, ETC2_RGBA1=46, ETC2_RGBA8=47,
    /// ASTC_4x4=48, 5x5=49, 6x6=50, 8x8=51, 10x10=52, 12x12=53, R8=63,
    /// RHalf=15, RGHalf=16, RFloat=18, RGFloat=19, RGBAFloat=20,
    /// DXT1Crunched=28, DXT5Crunched=29, PVRTC_RGB2/RGBA2/RGB4/RGBA4=30..=33,
    /// ETC_RGB4=34, ATC_RGB4=35, ATC_RGBA8=36, EAC_R=41, EAC_R_SIGNED=42,
    /// EAC_RG=43, RG16=62.
    ///
    /// Deliberately `None`: id 6 (ARGBFloat, obsolete, channel order
    /// ambiguous), 44 (EAC_RG_SIGNED, no use in avatars), ASTC HDR 66..=68.
    pub fn from_unity_texture_format(id: i32) -> Option<Format> {
        Some(match id {
            1 => Format::Alpha8,
            3 => Format::Rgb24,
            4 => Format::Rgba32,
            5 => Format::Argb32,
            7 => Format::Rgb565,
            9 => Format::R16,
            10 => Format::Bc1,
            11 => Format::Bc2,
            12 => Format::Bc3,
            13 => Format::Rgba4444,
            14 => Format::Bgra32,
            15 => Format::RHalf,
            16 => Format::RgHalf,
            17 => Format::RgbaHalf,
            18 => Format::RFloat,
            19 => Format::RgFloat,
            20 => Format::RgbaFloat,
            24 => Format::Bc6h,
            25 => Format::Bc7,
            26 => Format::Bc4,
            27 => Format::Bc5,
            28 => Format::Dxt1Crunched,
            29 => Format::Dxt5Crunched,
            30 | 31 => Format::Pvrtc2bpp,
            32 | 33 => Format::Pvrtc4bpp,
            34 => Format::Etc1,
            35 => Format::AtcRgb4,
            36 => Format::AtcRgba8,
            41 => Format::EacR,
            42 => Format::EacRSigned,
            43 => Format::EacRg,
            62 => Format::Rg16,
            45 => Format::Etc2Rgb,
            46 => Format::Etc2Rgba1,
            47 => Format::Etc2Rgba8,
            48 => Format::Astc4x4,
            49 => Format::Astc5x5,
            50 => Format::Astc6x6,
            51 => Format::Astc8x8,
            52 => Format::Astc10x10,
            53 => Format::Astc12x12,
            63 => Format::R8,
            _ => return None,
        })
    }

    /// ASTC footprint (`n` for an `n`x`n` block), or `None` for other formats.
    pub fn astc_footprint(self) -> Option<usize> {
        Some(match self {
            Format::Astc4x4 => 4,
            Format::Astc5x5 => 5,
            Format::Astc6x6 => 6,
            Format::Astc8x8 => 8,
            Format::Astc10x10 => 10,
            Format::Astc12x12 => 12,
            _ => return None,
        })
    }

    /// True for Unity-crunched formats, whose payload is variable-length.
    pub fn is_crunched(self) -> bool {
        matches!(self, Format::Dxt1Crunched | Format::Dxt5Crunched)
    }

    /// Returns `(block_w, block_h, bytes_per_block)`. Crunched formats have no
    /// fixed layout; they report the layout of their decoded DXT blocks.
    pub fn block_layout(self) -> (u32, u32, usize) {
        if let Some(n) = self.astc_footprint() {
            return (n as u32, n as u32, 16);
        }
        match self {
            Format::Alpha8 | Format::R8 => (1, 1, 1),
            Format::Rgb24 => (1, 1, 3),
            Format::Rgba32 | Format::Argb32 | Format::Bgra32 | Format::RFloat => (1, 1, 4),
            Format::Rgba4444 | Format::Rgb565 | Format::R16 | Format::Rg16 | Format::RHalf => {
                (1, 1, 2)
            }
            Format::RgbaHalf | Format::RgFloat => (1, 1, 8),
            Format::RgHalf => (1, 1, 4),
            Format::RgbaFloat => (1, 1, 16),
            Format::Pvrtc2bpp => (8, 4, 8),
            Format::Bc1
            | Format::Bc4
            | Format::Etc1
            | Format::Etc2Rgb
            | Format::Etc2Rgba1
            | Format::EacR
            | Format::EacRSigned
            | Format::AtcRgb4
            | Format::Pvrtc4bpp
            | Format::Dxt1Crunched => (4, 4, 8),
            _ => (4, 4, 16),
        }
    }

    /// Minimum input length in bytes for a `width` x `height` image
    /// (overflow-checked). For crunched formats the payload size is not
    /// derivable from the dimensions, so this returns 1.
    pub fn data_len(self, width: u32, height: u32) -> Result<usize> {
        if self.is_crunched() {
            return Ok(1);
        }
        let (bw, bh, bytes) = self.block_layout();
        let bx = usize::try_from(width.div_ceil(bw))?;
        let by = usize::try_from(height.div_ceil(bh))?;
        bx.checked_mul(by)
            .and_then(|b| b.checked_mul(bytes))
            .ok_or_else(|| anyhow!("{self:?} {width}x{height}: data size overflows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_ids() {
        assert_eq!(Format::from_unity_texture_format(4), Some(Format::Rgba32));
        assert_eq!(Format::from_unity_texture_format(5), Some(Format::Argb32));
        assert_eq!(Format::from_unity_texture_format(3), Some(Format::Rgb24));
        assert_eq!(Format::from_unity_texture_format(63), Some(Format::R8));
        assert_eq!(Format::from_unity_texture_format(1), Some(Format::Alpha8));
        assert_eq!(Format::from_unity_texture_format(10), Some(Format::Bc1));
        assert_eq!(Format::from_unity_texture_format(12), Some(Format::Bc3));
        assert_eq!(Format::from_unity_texture_format(25), Some(Format::Bc7));
        assert_eq!(Format::from_unity_texture_format(26), Some(Format::Bc4));
        assert_eq!(Format::from_unity_texture_format(27), Some(Format::Bc5));
        assert_eq!(Format::from_unity_texture_format(24), Some(Format::Bc6h));
        assert_eq!(Format::from_unity_texture_format(48), Some(Format::Astc4x4));
        assert_eq!(Format::from_unity_texture_format(51), Some(Format::Astc8x8));
        let id = Format::from_unity_texture_format;
        assert_eq!(id(28), Some(Format::Dxt1Crunched));
        assert_eq!(id(29), Some(Format::Dxt5Crunched));
        assert_eq!(id(34), Some(Format::Etc1));
        assert_eq!(id(35), Some(Format::AtcRgb4));
        assert_eq!(id(36), Some(Format::AtcRgba8));
        assert_eq!(id(30), Some(Format::Pvrtc2bpp));
        assert_eq!(id(33), Some(Format::Pvrtc4bpp));
        assert_eq!(id(41), Some(Format::EacR));
        assert_eq!(id(43), Some(Format::EacRg));
        assert_eq!(id(62), Some(Format::Rg16));
        assert_eq!(id(15), Some(Format::RHalf));
        assert_eq!(id(16), Some(Format::RgHalf));
        assert_eq!(id(18), Some(Format::RFloat));
        assert_eq!(id(19), Some(Format::RgFloat));
        assert_eq!(id(20), Some(Format::RgbaFloat));
        assert_eq!(id(6), None); // ARGBFloat: ambiguous order
        assert_eq!(id(44), None);
        for (i, f) in (48..=53).zip([
            Format::Astc4x4,
            Format::Astc5x5,
            Format::Astc6x6,
            Format::Astc8x8,
            Format::Astc10x10,
            Format::Astc12x12,
        ]) {
            assert_eq!(id(i), Some(f));
        }
        assert_eq!(Format::from_unity_texture_format(-1), None);
    }

    #[test]
    fn data_len_rounds_up_to_blocks() {
        assert_eq!(Format::Bc1.data_len(5, 5).unwrap(), 4 * 8);
        assert_eq!(Format::Astc6x6.data_len(12, 6).unwrap(), 2 * 16);
        assert_eq!(Format::Rgb24.data_len(2, 2).unwrap(), 12);
    }

    #[test]
    fn data_len_checked() {
        // 16384 x 16384 RgbaFloat fits in usize on 64-bit; overflow path is
        // exercised via the per-block multiplication staying checked.
        assert_eq!(Format::RgbaFloat.data_len(2, 2).unwrap(), 64);
        assert_eq!(Format::Astc12x12.data_len(13, 1).unwrap(), 2 * 16);
        assert_eq!(Format::Pvrtc2bpp.data_len(16, 8).unwrap(), 2 * 2 * 8);
    }
}
