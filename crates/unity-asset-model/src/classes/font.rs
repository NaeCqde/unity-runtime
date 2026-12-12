//! `Font` (class 128): font metrics, atlas texture and embedded TTF/OTF bytes.

use super::ids;
use crate::fields::{get_string, i, opt_bytes, opt_f32, opt_i32, opt_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Font` (class 128).
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// `m_Name`.
    pub name: String,
    /// `m_FontSize` (default `16`).
    pub font_size: i32,
    /// `m_LineSpacing` (default `0.0`).
    pub line_spacing: f32,
    /// `m_Texture`: glyph atlas `Texture2D` reference (default null).
    pub texture: PPtr,
    /// `m_FontData`: embedded TrueType/OpenType bytes (default empty).
    pub font_data: Vec<u8>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_FontSize",
    "m_LineSpacing",
    "m_Texture",
    "m_FontData",
];

impl Model for Font {
    fn from_val(v: &Val) -> Result<Font> {
        Ok(Font {
            name: get_string(v, "m_Name")?,
            font_size: opt_i32(v, "m_FontSize")?.unwrap_or(16),
            line_spacing: opt_f32(v, "m_LineSpacing")?.unwrap_or(0.0),
            texture: opt_model(v, "m_Texture")?.unwrap_or_default(),
            font_data: opt_bytes(v, "m_FontData")?.unwrap_or_default(),
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![("m_Name", Val::Str(self.name.clone()))];
        if self.rest.should_emit("m_FontSize") {
            f.push(("m_FontSize", i(self.font_size)));
        }
        if self.rest.should_emit("m_LineSpacing") {
            f.push(("m_LineSpacing", Val::F32(self.line_spacing)));
        }
        if self.rest.should_emit("m_Texture") {
            f.push(("m_Texture", self.texture.to_val()));
        }
        if self.rest.should_emit("m_FontData") {
            f.push(("m_FontData", Val::Bytes(self.font_data.clone())));
        }
        self.rest.assemble(f)
    }
}

impl Class for Font {
    const CLASS_ID: i32 = ids::FONT;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    #[test]
    fn font_round_trip() {
        let v = obj(vec![
            ("m_Name", Val::Str("Arial".into())),
            ("m_LineSpacing", Val::F32(18.5)),
            ("m_FontSize", i(24)),
            (
                "m_Texture",
                PPtr {
                    file_id: 0,
                    path_id: 300,
                }
                .to_val(),
            ),
            ("m_FontData", Val::Bytes(vec![0x00, 0x01, 0x00, 0x00])),
            ("m_Ascent", Val::F32(14.0)),
        ]);
        let font = Font::from_val(&v).expect("parse Font");
        assert_eq!(font.name, "Arial");
        assert_eq!(font.font_size, 24);
        assert_eq!(font.line_spacing, 18.5);
        assert_eq!(font.texture.path_id, 300);
        assert_eq!(font.font_data, vec![0x00, 0x01, 0x00, 0x00]);
        assert!(v.identical(&font.to_val()));
    }

    #[test]
    fn font_optional_defaults() {
        let v = obj(vec![("m_Name", Val::Str("MinimalFont".into()))]);
        let font = Font::from_val(&v).expect("parse minimal Font");
        assert_eq!(font.font_size, 16);
        assert_eq!(font.line_spacing, 0.0);
        assert!(font.texture.is_null());
        assert!(font.font_data.is_empty());
        assert!(v.identical(&font.to_val()));
    }
}
