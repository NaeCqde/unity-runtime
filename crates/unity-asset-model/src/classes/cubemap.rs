//! `Cubemap` (class 89): six square faces (`+X, -X, +Y, -Y, +Z, -Z`) in one texture object,
//! the form a baked [`super::reflection_probe::ReflectionProbe`] captures into.
//!
//! The serialized layout is the `Texture2D` layout with `m_ImageCount == 6` and
//! `m_TextureDimension == 3` (Cube): the pixel bytes (inline `image data` or the streamed
//! `.resS` slice) hold the six faces back to back, each face's mip chain contiguous, in the
//! face order above. Decoding a face is therefore the ordinary texture decode over that
//! face's slice of the bytes.
//!
//! Fields are read tolerantly (absent ones take the defaults noted per field and are not
//! re-emitted), because older serialized versions omit some of the header fields a current
//! `Texture2D` always writes.

use super::ids;
use super::texture::StreamingInfo;
use crate::fields::{get_bytes, i, opt_bool, opt_i32, opt_model, opt_string, u, Model, Residual};
use crate::object::Class;
use anyhow::Result;
use unity_asset_io::Val;

/// The face order of a Unity cubemap, as the faces lie in the pixel bytes.
pub const FACES: [&str; 6] = ["+X", "-X", "+Y", "-Y", "+Z", "-Z"];

/// A typed `Cubemap`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cubemap {
    /// `m_Name`.
    pub name: String,
    /// `m_Width`: one face's width in texels.
    pub width: i32,
    /// `m_Height`: one face's height in texels (equal to [`Self::width`] for a real cubemap).
    pub height: i32,
    /// `m_CompleteImageSize`: total pixel bytes across all faces and mips.
    pub complete_image_size: u32,
    /// `m_TextureFormat` (Unity `TextureFormat`).
    pub texture_format: i32,
    /// `m_MipCount`: mip levels per face; 1 when absent.
    pub mip_count: i32,
    /// `m_IsReadable`.
    pub is_readable: bool,
    /// `m_ImageCount`: 6 for a cubemap.
    pub image_count: i32,
    /// `m_TextureDimension`: 3 (Cube) for a cubemap.
    pub texture_dimension: i32,
    /// `m_ColorSpace`: 1 is sRGB, 0 is linear; `None` in older forms.
    pub color_space: Option<i32>,
    /// `m_StreamData`: where the pixel bytes live when streamed; `None` when absent.
    pub stream_data: Option<StreamingInfo>,
    /// `image data`: inline pixel bytes, six faces back to back (empty when streamed).
    pub image_data: Vec<u8>,
    /// Fields not modelled above (sampler settings, fallback flags, ...).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_Width",
    "m_Height",
    "m_CompleteImageSize",
    "m_TextureFormat",
    "m_MipCount",
    "m_IsReadable",
    "m_ImageCount",
    "m_TextureDimension",
    "m_ColorSpace",
    "m_StreamData",
    "image data",
];

impl Cubemap {
    /// Whether the header describes a decodable cubemap: six faces of non-zero size.
    pub fn is_usable(&self) -> bool {
        self.width > 0 && self.height > 0 && self.image_count == 6
    }

    /// Whether the pixels are sRGB colour (`m_ColorSpace == 1`); an absent field is treated
    /// as sRGB, matching how a reflection capture is authored.
    pub fn is_srgb(&self) -> bool {
        self.color_space != Some(0)
    }
}

