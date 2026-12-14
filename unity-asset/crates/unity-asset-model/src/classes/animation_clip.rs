//! `AnimationClip` (74): binding table, muscle clip structure, the legacy
//! float curves and curve counts.
//!
//! Two curve representations live here. A non-legacy (Animator) clip bakes
//! its curves into `m_MuscleClip.m_Clip` (see
//! [`super::animation_curves`]) and names what they drive with the generic
//! bindings of `m_ClipBindingConstant`: a blend-shape weight, for example,
//! is a binding with `typeID` 137 (`SkinnedMeshRenderer`), `customType`
//! [`custom_type::BLEND_SHAPE`], `path` the CRC-32 of the renderer's
//! animation path relative to the Animator root and `attribute` the CRC-32
//! of the channel name alone. A legacy clip instead carries editor curves
//! in `m_FloatCurves`, where the same weight is a [`FloatCurve`] with
//! `attribute` `blendShape.<name>`, `path` the renderer's path as a string
//! and `classID` 137.

use super::animation_curves::Clip;
use super::curves::AnimationCurve;
use super::ids;
use crate::fields::{
    get_bool, get_f32, get_i32, get_i32s, get_model, get_models, get_string, get_u32, i, i32s_val,
    models_val, opt_i32, opt_model, opt_string, u, Model, Residual,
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

/// The `customType` values of a [`GenericBinding`] that name a property
/// Unity treats specially rather than as a plain serialized field.
pub mod custom_type {
    /// A `SkinnedMeshRenderer` blend-shape weight: `attribute` is the
    /// CRC-32 of the channel name (not of `blendShape.<name>` — that form
    /// is the legacy [`super::FloatCurve`] attribute).
    pub const BLEND_SHAPE: u32 = 20;

    /// A humanoid value on the `Animator` (typeID 95): `attribute`
    /// names the value — 7..=13 the root motion position and rotation,
    /// 14..=41 the four IK goals, 42..=136 the 95 muscles (see
    /// [`GenericBinding::humanoid_value`] and [`super::humanoid`]).
    pub const HUMANOID: u32 = 8;
}

/// What a humanoid binding (typeID 95, `customType`
/// [`custom_type::HUMANOID`]) drives, decoded from its `attribute`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HumanoidValue {
    /// Root motion position, axis 0..=2 (`x, y, z`), in units of the
    /// avatar's human scale (a standing root is at y = 1).
    RootPosition(usize),
    /// Root motion rotation, component 0..=3 (`x, y, z, w`).
    RootRotation(usize),
    /// An IK goal: `goal` 0..=3 (left foot, right foot, left hand,
    /// right hand) and `component` 0..=6 (position `x, y, z`, then
    /// rotation `x, y, z, w`).
    IkGoal {
        /// Which goal: 0 left foot, 1 right foot, 2 left hand, 3 right hand.
        goal: usize,
        /// Which component: 0..=2 position, 3..=6 rotation.
        component: usize,
    },
    /// A muscle, by index into [`super::humanoid::MUSCLES`].
    Muscle(usize),
}

impl GenericBinding {
    /// How many of the clip's curves this binding owns. Curves are numbered
    /// consecutively across the streamed, dense and constant stores and the
    /// bindings own consecutive runs of them in binding order, so a
    /// binding's first curve is the sum of the counts before it (see
    /// [`AnimationClip::curve_ranges`]). A Transform binding owns its whole
    /// vector (position / scale / Euler angles 3, rotation 4); every other
    /// float binding owns one curve; an object-reference (`isPPtrCurve`)
    /// binding owns none — its values live in `pptrCurveMapping`.
    pub fn curve_count(&self) -> usize {
        if self.is_pptr_curve {
            return 0;
        }
        if self.type_id == ids::TRANSFORM {
            match self.attribute {
                // m_LocalPosition, m_LocalScale, m_LocalEulerAnglesRaw.
                1 | 3 | 4 => 3,
                // m_LocalRotation (quaternion).
                2 => 4,
                _ => 1,
            }
        } else {
            1
        }
    }

    /// The humanoid value this binding drives, when it is a humanoid
    /// binding (on the `Animator`, `customType`
    /// [`custom_type::HUMANOID`], path 0): `attribute` 7..=13 is the
    /// root motion, 14..=41 the IK goals and 42..=136 the muscles.
    /// Attributes below 7 and above 136 are not humanoid values Unity
    /// writes and decode to `None`.
    pub fn humanoid_value(&self) -> Option<HumanoidValue> {
        if self.type_id != ids::ANIMATOR
            || self.custom_type != custom_type::HUMANOID
            || self.is_pptr_curve
        {
            return None;
        }
        Some(match self.attribute {
            7..=9 => HumanoidValue::RootPosition((self.attribute - 7) as usize),
            10..=13 => HumanoidValue::RootRotation((self.attribute - 10) as usize),
            14..=41 => {
                let at = (self.attribute - 14) as usize;
                HumanoidValue::IkGoal {
                    goal: at / 7,
                    component: at % 7,
                }
            }
            42..=136 => HumanoidValue::Muscle((self.attribute - 42) as usize),
            _ => return None,
        })
    }

