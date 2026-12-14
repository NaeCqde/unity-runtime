//! `LineRenderer` (class 120): a camera-facing ribbon through a list of points,
//! with a width curve and a colour gradient along its length.

use super::curves::{AnimationCurve, Gradient};
use super::ids;
use super::ribbon::LineParameters;
use crate::fields::{
    get_model, get_models, models_val, opt_bool, opt_f32, opt_model, Model, Residual,
};
use crate::math::Vec3;
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `LineRenderer`. The renderer-base fields Unity serializes alongside
/// (shadow casting, sorting, lightmap assignment, ...) stay in [`Self::rest`].
#[derive(Clone, Debug, PartialEq)]
pub struct LineRenderer {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Materials` (the first draws the ribbon).
    pub materials: Vec<PPtr>,
    /// `m_Parameters`.
    pub parameters: LineParameters,
    /// `m_UseWorldSpace`: positions are world-space, not transform-local.
    pub use_world_space: bool,
    /// `m_Loop`: connect the last point back to the first.
    pub loop_: bool,
    /// `m_Positions`.
    pub positions: Vec<Vec3>,
    /// `m_WidthCurve`: width along the line (`0..=1`), before the multiplier.
    pub width_curve: AnimationCurve,
    /// `m_WidthMultiplier`.
    pub width_multiplier: f32,
    /// `m_ColorGradient`: vertex colour along the line.
    pub color_gradient: Gradient,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Materials",
    "m_Parameters",
    "m_UseWorldSpace",
    "m_Loop",
    "m_Positions",
    "m_WidthCurve",
    "m_WidthMultiplier",
    "m_ColorGradient",
];

impl Model for LineRenderer {
    fn from_val(v: &Val) -> Result<LineRenderer> {
        Ok(LineRenderer {
            game_object: get_model(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            materials: if v.get("m_Materials").is_some() {
                get_models(v, "m_Materials")?
            } else {
                Vec::new()
            },
            parameters: opt_model(v, "m_Parameters")?.unwrap_or_default(),
            use_world_space: opt_bool(v, "m_UseWorldSpace")?.unwrap_or(true),
            loop_: opt_bool(v, "m_Loop")?.unwrap_or(false),
            positions: if v.get("m_Positions").is_some() {
                get_models(v, "m_Positions")?
            } else {
                Vec::new()
            },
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
            ("m_UseWorldSpace", Val::Bool(self.use_world_space)),
            ("m_Loop", Val::Bool(self.loop_)),
            ("m_Positions", models_val(&self.positions)),
            ("m_WidthCurve", self.width_curve.to_val()),
            ("m_WidthMultiplier", Val::F32(self.width_multiplier)),
            ("m_ColorGradient", self.color_gradient.to_val()),
        ])
    }
}

impl Class for LineRenderer {
    const CLASS_ID: i32 = ids::LINE_RENDERER;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};
    use crate::types::Color;

    #[test]
    fn reads_positions_width_and_gradient() {
        let gradient = Gradient {
            color_keys: vec![
                (
                    0.0,
                    Color {
                        r: 1.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                ),
                (
                    1.0,
                    Color {
                        r: 0.0,
                        g: 0.0,
                        b: 1.0,
                        a: 1.0,
                    },
                ),
            ],
            alpha_keys: vec![(0.0, 1.0), (1.0, 0.5)],
            ..Gradient::default()
        };
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 5,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
            (
                "m_Materials",
                Val::Arr(vec![PPtr {
                    file_id: 0,
                    path_id: 6,
                }
                .to_val()]),
            ),
            (
                "m_Parameters",
                obj(vec![
                    ("numCornerVertices", i(4)),
                    ("alignment", i(0)),
                    ("textureMode", i(1)),
                ]),
            ),
            ("m_UseWorldSpace", Val::Bool(false)),
            ("m_Loop", Val::Bool(true)),
            (
                "m_Positions",
                Val::Arr(vec![
                    Vec3::new(0.0, 0.0, 0.0).to_val(),
                    Vec3::new(1.0, 2.0, 0.0).to_val(),
                ]),
            ),
            ("m_WidthCurve", AnimationCurve::constant(0.2).to_val()),
            ("m_WidthMultiplier", Val::F32(2.0)),
            ("m_ColorGradient", gradient.to_val()),
            ("m_CastShadows", i(0)),
        ]);
        let line = LineRenderer::from_val(&v).expect("parse");
        assert_eq!(line.positions.len(), 2);
        assert_eq!(line.positions[1], Vec3::new(1.0, 2.0, 0.0));
        assert!(!line.use_world_space && line.loop_);
        assert_eq!(line.parameters.num_corner_vertices, 4);
        assert_eq!(line.width_multiplier, 2.0);
        assert!((line.width_curve.evaluate(0.5) - 0.2).abs() < 1e-6);
        assert_eq!(line.color_gradient.evaluate(0.0)[0], 1.0);
        assert!(line.rest.get("m_CastShadows").is_some());
        let back = LineRenderer::from_val(&line.to_val()).expect("re-parse");
        assert_eq!(back.positions, line.positions);
        assert_eq!(back.color_gradient.evaluate(1.0)[2], 1.0);
    }
}
