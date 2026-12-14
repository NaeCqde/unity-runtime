//! `TrailRenderer` (class 96): a ribbon through the emitter's recent positions.
//!
//! The serialized form carries no history — the trail is built at runtime as the
//! object moves — so this class is the *settings* (lifetime, width curve, colour
//! gradient, minimum vertex distance) and a renderer supplies the position
//! history when it evaluates one.

use super::curves::{AnimationCurve, Gradient};
use super::ids;
use super::ribbon::LineParameters;
use crate::fields::{
    get_model, get_models, models_val, opt_bool, opt_f32, opt_model, Model, Residual,
};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `TrailRenderer`. Renderer-base fields stay in [`Self::rest`].
#[derive(Clone, Debug, PartialEq)]
pub struct TrailRenderer {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Materials` (the first draws the ribbon).
    pub materials: Vec<PPtr>,
    /// `m_Parameters`.
    pub parameters: LineParameters,
    /// `m_Time`: how long a trail point lives, in seconds.
    pub time: f32,
    /// `m_MinVertexDistance`: a new point is recorded only after moving this far.
    pub min_vertex_distance: f32,
    /// `m_Autodestruct`: destroy the object when the trail empties.
    pub autodestruct: bool,
    /// `m_Emitting`: whether new points are being recorded.
    pub emitting: bool,
    /// `m_WidthCurve`: width from head (`0`) to tail (`1`), before the multiplier.
    pub width_curve: AnimationCurve,
    /// `m_WidthMultiplier`.
    pub width_multiplier: f32,
    /// `m_ColorGradient`: vertex colour from head to tail.
    pub color_gradient: Gradient,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Materials",
    "m_Parameters",
    "m_Time",
    "m_MinVertexDistance",
    "m_Autodestruct",
    "m_Emitting",
    "m_WidthCurve",
    "m_WidthMultiplier",
    "m_ColorGradient",
];

impl Model for TrailRenderer {
    fn from_val(v: &Val) -> Result<TrailRenderer> {
        Ok(TrailRenderer {
            game_object: get_model(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            materials: if v.get("m_Materials").is_some() {
                get_models(v, "m_Materials")?
            } else {
                Vec::new()
            },
            parameters: opt_model(v, "m_Parameters")?.unwrap_or_default(),
            time: opt_f32(v, "m_Time")?.unwrap_or(5.0),
            min_vertex_distance: opt_f32(v, "m_MinVertexDistance")?.unwrap_or(0.1),
            autodestruct: opt_bool(v, "m_Autodestruct")?.unwrap_or(false),
            emitting: opt_bool(v, "m_Emitting")?.unwrap_or(true),
            width_curve: opt_model(v, "m_WidthCurve")?.unwrap_or_default(),
            width_multiplier: opt_f32(v, "m_WidthMultiplier")?.unwrap_or(1.0),
            color_gradient: opt_model(v, "m_ColorGradient")?.unwrap_or_default(),
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Materials", models_val(&self.materials)),
            ("m_Parameters", self.parameters.to_val()),
            ("m_Time", Val::F32(self.time)),
            ("m_MinVertexDistance", Val::F32(self.min_vertex_distance)),
            ("m_Autodestruct", Val::Bool(self.autodestruct)),
            ("m_Emitting", Val::Bool(self.emitting)),
            ("m_WidthCurve", self.width_curve.to_val()),
            ("m_WidthMultiplier", Val::F32(self.width_multiplier)),
            ("m_ColorGradient", self.color_gradient.to_val()),
        ])
    }
}

impl Class for TrailRenderer {
    const CLASS_ID: i32 = ids::TRAIL_RENDERER;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    #[test]
    fn reads_trail_settings_and_defaults() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 7,
                }
                .to_val(),
            ),
            ("m_Time", Val::F32(1.5)),
            ("m_MinVertexDistance", Val::F32(0.25)),
            ("m_WidthCurve", AnimationCurve::constant(0.5).to_val()),
        ]);
        let trail = TrailRenderer::from_val(&v).expect("parse");
        assert_eq!(trail.time, 1.5);
        assert_eq!(trail.min_vertex_distance, 0.25);
        assert!(trail.enabled && trail.emitting && !trail.autodestruct);
        assert_eq!(trail.width_multiplier, 1.0);
        let back = TrailRenderer::from_val(&trail.to_val()).expect("re-parse");
        assert_eq!(back.time, 1.5);
        assert_eq!(back.min_vertex_distance, 0.25);
    }
}