    /// Whether this binding drives a `SkinnedMeshRenderer` blend-shape
    /// weight (see [`custom_type::BLEND_SHAPE`]).
    pub fn is_blend_shape(&self) -> bool {
        self.type_id == ids::SKINNED_MESH_RENDERER
            && self.custom_type == custom_type::BLEND_SHAPE
            && !self.is_pptr_curve
    }
}

/// One entry of `m_FloatCurves`: an editor curve of a legacy clip (and the
/// form an `.anim` asset carries before Unity bakes it into the muscle
/// clip). A blend-shape weight is `classID` 137 with `attribute`
/// `blendShape.<name>`; see [`FloatCurve::blend_shape_name`].
#[derive(Clone, Debug, PartialEq)]
pub struct FloatCurve {
    /// `curve`: the keyframes.
    pub curve: AnimationCurve,
    /// `attribute`: the animated property, e.g. `blendShape.Smile` or
    /// `m_LocalPosition.x`.
    pub attribute: String,
    /// `path`: the animated object's path relative to the animation root
    /// (empty for the root itself).
    pub path: String,
    /// `classID`: the Unity class id of the animated component.
    pub class_id: i32,
    /// `script`: the script for `MonoBehaviour` curves.
    pub script: PPtr,
    /// Fields not modelled above (`flags`, ...).
    pub rest: Residual,
}

impl FloatCurve {
    /// The blend-shape channel this curve drives, when it is one: a
    /// `SkinnedMeshRenderer` curve whose attribute is `blendShape.<name>`.
    pub fn blend_shape_name(&self) -> Option<&str> {
        if self.class_id != ids::SKINNED_MESH_RENDERER {
            return None;
        }
        self.attribute.strip_prefix("blendShape.")
    }
}

const FLOAT_CURVE: &[&str] = &["curve", "attribute", "path", "classID", "script"];

