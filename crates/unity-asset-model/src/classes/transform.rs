//! `Transform` (class 4) and `RectTransform` (class 224): local TRS and hierarchy links.

use super::ids;
use crate::fields::{get_model, get_models, models_val, Model, Residual};
use crate::math::{Mat4, Quat, Vec3};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Transform` (also reads `RectTransform`, keeping its extra fields in `rest`).
#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_LocalRotation`.
    pub local_rotation: Quat,
    /// `m_LocalPosition`.
    pub local_position: Vec3,
    /// `m_LocalScale`.
    pub local_scale: Vec3,
    /// `m_Children`.
    pub children: Vec<PPtr>,
    /// `m_Father` (null for roots).
    pub father: PPtr,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_LocalRotation",
    "m_LocalPosition",
    "m_LocalScale",
    "m_Children",
    "m_Father",
];

impl Transform {
    /// The local `T * R * S` matrix.
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_trs(self.local_position, self.local_rotation, self.local_scale)
    }
}

impl Model for Transform {
    fn from_val(v: &Val) -> Result<Transform> {
        Ok(Transform {
            game_object: get_model(v, "m_GameObject")?,
            local_rotation: get_model(v, "m_LocalRotation")?,
            local_position: get_model(v, "m_LocalPosition")?,
            local_scale: get_model(v, "m_LocalScale")?,
            children: get_models(v, "m_Children")?,
            father: get_model(v, "m_Father")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_LocalRotation", self.local_rotation.to_val()),
            ("m_LocalPosition", self.local_position.to_val()),
            ("m_LocalScale", self.local_scale.to_val()),
            ("m_Children", models_val(&self.children)),
            ("m_Father", self.father.to_val()),
        ])
    }
}

impl Class for Transform {
    const CLASS_ID: i32 = ids::TRANSFORM;

    fn accepts(class_id: i32) -> bool {
        class_id == ids::TRANSFORM || class_id == ids::RECT_TRANSFORM
    }
}
