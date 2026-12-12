//! `Sprite` (class 213): 2D sprite rect, 9-slice border, pivot and render-data texture links.

use super::ids;
use crate::fields::{get_model, get_string, obj, opt_f32, opt_model, Model, Residual};
use crate::math::{Vec2, Vec4};
use crate::object::Class;
use crate::types::{PPtr, Rect};
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Sprite` (class 213).
#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    /// `m_Name`.
    pub name: String,
    /// `m_Rect`: sprite rect in pixels (Unity bottom-left origin).
    pub rect: Rect,
    /// `m_Offset` (default `(0, 0)`).
    pub offset: Vec2,
    /// `m_Border`: 9-slice border `[left, bottom, right, top]` in pixels (default `Vec4::ZERO`).
    pub border: Vec4,
    /// `m_PixelsToUnits` (default `100.0`).
    pub pixels_to_units: f32,
    /// `m_Pivot`: normalized pivot point (default `(0.5, 0.5)`).
    pub pivot: Vec2,
    /// `m_RD.texture`: primary `Texture2D` reference.
    pub texture: PPtr,
    /// `m_RD.alphaTexture`: optional split-alpha `Texture2D` reference (default null).
    pub alpha_texture: PPtr,
    /// `m_RD.textureRect`: packed rect inside `texture` (falls back to `m_Rect` when absent).
    pub texture_rect: Rect,
    /// Fields not modelled above (including `m_RD` with its full render data).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_Rect",
    "m_Offset",
    "m_Border",
    "m_PixelsToUnits",
    "m_Pivot",
];

impl Sprite {
    /// Normalized `(uv_min, uv_max)` bounds for `self.texture_rect` inside a texture of size
    /// `tex_width × tex_height`.
    ///
    /// Coordinates follow Unity's standard **bottom-left** texture convention: `u` runs
    /// `0..1` left-to-right and `v` runs `0..1` bottom-to-top, matching both Unity's
    /// `Rectf` pixel origin and [`unity_asset_textures::decode`]'s bottom-up row order.
    /// When sampling a top-down flipped image (e.g. after [`unity_asset_textures::flip_rows`]),
    /// invert V via `v_top = 1.0 - uv_max[1]` and `v_bottom = 1.0 - uv_min[1]`.
    ///
    /// Returns `([0.0, 0.0], [0.0, 0.0])` if either texture dimension is zero.
    pub fn uv_bounds(&self, tex_width: u32, tex_height: u32) -> ([f32; 2], [f32; 2]) {
        if tex_width == 0 || tex_height == 0 {
            return ([0.0, 0.0], [0.0, 0.0]);
        }
        let w = tex_width as f32;
        let h = tex_height as f32;
        let u_min = self.texture_rect.x / w;
        let v_min = self.texture_rect.y / h;
        let u_max = (self.texture_rect.x + self.texture_rect.width) / w;
        let v_max = (self.texture_rect.y + self.texture_rect.height) / h;
        ([u_min, v_min], [u_max, v_max])
    }
}

impl Model for Sprite {
    fn from_val(v: &Val) -> Result<Sprite> {
        let rect: Rect = get_model(v, "m_Rect")?;
        let rd = v.get("m_RD");
        let texture = match rd {
            Some(rd) => opt_model(rd, "texture")?.unwrap_or_default(),
            None => PPtr::default(),
        };
        let alpha_texture = match rd {
            Some(rd) => opt_model(rd, "alphaTexture")?.unwrap_or_default(),
            None => PPtr::default(),
        };
        let texture_rect = match rd {
            Some(rd) => opt_model(rd, "textureRect")?.unwrap_or(rect),
            None => rect,
        };
        Ok(Sprite {
            name: get_string(v, "m_Name")?,
            rect,
            offset: opt_model(v, "m_Offset")?.unwrap_or(Vec2::new(0.0, 0.0)),
            border: opt_model(v, "m_Border")?.unwrap_or(Vec4::ZERO),
            pixels_to_units: opt_f32(v, "m_PixelsToUnits")?.unwrap_or(100.0),
            pivot: opt_model(v, "m_Pivot")?.unwrap_or(Vec2::new(0.5, 0.5)),
            texture,
            alpha_texture,
            texture_rect,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Rect", self.rect.to_val()),
        ];
        if self.rest.should_emit("m_Offset") {
            f.push(("m_Offset", self.offset.to_val()));
        }
        if self.rest.should_emit("m_Border") {
            f.push(("m_Border", self.border.to_val()));
        }
        if self.rest.should_emit("m_PixelsToUnits") {
            f.push(("m_PixelsToUnits", Val::F32(self.pixels_to_units)));
        }
        if self.rest.should_emit("m_Pivot") {
            f.push(("m_Pivot", self.pivot.to_val()));
        }

        if let Some(existing_rd) = self.rest.get("m_RD") {
            let mut rd = existing_rd.clone();
            if rd.get("texture").is_some() || !self.texture.is_null() {
                rd.set("texture", self.texture.to_val());
            }
            if rd.get("alphaTexture").is_some() || !self.alpha_texture.is_null() {
                rd.set("alphaTexture", self.alpha_texture.to_val());
            }
            if rd.get("textureRect").is_some() || self.texture_rect != self.rect {
                rd.set("textureRect", self.texture_rect.to_val());
            }
            f.push(("m_RD", rd));
        } else if self.rest.should_emit("m_RD")
            || !self.texture.is_null()
            || !self.alpha_texture.is_null()
            || self.texture_rect != self.rect
        {
            let rd = obj(vec![
                ("texture", self.texture.to_val()),
                ("alphaTexture", self.alpha_texture.to_val()),
                ("textureRect", self.texture_rect.to_val()),
            ]);
            f.push(("m_RD", rd));
        }

        self.rest.assemble(f)
    }
}

impl Class for Sprite {
    const CLASS_ID: i32 = ids::SPRITE;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::u;

    #[test]
    fn sprite_round_trip_preserves_nested_rd_fields() {
        let v = obj(vec![
            ("m_Name", Val::Str("ButtonBg".into())),
            (
                "m_Rect",
                Rect {
                    x: 16.0,
                    y: 32.0,
                    width: 128.0,
                    height: 64.0,
                }
                .to_val(),
            ),
            ("m_Offset", Vec2::new(1.0, -2.0).to_val()),
            ("m_Border", Vec4::new(8.0, 8.0, 8.0, 8.0).to_val()),
            ("m_PixelsToUnits", Val::F32(100.0)),
            ("m_Pivot", Vec2::new(0.5, 0.5).to_val()),
            (
                "m_RD",
                obj(vec![
                    (
                        "texture",
                        PPtr {
                            file_id: 0,
                            path_id: 500,
                        }
                        .to_val(),
                    ),
                    (
                        "alphaTexture",
                        PPtr {
                            file_id: 0,
                            path_id: 501,
                        }
                        .to_val(),
                    ),
                    (
                        "textureRect",
                        Rect {
                            x: 32.0,
                            y: 64.0,
                            width: 128.0,
                            height: 64.0,
                        }
                        .to_val(),
                    ),
                    ("settingsRaw", u(3u32)),
                ]),
            ),
            ("m_IsPolygon", Val::Bool(false)),
        ]);

        let mut sp = Sprite::from_val(&v).expect("parse Sprite");
        assert_eq!(sp.name, "ButtonBg");
        assert_eq!(sp.border, Vec4::new(8.0, 8.0, 8.0, 8.0));
        assert_eq!(sp.texture.path_id, 500);
        assert_eq!(sp.alpha_texture.path_id, 501);
        assert_eq!(sp.texture_rect.x, 32.0);
        assert!(v.identical(&sp.to_val()));

        let (uv_min, uv_max) = sp.uv_bounds(256, 256);
        assert_eq!(uv_min, [0.125, 0.25]);
        assert_eq!(uv_max, [0.625, 0.5]);
        assert_eq!(sp.uv_bounds(0, 256), ([0.0, 0.0], [0.0, 0.0]));

        // Mutating texture updates m_RD.texture while keeping settingsRaw intact.
        sp.texture = PPtr {
            file_id: 1,
            path_id: 999,
        };
        let back = sp.to_val();
        assert_eq!(
            back.dig(&["m_RD", "texture"]).and_then(Val::pptr),
            Some((1, 999))
        );
        assert_eq!(
            back.dig(&["m_RD", "settingsRaw"]).and_then(Val::as_u32),
            Some(3)
        );
    }

    #[test]
    fn sprite_defaults_and_fallback_texture_rect() {
        let v = obj(vec![
            ("m_Name", Val::Str("Minimal".into())),
            (
                "m_Rect",
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 32.0,
                }
                .to_val(),
            ),
            (
                "m_RD",
                obj(vec![(
                    "texture",
                    PPtr {
                        file_id: 0,
                        path_id: 77,
                    }
                    .to_val(),
                )]),
            ),
        ]);
        let sp = Sprite::from_val(&v).expect("parse minimal Sprite");
        assert_eq!(sp.offset, Vec2::new(0.0, 0.0));
        assert_eq!(sp.border, Vec4::ZERO);
        assert_eq!(sp.pixels_to_units, 100.0);
        assert_eq!(sp.pivot, Vec2::new(0.5, 0.5));
        assert_eq!(sp.texture.path_id, 77);
        assert!(sp.alpha_texture.is_null());
        assert_eq!(sp.texture_rect, sp.rect);
        assert!(v.identical(&sp.to_val()));
    }
}
