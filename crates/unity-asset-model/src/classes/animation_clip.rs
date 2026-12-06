//! `AnimationClip` (74): binding table, muscle clip structure and curve counts.

use super::animation_curves::Clip;
use super::ids;
use crate::fields::{
    get_bool, get_f32, get_i32, get_i32s, get_model, get_models, get_string, get_u32, i, i32s_val,
    models_val, u, Model, Residual,
};
use crate::object::Class;
use crate::types::{Aabb, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// One `GenericBinding`: what a curve animates.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericBinding {
    /// `path`: CRC-32 of the transform path, relative to the animator root.
    pub path: u32,
    /// `attribute`: hash of the animated property.
    pub attribute: u32,
    /// `script`: the script for `MonoBehaviour` bindings.
    pub script: PPtr,
    /// `typeID`: the Unity class id of the animated component.
    pub type_id: i32,
    /// `customType`.
    pub custom_type: u32,
    /// `isPPtrCurve`.
    pub is_pptr_curve: bool,
    /// Fields not modelled above (`isIntCurve`, ...).
    pub rest: Residual,
}

/// `m_ClipBindingConstant`.
#[derive(Clone, Debug, PartialEq)]
pub struct BindingConstant {
    /// `genericBindings`.
    pub bindings: Vec<GenericBinding>,
    /// `pptrCurveMapping`.
    pub pptr_curve_mapping: Vec<PPtr>,
}

/// The structural view of `m_MuscleClip`.
#[derive(Clone, Debug, PartialEq)]
pub struct MuscleClip {
    /// `m_StartTime`.
    pub start_time: f32,
    /// `m_StopTime`.
    pub stop_time: f32,
    /// `m_Clip`: streamed, dense and constant curves.
    pub clip: Clip,
    /// `m_IndexArray`: curve index → value index.
    pub index_array: Vec<i32>,
    /// Fields not modelled above (delta pose, root transforms, flags).
    pub rest: Residual,
}

/// A typed `AnimationClip`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationClip {
    /// `m_Name`.
    pub name: String,
    /// `m_Legacy`.
    pub legacy: bool,
    /// `m_Compressed`.
    pub compressed: bool,
    /// `m_SampleRate`.
    pub sample_rate: f32,
    /// `m_WrapMode`.
    pub wrap_mode: i32,
    /// `m_Bounds`.
    pub bounds: Aabb,
    /// `m_MuscleClip`.
    pub muscle: MuscleClip,
    /// `m_ClipBindingConstant`.
    pub binding: BindingConstant,
    /// Fields not modelled above (the legacy curve lists, events, ...).
    pub rest: Residual,
}

const LEGACY_CURVES: [&str; 7] = [
    "m_RotationCurves",
    "m_CompressedRotationCurves",
    "m_EulerCurves",
    "m_PositionCurves",
    "m_ScaleCurves",
    "m_FloatCurves",
    "m_PPtrCurves",
];

impl AnimationClip {
    /// Every `GenericBinding`, in the order Unity stored them.
    pub fn bindings(&self) -> impl Iterator<Item = &GenericBinding> {
        self.binding.bindings.iter()
    }

    /// The binding that animates the transform whose CRC-32 is `path`.
    ///
    /// The first match wins: several bindings may share a path when a clip animates more than one
    /// property of the same transform, so a tool that wants all of them walks [`Self::bindings`]
    /// and filters on `path` and `attribute`.
    pub fn binding(&self, path: u32) -> Option<&GenericBinding> {
        self.bindings().find(|binding| binding.path == path)
    }

    /// Every binding that animates the transform whose CRC-32 is `path`.
    pub fn bindings_of(&self, path: u32) -> impl Iterator<Item = &GenericBinding> {
        self.bindings().filter(move |binding| binding.path == path)
    }

