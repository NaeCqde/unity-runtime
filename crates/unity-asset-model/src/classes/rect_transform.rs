//! `RectTransform` (class 224): UI layout anchors, pivot, size delta and transform hierarchy.

use super::ids;
use crate::fields::{get_model, get_models, models_val, Model, Residual};
use crate::math::{Mat4, Quat, Vec2, Vec3};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `RectTransform`.
#[derive(Clone, Debug, PartialEq)]
pub struct RectTransform {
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
    /// `m_AnchorMin`: normalized lower-left anchor in parent rect.
    pub anchor_min: Vec2,
    /// `m_AnchorMax`: normalized upper-right anchor in parent rect.
    pub anchor_max: Vec2,
    /// `m_AnchoredPosition`: pivot position relative to anchor reference point.
    pub anchored_position: Vec2,
    /// `m_SizeDelta`: size relative to the distance between anchors.
    pub size_delta: Vec2,
    /// `m_Pivot`: normalized pivot point around which this rect rotates and scales.
    pub pivot: Vec2,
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
    "m_AnchorMin",
    "m_AnchorMax",
    "m_AnchoredPosition",
    "m_SizeDelta",
    "m_Pivot",
];

impl RectTransform {
    /// The local `T * R * S` matrix.
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_trs(self.local_position, self.local_rotation, self.local_scale)
    }
}

impl Model for RectTransform {
    fn from_val(v: &Val) -> Result<RectTransform> {
        Ok(RectTransform {
            game_object: get_model(v, "m_GameObject")?,
            local_rotation: get_model(v, "m_LocalRotation")?,
            local_position: get_model(v, "m_LocalPosition")?,
            local_scale: get_model(v, "m_LocalScale")?,
            children: get_models(v, "m_Children")?,
            father: get_model(v, "m_Father")?,
            anchor_min: get_model(v, "m_AnchorMin")?,
            anchor_max: get_model(v, "m_AnchorMax")?,
            anchored_position: get_model(v, "m_AnchoredPosition")?,
            size_delta: get_model(v, "m_SizeDelta")?,
            pivot: get_model(v, "m_Pivot")?,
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
            ("m_AnchorMin", self.anchor_min.to_val()),
            ("m_AnchorMax", self.anchor_max.to_val()),
            ("m_AnchoredPosition", self.anchored_position.to_val()),
            ("m_SizeDelta", self.size_delta.to_val()),
            ("m_Pivot", self.pivot.to_val()),
        ])
    }
}

impl Class for RectTransform {
    const CLASS_ID: i32 = ids::RECT_TRANSFORM;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::transform::Transform;
    use crate::fields::{i, obj};

    fn sample_val() -> Val {
        obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 10,
                }
                .to_val(),
            ),
            ("m_LocalRotation", Quat::IDENTITY.to_val()),
            ("m_LocalPosition", Vec3::new(10.0, 20.0, 0.0).to_val()),
            ("m_LocalScale", Vec3::ONE.to_val()),
            (
                "m_Children",
                Val::Arr(vec![PPtr {
                    file_id: 0,
                    path_id: 11,
                }
                .to_val()]),
            ),
            (
                "m_Father",
                PPtr {
                    file_id: 0,
                    path_id: 1,
                }
                .to_val(),
            ),
            ("m_AnchorMin", Vec2::new(0.0, 0.0).to_val()),
            ("m_AnchorMax", Vec2::new(1.0, 1.0).to_val()),
            ("m_AnchoredPosition", Vec2::new(15.0, -25.0).to_val()),
            ("m_SizeDelta", Vec2::new(200.0, 80.0).to_val()),
            ("m_Pivot", Vec2::new(0.5, 0.5).to_val()),
            ("m_ConstrainProportionsScale", i(0)),
        ])
    }

    #[test]
    fn round_trip_and_local_matrix() {
        let v = sample_val();
        let rt = RectTransform::from_val(&v).expect("parse RectTransform");
        assert_eq!(rt.game_object.path_id, 10);
        assert_eq!(rt.children.len(), 1);
        assert_eq!(rt.anchor_min, Vec2::new(0.0, 0.0));
        assert_eq!(rt.anchor_max, Vec2::new(1.0, 1.0));
        assert_eq!(rt.anchored_position, Vec2::new(15.0, -25.0));
        assert_eq!(rt.size_delta, Vec2::new(200.0, 80.0));
        assert_eq!(rt.pivot, Vec2::new(0.5, 0.5));
        assert_eq!(rt.local_matrix().translation(), Vec3::new(10.0, 20.0, 0.0));
        assert!(v.identical(&rt.to_val()));
    }

    #[test]
    fn class_ids_and_transform_compatibility() {
        assert!(RectTransform::accepts(ids::RECT_TRANSFORM));
        assert!(!RectTransform::accepts(ids::TRANSFORM));
        assert!(Transform::accepts(ids::TRANSFORM));
        assert!(Transform::accepts(ids::RECT_TRANSFORM));
    }
}
