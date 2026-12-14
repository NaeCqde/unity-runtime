//! The `m_Parameters` block `LineRenderer` and `TrailRenderer` share: corner/cap
//! vertex counts, ribbon alignment and texture mapping.

use crate::fields::{i, opt_bool, opt_f32, opt_i32, opt_model, Model, Residual};
use crate::math::Vec2;
use anyhow::Result;
use unity_asset_io::Val;

/// The `LineAlignment` values serialized into `m_Parameters.alignment`.
pub mod line_alignment {
    /// The ribbon faces the camera (billboarded around the line direction).
    pub const VIEW: i32 = 0;
    /// The ribbon lies in the transform's local XY plane (facing local +Z).
    pub const TRANSFORM_Z: i32 = 1;
    /// The ribbon is built in local space facing the local axes (Unity 2021+).
    pub const LOCAL: i32 = 2;
}

/// The `LineTextureMode` values serialized into `m_Parameters.textureMode`.
pub mod line_texture_mode {
    /// `u` runs `0..=1` along the whole line.
    pub const STRETCH: i32 = 0;
    /// `u` repeats by world length (times the texture scale).
    pub const TILE: i32 = 1;
    /// `u` is distributed evenly per segment.
    pub const DISTRIBUTE_PER_SEGMENT: i32 = 2;
    /// The whole texture repeats on every segment.
    pub const REPEAT_PER_SEGMENT: i32 = 3;
    /// `u` follows world length without stretching on edit (Unity 2022+).
    pub const STATIC: i32 = 4;
}

/// The shared `m_Parameters` of a line/trail renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct LineParameters {
    /// `numCornerVertices`: extra vertices smoothing each corner.
    pub num_corner_vertices: i32,
    /// `numCapVertices`: extra vertices rounding each end cap.
    pub num_cap_vertices: i32,
    /// `alignment`: one of [`line_alignment`].
    pub alignment: i32,
    /// `textureMode`: one of [`line_texture_mode`].
    pub texture_mode: i32,
    /// `textureScale`.
    pub texture_scale: Vec2,
    /// `shadowBias`, absent in older serialized versions.
    pub shadow_bias: Option<f32>,
    /// `generateLightingData`, absent in older serialized versions.
    pub generate_lighting_data: Option<bool>,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for LineParameters {
    fn default() -> LineParameters {
        LineParameters {
            num_corner_vertices: 0,
            num_cap_vertices: 0,
            alignment: line_alignment::VIEW,
            texture_mode: line_texture_mode::STRETCH,
            texture_scale: Vec2::new(1.0, 1.0),
            shadow_bias: None,
            generate_lighting_data: None,
            rest: Residual::default(),
        }
    }
}

const MODELLED: &[&str] = &[
    "numCornerVertices",
    "numCapVertices",
    "alignment",
    "textureMode",
    "textureScale",
    "shadowBias",
    "generateLightingData",
];

impl Model for LineParameters {
    fn from_val(v: &Val) -> Result<LineParameters> {
        let d = LineParameters::default();
        Ok(LineParameters {
            num_corner_vertices: opt_i32(v, "numCornerVertices")?.unwrap_or(d.num_corner_vertices),
            num_cap_vertices: opt_i32(v, "numCapVertices")?.unwrap_or(d.num_cap_vertices),
            alignment: opt_i32(v, "alignment")?.unwrap_or(d.alignment),
            texture_mode: opt_i32(v, "textureMode")?.unwrap_or(d.texture_mode),
            texture_scale: opt_model(v, "textureScale")?.unwrap_or(d.texture_scale),
            shadow_bias: opt_f32(v, "shadowBias")?,
            generate_lighting_data: opt_bool(v, "generateLightingData")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("numCornerVertices", i(self.num_corner_vertices)),
            ("numCapVertices", i(self.num_cap_vertices)),
            ("alignment", i(self.alignment)),
            ("textureMode", i(self.texture_mode)),
            ("textureScale", self.texture_scale.to_val()),
        ];
        if let Some(bias) = self.shadow_bias {
            modelled.push(("shadowBias", Val::F32(bias)));
        }
        if let Some(flag) = self.generate_lighting_data {
            modelled.push(("generateLightingData", Val::Bool(flag)));
        }
        self.rest.assemble(modelled)
    }
}