impl Model for Cubemap {
    fn from_val(v: &Val) -> Result<Cubemap> {
        Ok(Cubemap {
            name: opt_string(v, "m_Name")?.unwrap_or_default(),
            width: opt_i32(v, "m_Width")?.unwrap_or(0),
            height: opt_i32(v, "m_Height")?.unwrap_or(0),
            complete_image_size: opt_i32(v, "m_CompleteImageSize")?.unwrap_or(0) as u32,
            texture_format: opt_i32(v, "m_TextureFormat")?.unwrap_or(0),
            mip_count: opt_i32(v, "m_MipCount")?.unwrap_or(1),
            is_readable: opt_bool(v, "m_IsReadable")?.unwrap_or(false),
            image_count: opt_i32(v, "m_ImageCount")?.unwrap_or(6),
            texture_dimension: opt_i32(v, "m_TextureDimension")?.unwrap_or(3),
            color_space: opt_i32(v, "m_ColorSpace")?,
            stream_data: opt_model(v, "m_StreamData")?,
            image_data: if v.get("image data").is_some() {
                get_bytes(v, "image data")?
            } else {
                Vec::new()
            },
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        // Absent header fields stay absent: a field is emitted only when the original form
        // carried it (or this value was constructed fresh, which `should_emit` also covers).
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Name") {
            modelled.push(("m_Name", Val::Str(self.name.clone())));
        }
        if self.rest.should_emit("m_Width") {
            modelled.push(("m_Width", i(self.width)));
        }
        if self.rest.should_emit("m_Height") {
            modelled.push(("m_Height", i(self.height)));
        }
        if self.rest.should_emit("m_CompleteImageSize") {
            modelled.push(("m_CompleteImageSize", u(self.complete_image_size)));
        }
        if self.rest.should_emit("m_TextureFormat") {
            modelled.push(("m_TextureFormat", i(self.texture_format)));
        }
        if self.rest.should_emit("m_MipCount") {
            modelled.push(("m_MipCount", i(self.mip_count)));
        }
        if self.rest.should_emit("m_IsReadable") {
            modelled.push(("m_IsReadable", Val::Bool(self.is_readable)));
        }
        if self.rest.should_emit("m_ImageCount") {
            modelled.push(("m_ImageCount", i(self.image_count)));
        }
        if self.rest.should_emit("m_TextureDimension") {
            modelled.push(("m_TextureDimension", i(self.texture_dimension)));
        }
        if let Some(color_space) = self.color_space {
            modelled.push(("m_ColorSpace", i(color_space)));
        }
        if let Some(stream) = &self.stream_data {
            modelled.push(("m_StreamData", stream.to_val()));
        }
        if self.rest.should_emit("image data") {
            modelled.push(("image data", Val::Typeless(self.image_data.clone())));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for Cubemap {
    const CLASS_ID: i32 = ids::CUBEMAP;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn sample_val() -> Val {
        obj(vec![
            ("m_Name", Val::Str("ReflectionProbe-0".into())),
            ("m_Width", i(128)),
            ("m_Height", i(128)),
            ("m_CompleteImageSize", u(128u32 * 128 * 4 * 6)),
            ("m_TextureFormat", i(4)),
            ("m_MipCount", i(8)),
            ("m_IsReadable", Val::Bool(false)),
            ("m_ImageCount", i(6)),
            ("m_TextureDimension", i(3)),
            ("m_ColorSpace", i(1)),
            (
                "m_StreamData",
                StreamingInfo {
                    offset: 0,
                    size: 0,
                    path: String::new(),
                }
                .to_val(),
            ),
            ("image data", Val::Typeless(vec![7u8; 24])),
        ])
    }

    #[test]
    fn reads_a_baked_reflection_cubemap() {
        let cube = Cubemap::from_val(&sample_val()).expect("parse");
        assert!(cube.is_usable());
        assert!(cube.is_srgb());
        assert_eq!(cube.width, 128);
        assert_eq!(cube.image_count, 6);
        assert_eq!(cube.image_data.len(), 24);
        assert_eq!(FACES, ["+X", "-X", "+Y", "-Y", "+Z", "-Z"]);
    }

    #[test]
    fn round_trips_through_val() {
        let cube = Cubemap::from_val(&sample_val()).expect("parse");
        let back = Cubemap::from_val(&cube.to_val()).expect("re-parse");
        assert_eq!(back, cube);
    }

    #[test]
    fn an_older_form_without_header_fields_still_parses() {
        let v = obj(vec![
            ("m_Name", Val::Str("old".into())),
            ("m_Width", i(64)),
            ("m_Height", i(64)),
            ("m_TextureFormat", i(4)),
            ("image data", Val::Typeless(vec![])),
        ]);
        let cube = Cubemap::from_val(&v).expect("parse older form");
        assert_eq!(cube.mip_count, 1);
        assert_eq!(cube.image_count, 6);
        assert_eq!(cube.color_space, None);
        assert!(cube.is_srgb(), "absent colour space reads as sRGB");
        let back = Cubemap::from_val(&cube.to_val()).expect("re-parse");
        assert_eq!(back, cube);
    }

    #[test]
    fn class_id_matches_unitys_cubemap() {
        assert_eq!(<Cubemap as Class>::CLASS_ID, 89);
    }
}
