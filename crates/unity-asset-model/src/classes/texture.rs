//! `Texture2D` (class 28): header fields and the (inline or streamed) pixel data location.

use super::ids;
use crate::fields::{
    get_bool, get_bytes, get_i32, get_model, get_string, get_u32, get_u64, i, obj, u, Model,
    Residual,
};
use crate::object::Class;
use anyhow::Result;
use unity_asset_io::Val;

/// `StreamingInfo`: pixel data stored in a `.resS` resource instead of inline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamingInfo {
    /// Byte offset inside the resource.
    pub offset: u64,
    /// Byte length (0 means the data is inline).
    pub size: u32,
    /// Resource path, e.g. `archive:/CAB-x/CAB-x.resS`.
    pub path: String,
}

/// A typed `Texture2D`.
#[derive(Clone, Debug, PartialEq)]
pub struct Texture2D {
    /// `m_Name`.
    pub name: String,
    /// `m_Width`.
    pub width: i32,
    /// `m_Height`.
    pub height: i32,
    /// `m_CompleteImageSize`.
    pub complete_image_size: u32,
    /// `m_TextureFormat` (Unity `TextureFormat`).
    pub texture_format: i32,
    /// `m_MipCount`.
    pub mip_count: i32,
    /// `m_IsReadable`.
    pub is_readable: bool,
    /// `m_ImageCount`.
    pub image_count: i32,
    /// `m_TextureDimension`.
    pub texture_dimension: i32,
    /// `m_StreamData`.
    pub stream_data: StreamingInfo,
    /// `image data`: inline pixel bytes (empty when streamed).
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
    "m_StreamData",
    "image data",
];

impl Model for StreamingInfo {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(StreamingInfo {
            offset: get_u64(v, "offset")?,
            size: get_u32(v, "size")?,
            path: get_string(v, "path")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("offset", u(self.offset)),
            ("size", u(self.size)),
            ("path", Val::Str(self.path.clone())),
        ])
    }
}

impl Model for Texture2D {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(Texture2D {
            name: get_string(v, "m_Name")?,
            width: get_i32(v, "m_Width")?,
            height: get_i32(v, "m_Height")?,
            complete_image_size: get_u32(v, "m_CompleteImageSize")?,
            texture_format: get_i32(v, "m_TextureFormat")?,
            mip_count: get_i32(v, "m_MipCount")?,
            is_readable: get_bool(v, "m_IsReadable")?,
            image_count: get_i32(v, "m_ImageCount")?,
            texture_dimension: get_i32(v, "m_TextureDimension")?,
            stream_data: get_model(v, "m_StreamData")?,
            image_data: get_bytes(v, "image data")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Width", i(self.width)),
            ("m_Height", i(self.height)),
            ("m_CompleteImageSize", u(self.complete_image_size)),
            ("m_TextureFormat", i(self.texture_format)),
            ("m_MipCount", i(self.mip_count)),
            ("m_IsReadable", Val::Bool(self.is_readable)),
            ("m_ImageCount", i(self.image_count)),
            ("m_TextureDimension", i(self.texture_dimension)),
            ("m_StreamData", self.stream_data.to_val()),
            ("image data", Val::Typeless(self.image_data.clone())),
        ])
    }
}

impl Class for Texture2D {
    const CLASS_ID: i32 = ids::TEXTURE_2D;
}
