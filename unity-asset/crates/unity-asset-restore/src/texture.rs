//! Texture2D → PNG bytes and the matching `TextureImporter` settings.

use anyhow::{bail, Result};
use unity_asset_io::Val;
use unity_asset_model::classes::texture::Texture2D;
use unity_asset_model::export::texture::{decode_image, encode_png, is_decodable};
use unity_asset_model::{Object, Resolver};
use unity_asset_package::TextureImport;

/// A decoded texture ready to be written.
pub struct PngAsset {
    /// 8-bit RGBA PNG.
    pub png: Vec<u8>,
    /// Importer settings taken from the Texture2D.
    pub import: TextureImport,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Decode the first mip of `obj` and read its sampler settings.
pub fn build(resolver: &Resolver<'_>, obj: &Object<'_>) -> Result<PngAsset> {
    let tex = obj.typed::<Texture2D>()?;
    if tex.texture_dimension != 2 && tex.texture_dimension != 0 {
        bail!("texture dimension {} is not 2D", tex.texture_dimension);
    }
    if !is_decodable(&tex) {
        bail!("TextureFormat {} cannot be decoded", tex.texture_format);
    }
    let img = decode_image(resolver, &tex)?;
    let png = encode_png(&img)?;
    let val = obj.read()?;
    Ok(PngAsset {
        png,
        import: import_settings(&val, &tex),
        width: img.width,
        height: img.height,
    })
}

fn import_settings(v: &Val, tex: &Texture2D) -> TextureImport {
    let d = TextureImport::default();
    let int = |path: &[&str], default: i32| {
        v.dig(path)
            .and_then(Val::as_i64)
            .and_then(|x| i32::try_from(x).ok())
            .unwrap_or(default)
    };
    let side = u32::try_from(tex.width.max(tex.height)).unwrap_or(32);
    TextureImport {
        // `m_ColorSpace`: 1 = sRGB, 0 = linear (absent: sRGB).
        srgb: int(&["m_ColorSpace"], 1) != 0,
        mip_maps: tex.mip_count > 1,
        readable: tex.is_readable,
        filter_mode: int(&["m_TextureSettings", "m_FilterMode"], d.filter_mode),
        aniso: int(&["m_TextureSettings", "m_Aniso"], d.aniso),
        mip_bias: v
            .dig(&["m_TextureSettings", "m_MipBias"])
            .and_then(Val::as_f32)
            .unwrap_or(d.mip_bias),
        wrap: [
            int(&["m_TextureSettings", "m_WrapU"], 0),
            int(&["m_TextureSettings", "m_WrapV"], 0),
            int(&["m_TextureSettings", "m_WrapW"], 0),
        ],
        max_size: side.next_power_of_two().clamp(32, 16384),
    }
}
