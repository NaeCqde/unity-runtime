//! `SpriteRenderer` (class 212): a [`super::sprite::Sprite`] drawn as a quad in
//! the transform's XY plane (not billboarded — Unity orients it by the transform).

use super::ids;
use crate::fields::{
    get_model, get_models, i, models_val, opt_bool, opt_i32, opt_model, Model, Residual,
};
use crate::math::Vec2;
use crate::object::Class;
use crate::types::{opt_pptr, Color, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The `SpriteDrawMode` values serialized into `m_DrawMode`.
pub mod draw_mode {
    /// The sprite scales with the transform.
    pub const SIMPLE: i32 = 0;
    /// 9-slice: borders stay fixed, the centre stretches to `m_Size`.
    pub const SLICED: i32 = 1;
    /// The sprite tiles to fill `m_Size`.
    pub const TILED: i32 = 2;
}

/// The `SpriteTileMode` values serialized into `m_SpriteTileMode`.
pub mod tile_mode {
    /// Tiles stretch continuously to fill the size.
    pub const CONTINUOUS: i32 = 0;
    /// Whole tiles are added/removed past `m_AdaptiveModeThreshold`.
    pub const ADAPTIVE: i32 = 1;
}

/// A typed `SpriteRenderer`. Renderer-base fields (sorting layer/order, shadow
/// casting, ...) stay in [`Self::rest`]; `m_SortingOrder` is also lifted out
/// because draw order is part of how a sprite scene reads.
#[derive(Clone, Debug, PartialEq)]
pub struct SpriteRenderer {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Materials` (the first draws the sprite; usually `Sprites/Default`).
    pub materials: Vec<PPtr>,
    /// `m_Color`: tint multiplied over the sprite.
    pub color: Color,
    /// `m_FlipX`.
    pub flip_x: bool,
    /// `m_FlipY`.
    pub flip_y: bool,
    /// `m_DrawMode`: one of [`draw_mode`].
    pub draw_mode: i32,
    /// `m_Size`: world size for sliced/tiled modes (simple mode ignores it and
    /// uses the sprite's own size in units).
    pub size: Vec2,
    /// `m_SpriteTileMode`: one of [`tile_mode`].
    pub tile_mode: i32,
    /// `m_AdaptiveModeThreshold`.
    pub adaptive_mode_threshold: f32,
    /// `m_MaskInteraction` (0 = none, 1 = visible inside mask, 2 = outside).
    pub mask_interaction: i32,
    /// `m_Sprite`.
    pub sprite: Option<PPtr>,
    /// `m_SortingOrder` (renderer base; `None` when not serialized).
    pub sorting_order: Option<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Materials",
    "m_Color",
    "m_FlipX",
    "m_FlipY",
    "m_DrawMode",
    "m_Size",
    "m_SpriteTileMode",
    "m_AdaptiveModeThreshold",
    "m_MaskInteraction",
    "m_Sprite",
    "m_SortingOrder",
];

impl Model for SpriteRenderer {
    fn from_val(v: &Val) -> Result<SpriteRenderer> {
        Ok(SpriteRenderer {
            game_object: get_model(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            materials: if v.get("m_Materials").is_some() {
                get_models(v, "m_Materials")?
            } else {
                Vec::new()
            },
            color: opt_model(v, "m_Color")?.unwrap_or(Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            }),
            flip_x: opt_bool(v, "m_FlipX")?.unwrap_or(false),
            flip_y: opt_bool(v, "m_FlipY")?.unwrap_or(false),
            draw_mode: opt_i32(v, "m_DrawMode")?.unwrap_or(draw_mode::SIMPLE),
            size: opt_model(v, "m_Size")?.unwrap_or(Vec2::new(1.0, 1.0)),
            tile_mode: opt_i32(v, "m_SpriteTileMode")?.unwrap_or(tile_mode::CONTINUOUS),
            adaptive_mode_threshold: crate::fields::opt_f32(v, "m_AdaptiveModeThreshold")?
                .unwrap_or(0.5),
            mask_interaction: opt_i32(v, "m_MaskInteraction")?.unwrap_or(0),
            sprite: opt_pptr(v, "m_Sprite")?,
            sorting_order: opt_i32(v, "m_SortingOrder")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![("m_GameObject", self.game_object.to_val())];
        if self.rest.should_emit("m_Enabled") {
            modelled.push(("m_Enabled", Val::Bool(self.enabled)));
        }
        if self.rest.should_emit("m_Materials") {
            modelled.push(("m_Materials", models_val(&self.materials)));
        }
        if self.rest.should_emit("m_Color") {
            modelled.push(("m_Color", self.color.to_val()));
        }
        if self.rest.should_emit("m_FlipX") {
            modelled.push(("m_FlipX", Val::Bool(self.flip_x)));
        }
        if self.rest.should_emit("m_FlipY") {
            modelled.push(("m_FlipY", Val::Bool(self.flip_y)));
        }
        if self.rest.should_emit("m_DrawMode") {
            modelled.push(("m_DrawMode", i(self.draw_mode)));
        }
        if self.rest.should_emit("m_Size") {
            modelled.push(("m_Size", self.size.to_val()));
        }
        if self.rest.should_emit("m_SpriteTileMode") {
            modelled.push(("m_SpriteTileMode", i(self.tile_mode)));
        }
        if self.rest.should_emit("m_AdaptiveModeThreshold") {
            modelled.push((
                "m_AdaptiveModeThreshold",
                Val::F32(self.adaptive_mode_threshold),
            ));
        }
        if self.rest.should_emit("m_MaskInteraction") {
            modelled.push(("m_MaskInteraction", i(self.mask_interaction)));
        }
        if let Some(sprite) = self.sprite {
            modelled.push(("m_Sprite", sprite.to_val()));
        }
        if let Some(order) = self.sorting_order {
            modelled.push(("m_SortingOrder", i(order)));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for SpriteRenderer {
    const CLASS_ID: i32 = ids::SPRITE_RENDERER;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    #[test]
    fn reads_sprite_flip_draw_mode_and_size() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 3,
                }
                .to_val(),
            ),
            (
                "m_Color",
                Color {
                    r: 1.0,
                    g: 0.5,
                    b: 0.25,
                    a: 0.75,
                }
                .to_val(),
            ),
            ("m_FlipX", Val::Bool(true)),
            ("m_DrawMode", i(draw_mode::TILED)),
            ("m_Size", Vec2::new(4.0, 2.0).to_val()),
            (
                "m_Sprite",
                PPtr {
                    file_id: 0,
                    path_id: 42,
                }
                .to_val(),
            ),
            ("m_SortingOrder", i(7)),
        ]);
        let sprite = SpriteRenderer::from_val(&v).expect("parse");
        assert!(sprite.flip_x && !sprite.flip_y);
        assert_eq!(sprite.draw_mode, draw_mode::TILED);
        assert_eq!(sprite.size, Vec2::new(4.0, 2.0));
        assert_eq!(sprite.sprite.map(|p| p.path_id), Some(42));
        assert_eq!(sprite.sorting_order, Some(7));
        assert_eq!(sprite.color.a, 0.75);
        let back = SpriteRenderer::from_val(&sprite.to_val()).expect("re-parse");
        assert_eq!(back, sprite);
    }
}