impl Model for FloatCurve {
    fn from_val(v: &Val) -> Result<FloatCurve> {
        Ok(FloatCurve {
            curve: opt_model(v, "curve")?.unwrap_or_default(),
            attribute: opt_string(v, "attribute")?.unwrap_or_default(),
            path: opt_string(v, "path")?.unwrap_or_default(),
            class_id: opt_i32(v, "classID")?.unwrap_or(0),
            script: opt_model(v, "script")?.unwrap_or(PPtr {
                file_id: 0,
                path_id: 0,
            }),
            rest: Residual::split(v, FLOAT_CURVE)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("curve") {
            modelled.push(("curve", self.curve.to_val()));
        }
        if self.rest.should_emit("attribute") {
            modelled.push(("attribute", Val::Str(self.attribute.clone())));
        }
        if self.rest.should_emit("path") {
            modelled.push(("path", Val::Str(self.path.clone())));
        }
        if self.rest.should_emit("classID") {
            modelled.push(("classID", i(self.class_id)));
        }
        if self.rest.should_emit("script") {
            modelled.push(("script", self.script.to_val()));
        }
        self.rest.assemble(modelled)
    }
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
    /// `m_FloatCurves`: the legacy editor curves. Empty in a baked
    /// non-legacy clip, whose curves live in the muscle clip instead.
    pub float_curves: Vec<FloatCurve>,
    /// Fields not modelled above (the other legacy curve lists, events, ...).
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

    /// Each binding with the range of curve indices it owns in the muscle
    /// clip's stores (see [`GenericBinding::curve_count`] and
    /// [`super::animation_curves::Clip::curves`]), in binding order. The
    /// ranges tile `0..muscle.clip.curve_count()` in a well-formed clip.
    pub fn curve_ranges(&self) -> Vec<(&GenericBinding, std::ops::Range<usize>)> {
        let mut at = 0usize;
        self.binding
            .bindings
            .iter()
            .map(|binding| {
                let range = at..at + binding.curve_count();
                at = range.end;
                (binding, range)
            })
            .collect()
    }

    /// Lengths of the legacy curve lists (`m_RotationCurves`, `m_FloatCurves`, ...).
    pub fn legacy_curve_counts(&self) -> Vec<(&'static str, usize)> {
        LEGACY_CURVES
            .iter()
            .map(|n| {
                let len = if *n == "m_FloatCurves" {
                    self.float_curves.len()
                } else {
                    self.rest
                        .get(n)
                        .and_then(Val::as_arr)
                        .map_or(0, <[Val]>::len)
                };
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
    "m_FloatCurves",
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
            float_curves: if v.get("m_FloatCurves").is_some() {
                get_models(v, "m_FloatCurves")?
            } else {
                Vec::new()
            },
            rest: Residual::split(v, CLIP)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_Legacy", Val::Bool(self.legacy)),
            ("m_Compressed", Val::Bool(self.compressed)),
            ("m_SampleRate", Val::F32(self.sample_rate)),
            ("m_WrapMode", i(self.wrap_mode)),
            ("m_Bounds", self.bounds.to_val()),
            ("m_MuscleClip", self.muscle.to_val()),
            ("m_ClipBindingConstant", self.binding.to_val()),
        ];
        if self.rest.should_emit("m_FloatCurves") {
            modelled.push(("m_FloatCurves", models_val(&self.float_curves)));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for AnimationClip {
    const CLASS_ID: i32 = ids::ANIMATION_CLIP;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(
        type_id: i32,
        attribute: u32,
        custom_type: u32,
        is_pptr_curve: bool,
    ) -> GenericBinding {
        GenericBinding {
            path: 0,
            attribute,
            script: PPtr {
                file_id: 0,
                path_id: 0,
            },
            type_id,
            custom_type,
            is_pptr_curve,
            rest: Residual::default(),
        }
    }

    #[test]
    fn curve_ranges_tile_in_binding_order() {
        let bindings = [
            binding(ids::TRANSFORM, 1, 0, false), // position: 3
            binding(ids::TRANSFORM, 2, 0, false), // rotation: 4
            binding(
                ids::SKINNED_MESH_RENDERER,
                123,
                custom_type::BLEND_SHAPE,
                false,
            ),
            binding(ids::SKINNED_MESH_RENDERER, 456, 21, true), // material swap: 0
            binding(65, 789, 0, false),                         // a plain float: 1
        ];
        let counts: Vec<usize> = bindings.iter().map(GenericBinding::curve_count).collect();
        assert_eq!(counts, vec![3, 4, 1, 0, 1]);
        assert!(bindings[2].is_blend_shape());
        assert!(!bindings[3].is_blend_shape());
        assert!(!bindings[0].is_blend_shape());
    }

    #[test]
    fn float_curve_names_its_blend_shape_channel() {
        let curve = FloatCurve {
            curve: AnimationCurve::constant(100.0),
            attribute: "blendShape.Smile".to_owned(),
            path: "Body".to_owned(),
            class_id: ids::SKINNED_MESH_RENDERER,
            script: PPtr {
                file_id: 0,
                path_id: 0,
            },
            rest: Residual::default(),
        };
        assert_eq!(curve.blend_shape_name(), Some("Smile"));
        // The same attribute on another class is not a blend shape.
        let other = FloatCurve {
            class_id: ids::TRANSFORM,
            ..curve.clone()
        };
        assert_eq!(other.blend_shape_name(), None);
        // Round-trips through the field tree.
        let back = FloatCurve::from_val(&curve.to_val()).unwrap();
        assert_eq!(back.attribute, "blendShape.Smile");
        assert_eq!(back.path, "Body");
        assert_eq!(back.class_id, ids::SKINNED_MESH_RENDERER);
        assert_eq!(back.curve.evaluate(0.5), 100.0);
    }

    #[test]
    fn humanoid_bindings_decode_their_attribute() {
        let humanoid = |attribute| binding(ids::ANIMATOR, attribute, custom_type::HUMANOID, false);
        assert_eq!(
            humanoid(7).humanoid_value(),
            Some(HumanoidValue::RootPosition(0))
        );
        assert_eq!(
            humanoid(9).humanoid_value(),
            Some(HumanoidValue::RootPosition(2))
        );
        assert_eq!(
            humanoid(13).humanoid_value(),
            Some(HumanoidValue::RootRotation(3))
        );
        assert_eq!(
            humanoid(14).humanoid_value(),
            Some(HumanoidValue::IkGoal {
                goal: 0,
                component: 0
            })
        );
        assert_eq!(
            humanoid(41).humanoid_value(),
            Some(HumanoidValue::IkGoal {
                goal: 3,
                component: 6
            })
        );
        // The muscles: 42 is Spine Front-Back, 97..=136 the fingers.
        assert_eq!(
            humanoid(42).humanoid_value(),
            Some(HumanoidValue::Muscle(0))
        );
        assert_eq!(
            humanoid(97).humanoid_value(),
            Some(HumanoidValue::Muscle(55))
        );
        assert_eq!(
            humanoid(136).humanoid_value(),
            Some(HumanoidValue::Muscle(94))
        );
        assert_eq!(humanoid(6).humanoid_value(), None);
        assert_eq!(humanoid(137).humanoid_value(), None);
        // The same attribute on another class or custom type is not humanoid.
        assert_eq!(
            binding(ids::TRANSFORM, 42, custom_type::HUMANOID, false).humanoid_value(),
            None
        );
        assert_eq!(binding(ids::ANIMATOR, 42, 0, false).humanoid_value(), None);
    }
}