    /// Lengths of the legacy curve lists (`m_RotationCurves`, `m_FloatCurves`, ...).
    pub fn legacy_curve_counts(&self) -> Vec<(&'static str, usize)> {
        LEGACY_CURVES
            .iter()
            .map(|n| {
                let len = self
                    .rest
                    .get(n)
                    .and_then(Val::as_arr)
                    .map_or(0, <[Val]>::len);
                (*n, len)
            })
            .collect()
    }
}

impl Model for GenericBinding {
    fn from_val(v: &Val) -> Result<GenericBinding> {
        Ok(GenericBinding {
            path: get_u32(v, "path")?,
            attribute: get_u32(v, "attribute")?,
            script: get_model(v, "script")?,
            type_id: get_i32(v, "typeID")?,
            custom_type: get_u32(v, "customType")?,
            is_pptr_curve: get_bool(v, "isPPtrCurve")?,
            rest: Residual::split(
                v,
                &[
                    "path",
                    "attribute",
                    "script",
                    "typeID",
                    "customType",
                    "isPPtrCurve",
                ],
            )?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("path", u(self.path)),
            ("attribute", u(self.attribute)),
            ("script", self.script.to_val()),
            ("typeID", i(self.type_id)),
            ("customType", u(self.custom_type)),
            ("isPPtrCurve", Val::Bool(self.is_pptr_curve)),
        ])
    }
}

impl Model for BindingConstant {
    fn from_val(v: &Val) -> Result<BindingConstant> {
        Ok(BindingConstant {
            bindings: get_models(v, "genericBindings")?,
            pptr_curve_mapping: get_models(v, "pptrCurveMapping")?,
        })
    }
    fn to_val(&self) -> Val {
        crate::fields::obj(vec![
            ("genericBindings", models_val(&self.bindings)),
            ("pptrCurveMapping", models_val(&self.pptr_curve_mapping)),
        ])
    }
}

const MUSCLE: &[&str] = &["m_StartTime", "m_StopTime", "m_Clip", "m_IndexArray"];

impl Model for MuscleClip {
    fn from_val(v: &Val) -> Result<MuscleClip> {
        Ok(MuscleClip {
            start_time: get_f32(v, "m_StartTime")?,
            stop_time: get_f32(v, "m_StopTime")?,
            clip: get_model(v, "m_Clip")?,
            index_array: get_i32s(v, "m_IndexArray")?,
            rest: Residual::split(v, MUSCLE)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_StartTime", Val::F32(self.start_time)),
            ("m_StopTime", Val::F32(self.stop_time)),
            ("m_Clip", self.clip.to_val()),
            ("m_IndexArray", i32s_val(&self.index_array)),
        ])
    }
}

const CLIP: &[&str] = &[
    "m_Name",
    "m_Legacy",
    "m_Compressed",
    "m_SampleRate",
    "m_WrapMode",
    "m_Bounds",
    "m_MuscleClip",
    "m_ClipBindingConstant",
];

impl Model for AnimationClip {
    fn from_val(v: &Val) -> Result<AnimationClip> {
        Ok(AnimationClip {
            name: get_string(v, "m_Name")?,
            legacy: get_bool(v, "m_Legacy")?,
            compressed: get_bool(v, "m_Compressed")?,
            sample_rate: get_f32(v, "m_SampleRate")?,
            wrap_mode: get_i32(v, "m_WrapMode")?,
            bounds: get_model(v, "m_Bounds")?,
            muscle: get_model(v, "m_MuscleClip")?,
            binding: get_model(v, "m_ClipBindingConstant")?,
            rest: Residual::split(v, CLIP)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Legacy", Val::Bool(self.legacy)),
            ("m_Compressed", Val::Bool(self.compressed)),
            ("m_SampleRate", Val::F32(self.sample_rate)),
            ("m_WrapMode", i(self.wrap_mode)),
            ("m_Bounds", self.bounds.to_val()),
            ("m_MuscleClip", self.muscle.to_val()),
            ("m_ClipBindingConstant", self.binding.to_val()),
        ])
    }
}

impl Class for AnimationClip {
    const CLASS_ID: i32 = ids::ANIMATION_CLIP;
}
