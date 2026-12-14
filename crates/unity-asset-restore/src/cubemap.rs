//! `Cubemap` (class 89) → its six faces as PNGs plus a JSON note beside them.
//!
//! Unity has no importer that turns image files into a `Cubemap`, so the exporter cannot
//! write a `.cubemap` asset that Unity would accept (the six faces of a cubemap are not a
//! single image either). What it can do is keep the pixels: every face is decoded from the
//! streamed `.resS` slice and written as `<name>_<face>.png`, with a `<name>.json` that
//! records the face order (`+X, -X, +Y, -Y, +Z, -Z`), the size and the format, so a
//! `Cubemap` asset can be assembled again in Unity.

use anyhow::{anyhow, bail, Context, Result};
use unity_asset_io::Val;
use unity_asset_model::export::texture::{encode_png, Image};
use unity_asset_model::{Object, Resolver};
use unity_asset_package::{Guid, Meta};
use unity_asset_textures::{decode, flip_rows, Format};

/// Face order of a Unity cubemap, and the suffix each face's PNG gets.
pub const FACES: [&str; 6] = ["+X", "-X", "+Y", "-Y", "+Z", "-Z"];

/// What the json says Unity has to do for this cubemap.
const NOTE: &str =
    "Unity cannot import a Cubemap from image files: create a Cubemap asset in Unity and \
     assign the six faces in faceOrder";

/// A cubemap decoded face by face.
pub struct Faces {
    /// Six 8-bit RGBA PNGs, in [`FACES`] order.
    pub pngs: Vec<Vec<u8>>,
    /// `m_Width` (one face).
    pub width: u32,
    /// `m_Height` (one face).
    pub height: u32,
    /// `m_TextureFormat`.
    pub format: i32,
    /// `Format` name of `format`.
    pub format_name: &'static str,
    /// `m_MipCount`.
    pub mip_count: i32,
    /// `m_ColorSpace == 1`.
    pub srgb: bool,
}

/// Decode the six faces of the cubemap `obj`.
pub fn build(resolver: &Resolver<'_>, obj: &Object<'_>) -> Result<Faces> {
    let v = obj.read()?;
    let format_id = i32::try_from(
        v.get("m_TextureFormat")
            .and_then(Val::as_i64)
            .ok_or_else(|| anyhow!("cubemap has no m_TextureFormat"))?,
    )?;
    let format = Format::from_unity_texture_format(format_id)
        .ok_or_else(|| anyhow!("TextureFormat {format_id} cannot be decoded"))?;
    let width = u32::try_from(v.get("m_Width").and_then(Val::as_i64).unwrap_or(0))?;
    let height = u32::try_from(v.get("m_Height").and_then(Val::as_i64).unwrap_or(0))?;
    if width == 0 || height == 0 {
        bail!("cubemap is {width}x{height}");
    }
    let count = v.get("m_ImageCount").and_then(Val::as_i64).unwrap_or(6);
    if count != 6 {
        bail!("cubemap has {count} faces, expected 6");
    }
    let data = pixels(resolver, &v)?;
    let face = data.len() / 6;
    if face == 0 {
        bail!("cubemap has no pixel data");
    }
    let mut pngs = Vec::with_capacity(6);
    for (i, _) in FACES.iter().enumerate() {
        let raw = data
            .get(i * face..(i + 1) * face)
            .ok_or_else(|| anyhow!("cubemap face {i} is truncated"))?;
        let mut rgba = decode(format, width, height, raw)
            .with_context(|| format!("decoding {} {width}x{height} face {i}", FACES[i]))?;
        flip_rows(&mut rgba, width, height)?;
        pngs.push(encode_png(&Image {
            width,
            height,
            rgba,
        })?);
    }
    Ok(Faces {
        pngs,
        width,
        height,
        format: format_id,
        format_name: format!("{format:?}").leak(),
        mip_count: i32::try_from(v.get("m_MipCount").and_then(Val::as_i64).unwrap_or(1))
            .unwrap_or(1),
        srgb: v.get("m_ColorSpace").and_then(Val::as_i64).unwrap_or(1) != 0,
    })
}

/// The six faces' pixels: the streamed `.resS` slice, else the inline `image data`.
fn pixels<'a>(resolver: &'a Resolver<'a>, v: &'a Val) -> Result<&'a [u8]> {
    let offset = v
        .dig(&["m_StreamData", "offset"])
        .and_then(Val::as_i64)
        .unwrap_or(0);
    let size = v
        .dig(&["m_StreamData", "size"])
        .and_then(Val::as_i64)
        .unwrap_or(0);
    if size <= 0 {
        return Ok(v.get("image data").and_then(Val::as_bytes).unwrap_or(&[]));
    }
    let path = v
        .dig(&["m_StreamData", "path"])
        .and_then(Val::as_str)
        .unwrap_or_default();
    let resource = resolver
        .resource(path)
        .ok_or_else(|| anyhow!("resource `{path}` is not in the bundle"))?;
    let start = usize::try_from(offset)?;
    let end = start
        .checked_add(usize::try_from(size)?)
        .filter(|e| *e <= resource.len())
        .ok_or_else(|| {
            anyhow!(
                "cubemap slice {start}..{} lies outside `{path}` ({} bytes)",
                start + size as usize,
                resource.len()
            )
        })?;
    Ok(&resource[start..end])
}

/// The `<name>.json` that says what the six PNGs are, given their written pathnames.
pub fn describe(obj: &Object<'_>, f: &Faces, files: &[String]) -> String {
    let name = obj.name().unwrap_or_default();
    let faces: Vec<serde_json::Value> = files.iter().map(|p| serde_json::json!(p)).collect();
    let doc = serde_json::json!({
        "name": name,
        "pathId": obj.path_id(),
        "width": f.width,
        "height": f.height,
        "textureFormat": f.format,
        "textureFormatName": f.format_name,
        "mipCount": f.mip_count,
        "srgb": f.srgb,
        "faceOrder": FACES,
        "flipVertical": true,
        "faces": faces,
        "note": NOTE,
    });
    let mut text = serde_json::to_string_pretty(&doc).unwrap_or_default();
    text.push('\n');
    text
}

/// `TextScriptImporter` meta for the json (Unity imports `.json` as a `TextAsset`).
pub fn json_meta(guid: &Guid) -> Meta {
    Meta::from_text(format!(
        "fileFormatVersion: 2\nguid: {guid}\nTextScriptImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> Guid {
        Guid::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    #[test]
    fn face_order_is_unitys() {
        assert_eq!(FACES, ["+X", "-X", "+Y", "-Y", "+Z", "-Z"]);
    }

    #[test]
    fn json_meta_is_a_text_script() {
        let m = json_meta(&g());
        assert_eq!(m.importer_name(), Some("TextScriptImporter"));
        assert_eq!(m.guid(), Some(g()));
        assert!(m.text().ends_with("assetBundleVariant: \n"));
    }
}
