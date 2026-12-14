//! Texture2D → RGBA8 → PNG, including `.resS`-streamed pixel data and Crunch.

use crate::classes::texture::Texture2D;
use crate::object::Resolver;
use anyhow::{anyhow, bail, Context, Result};
use unity_asset_textures::{decode, flip_rows, Format};

/// A decoded image: `width × height` RGBA8 pixels, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width × height × 4` bytes.
    pub rgba: Vec<u8>,
}

/// The raw (still encoded) bytes of the texture: inline `image data` or the slice of the
/// streamed `.resS` resource.
pub fn raw_data<'a>(resolver: &Resolver<'a>, tex: &'a Texture2D) -> Result<&'a [u8]> {
    let s = &tex.stream_data;
    if s.size == 0 {
        return Ok(&tex.image_data);
    }
    let res = resolver
        .resource(&s.path)
        .ok_or_else(|| anyhow!("resource `{}` is not in the bundle", s.path))?;
    let start = usize::try_from(s.offset)?;
    let end = start + s.size as usize;
    res.get(start..end).ok_or_else(|| {
        anyhow!(
            "stream {start}..{end} lies outside `{}` ({} bytes)",
            s.path,
            res.len()
        )
    })
}

/// Whether [`decode_image`] can decode the texture's format.
pub fn is_decodable(tex: &Texture2D) -> bool {
    Format::from_unity_texture_format(tex.texture_format).is_some()
}

/// Decode the first mip level of `tex` to an [`Image`] (flipped to top-down rows).
///
/// `unity-asset-textures` returns rows bottom-up like Unity stores them; this flips them so the
/// result can be written as PNG directly.
pub fn decode_image(resolver: &Resolver<'_>, tex: &Texture2D) -> Result<Image> {
    let format = Format::from_unity_texture_format(tex.texture_format)
        .ok_or_else(|| anyhow!("unsupported TextureFormat {}", tex.texture_format))?;
    let (w, h) = (u32::try_from(tex.width)?, u32::try_from(tex.height)?);
    if w == 0 || h == 0 {
        bail!("texture is {w}x{h}");
    }
    let data = raw_data(resolver, tex)?;
    let mut rgba =
        decode(format, w, h, data).with_context(|| format!("decoding {format:?} {w}x{h}"))?;
    flip_rows(&mut rgba, w, h)?;
    Ok(Image {
        width: w,
        height: h,
        rgba,
    })
}

/// Encode an [`Image`] as an 8-bit RGBA PNG.
pub fn encode_png(img: &Image) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header()?;
    w.write_image_data(&img.rgba)?;
    w.finish()?;
    Ok(out)
}

/// Decode and PNG-encode in one step.
pub fn texture_png(resolver: &Resolver<'_>, tex: &Texture2D) -> Result<Vec<u8>> {
    encode_png(&decode_image(resolver, tex)?)
}
