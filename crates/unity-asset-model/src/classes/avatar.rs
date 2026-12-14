//! `Avatar` (90): humanoid bone mapping, skeleton description and the `m_TOS` name table.
//!
//! Beyond the editor-facing description (`m_HumanDescription`), the
//! runtime constant (`m_Avatar`) carries everything evaluating a
//! humanoid clip needs: the avatar skeleton (every node of the rig, by
//! bone-name CRC) and its T-pose, and the human constant — a second,
//! smaller skeleton holding only the human bones, each with the
//! [`Axes`] that turn muscle values into a local rotation (see
//! [`Axes::rotation`] and [`super::humanoid`]).

use super::ids;
use crate::fields::{
    f32s_val, get_f32, get_f32s, get_hash_names, get_i32, get_i32s, get_model, get_models,
    get_string, get_u32, get_u32s, hash_names_val, i, i32s_val, models_val, obj, opt_bool, opt_f32,
    opt_model, opt_string, u, u32s_val, Model, Residual,
};
use crate::hash::crc32;
use crate::math::{Quat, Vec3};
use crate::object::Class;
use anyhow::Result;
use unity_asset_io::Val;

/// One `HumanLimit`: the authored muscle limits of a human bone, in
/// degrees. All zero with `modified` false means the bone uses Unity's
/// default limits, which the runtime constant's [`Axes`] already carry
/// (in radians) either way.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanLimit {
    /// `m_Min`: the minimum rotation per axis, in degrees.
    pub min: Vec3,
    /// `m_Max`: the maximum rotation per axis, in degrees.
    pub max: Vec3,
    /// `m_Value`: the bone's rotation in the T-pose, in degrees.
    pub value: Vec3,
    /// `m_Length`: the bone length Unity measured.
    pub length: f32,
    /// `m_Modified`: whether the limits were edited away from the defaults.
    pub modified: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for HumanLimit {
    fn default() -> Self {
        HumanLimit {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
            value: Vec3::ZERO,
            length: 0.0,
            modified: false,
            rest: Residual::default(),
        }
    }
}

/// One `HumanBone`: the rig bone a humanoid slot is mapped to.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanBone {
    /// `m_BoneName`: the name of the rig GameObject.
    pub bone_name: String,
    /// `m_HumanName`: the humanoid slot (`LeftUpperLeg`, ...).
    pub human_name: String,
    /// `m_Limit`: the authored muscle limits of the slot.
    pub limit: HumanLimit,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// One `SkeletonBone` of the `HumanDescription`.
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonBone {
    /// `m_Name`.
    pub name: String,
    /// `m_ParentName` (empty for the skeleton root).
    pub parent_name: String,
    /// `m_Position`.
    pub position: Vec3,
    /// `m_Rotation`.
    pub rotation: Quat,
    /// `m_Scale`.
    pub scale: Vec3,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// `m_HumanDescription`.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanDescription {
    /// `m_Human`: the humanoid bone mapping.
    pub human: Vec<HumanBone>,
    /// `m_Skeleton`: the rig in T-pose.
    pub skeleton: Vec<SkeletonBone>,
    /// `m_ArmTwist`: how much of the upper arm's twist the forearm takes.
    pub arm_twist: f32,
    /// `m_ForeArmTwist`.
    pub fore_arm_twist: f32,
    /// `m_UpperLegTwist`.
    pub upper_leg_twist: f32,
    /// `m_LegTwist`.
    pub leg_twist: f32,
    /// `m_ArmStretch`.
    pub arm_stretch: f32,
    /// `m_LegStretch`.
    pub leg_stretch: f32,
    /// `m_FeetSpacing`.
    pub feet_spacing: f32,
    /// `m_GlobalScale`.
    pub global_scale: f32,
    /// `m_RootMotionBoneName` (empty for the hips).
    pub root_motion_bone_name: String,
    /// `m_HasTranslationDoF`.
    pub has_translation_dof: bool,
    /// `m_HasExtraRoot`.
    pub has_extra_root: bool,
    /// `m_SkeletonHasParents`.
    pub skeleton_has_parents: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// One node of a runtime skeleton (`Skeleton`'s `m_Node`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkeletonNode {
    /// `m_ParentId`: the parent node's index, or -1 for the root.
    pub parent_id: i32,
    /// `m_AxesId`: the node's [`Axes`] index, or -1 when it has none
    /// (the avatar skeleton's nodes never do; the human skeleton's do).
    pub axes_id: i32,
}

/// The rotation limits of an [`Axes`], in radians, per axis
/// (0 twist, 1 secondary, 2 primary flexion; see [`super::humanoid`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxesLimit {
    /// `m_Min`.
    pub min: Vec3,
    /// `m_Max`.
    pub max: Vec3,
}

impl Default for AxesLimit {
    fn default() -> Self {
        AxesLimit {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        }
    }
}

/// One `Axes` of the human skeleton: how a human bone's muscle values
/// become its local rotation.
#[derive(Clone, Debug, PartialEq)]
pub struct Axes {
    /// `m_PreQ`: the rotation from the parent's space into muscle space.
    pub pre_q: Quat,
    /// `m_PostQ`: the rotation out of muscle space into the bone's
    /// local space (applied inverted, see [`Axes::rotation`]).
    pub post_q: Quat,
    /// `m_Sgn`: the sign of each axis, so a muscle's positive direction
    /// is the same anatomical motion on both sides of the body.
    pub sgn: Vec3,
    /// `m_Limit`: the angle a muscle value of -1 / +1 reaches, in radians.
    pub limit: AxesLimit,
    /// `m_Length`: the bone length Unity measured.
    pub length: f32,
    /// `m_Type`.
    pub axes_type: i32,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for Axes {
    fn default() -> Self {
        Axes {
            pre_q: Quat::IDENTITY,
            post_q: Quat::IDENTITY,
            sgn: Vec3::ONE,
            limit: AxesLimit::default(),
            length: 0.0,
            axes_type: 0,
            rest: Residual::default(),
        }
    }
}

impl Axes {
    /// The signed angle, in radians, a muscle `value` on `axis`
    /// (0, 1 or 2) rotates the bone: the value scales to the limit on
    /// its side of zero (`+1` is `m_Max`, `-1` is `m_Min`), then the
    /// axis sign applies. Values outside `-1..=1` are not clamped —
    /// clips use them to force a joint past its limit.
    pub fn angle(&self, axis: usize, value: f32) -> f32 {
        let (min, max, sgn) = match axis {
            0 => (self.limit.min.x, self.limit.max.x, self.sgn.x),
            1 => (self.limit.min.y, self.limit.max.y, self.sgn.y),
            _ => (self.limit.min.z, self.limit.max.z, self.sgn.z),
        };
        let angle = if value >= 0.0 {
            value * max
        } else {
            value * -min
        };
        angle * sgn
    }

    /// The bone's local rotation for the muscle `values` of its three
    /// axes (0 twist, 1 secondary, 2 primary flexion; an axis the clip
    /// does not drive is 0, the reference pose):
    /// `pre_q * (qy * qz * qx) * post_q^-1`, where `qx`/`qy`/`qz` are
    /// the per-axis rotations of [`Axes::angle`].
    ///
    /// Verified against a real avatar: its T-pose muscle values
    /// reproduce the human skeleton pose rotations (mean |dot| 0.999
    /// over the 52 driven bones; the residual is the generic proxy
    /// clip the values came from, not the formula).
    pub fn rotation(&self, values: [f32; 3]) -> Quat {
        let axis_quat = |axis: usize| {
            let (sin, cos) = (self.angle(axis, values[axis]) * 0.5).sin_cos();
            match axis {
                0 => Quat::new(sin, 0.0, 0.0, cos),
                1 => Quat::new(0.0, sin, 0.0, cos),
                _ => Quat::new(0.0, 0.0, sin, cos),
            }
        };
        let dof = axis_quat(1).mul(&axis_quat(2)).mul(&axis_quat(0));
        self.pre_q.mul(&dof).mul(&self.post_q.inverse()).normalize()
    }
}

/// A runtime skeleton (`Skeleton`): the nodes, their ids and, for the
/// human skeleton, each node's [`Axes`]. Stored wrapped in a `data`
/// struct, which this type unwraps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    /// `m_Node`.
    pub nodes: Vec<SkeletonNode>,
    /// `m_ID`: one id per node. In the avatar skeleton it is the CRC-32
    /// of the bone's name; in the human skeleton, of its animation path
    /// (the `m_TOS` key).
    pub ids: Vec<u32>,
    /// `m_AxesArray` (empty in the avatar skeleton).
    pub axes: Vec<Axes>,
    /// Fields not modelled above (inside `data`).
    pub rest: Residual,
}

/// One local transform of a skeleton pose (`m_X`'s `t` / `q` / `s`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XForm {
    /// `t`: local translation.
    pub translation: Vec3,
    /// `q`: local rotation.
    pub rotation: Quat,
    /// `s`: local scale.
    pub scale: Vec3,
}

impl Default for XForm {
    fn default() -> Self {
        XForm {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

/// A runtime skeleton pose (`SkeletonPose`): one [`XForm`] per skeleton
/// node, in node order. Stored wrapped in a `data` struct.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkeletonPose {
    /// `m_X`.
    pub x: Vec<XForm>,
    /// Fields not modelled above (inside `data`).
    pub rest: Residual,
}

/// A hand of the human constant (`m_LeftHand` / `m_RightHand`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HandConstant {
    /// `m_HandBoneIndex`: the human-skeleton nodes of the finger bones.
    pub hand_bone_index: Vec<i32>,
    /// Fields not modelled above (inside `data`).
    pub rest: Residual,
}

/// The human constant (`m_Human` of the avatar constant): the human
/// skeleton and the settings muscle evaluation needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HumanConstant {
    /// `m_RootX`: the root transform of the human skeleton.
    pub root_x: XForm,
    /// `m_Skeleton`: the human bones only, root first, each with its
    /// [`Axes`] (the root has none).
    pub skeleton: Skeleton,
    /// `m_SkeletonPose`: the human skeleton in T-pose.
    pub skeleton_pose: SkeletonPose,
    /// `m_LeftHand`.
    pub left_hand: HandConstant,
    /// `m_RightHand`.
    pub right_hand: HandConstant,
    /// `m_HumanBoneIndex`.
    pub human_bone_index: Vec<i32>,
    /// `m_HumanBoneMass`.
    pub human_bone_mass: Vec<f32>,
    /// `m_Scale`: the avatar's human scale; a clip's root-motion
    /// position is in units of it (a standing root is at y = 1).
    pub scale: f32,
    /// `m_ArmTwist`.
    pub arm_twist: f32,
    /// `m_ForeArmTwist`.
    pub fore_arm_twist: f32,
    /// `m_UpperLegTwist`.
    pub upper_leg_twist: f32,
    /// `m_LegTwist`.
    pub leg_twist: f32,
    /// `m_ArmStretch`.
    pub arm_stretch: f32,
    /// `m_LegStretch`.
    pub leg_stretch: f32,
    /// `m_FeetSpacing`.
    pub feet_spacing: f32,
    /// `m_HasLeftHand`.
    pub has_left_hand: bool,
    /// `m_HasRightHand`.
    pub has_right_hand: bool,
    /// `m_HasTDoF`: translation degrees of freedom are enabled.
    pub has_t_dof: bool,
    /// Fields not modelled above (inside `data`).
    pub rest: Residual,
}

/// The structural part of `m_Avatar` (`AvatarConstant`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AvatarConstant {
    /// `m_SkeletonNameIDArray`: CRC-32 of each avatar-skeleton node's
    /// bone name.
    pub skeleton_name_ids: Vec<u32>,
    /// `m_HumanSkeletonIndexArray`: avatar-skeleton node index per
    /// human-skeleton node (root included).
    pub human_skeleton_index: Vec<i32>,
    /// `m_HumanSkeletonReverseIndexArray`: human-skeleton node index
    /// per avatar-skeleton node (or -1).
    pub human_skeleton_reverse_index: Vec<i32>,
    /// `m_RootMotionBoneIndex`.
    pub root_motion_bone_index: i32,
    /// `m_AvatarSkeleton`: every node of the rig.
    pub avatar_skeleton: Skeleton,
    /// `m_AvatarSkeletonPose`: the rig in T-pose.
    pub avatar_skeleton_pose: SkeletonPose,
    /// `m_DefaultPose`.
    pub default_pose: SkeletonPose,
    /// `m_Human`: the human constant.
    pub human: HumanConstant,
    /// `m_RootMotionBoneX`.
    pub root_motion_bone_x: XForm,
    /// `m_RootMotionSkeleton`.
    pub root_motion_skeleton: Skeleton,
    /// `m_RootMotionSkeletonPose`.
    pub root_motion_skeleton_pose: SkeletonPose,
    /// `m_RootMotionSkeletonIndexArray`.
    pub root_motion_skeleton_index: Vec<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// A typed `Avatar`.
#[derive(Clone, Debug, PartialEq)]
pub struct Avatar {
    /// `m_Name`.
    pub name: String,
    /// `m_AvatarSize`.
    pub avatar_size: u32,
    /// `m_Avatar`.
    pub avatar: AvatarConstant,
    /// `m_TOS`: CRC-32 of a node path → the path.
    pub tos: Vec<(u32, String)>,
    /// `m_HumanDescription`.
    pub human_description: HumanDescription,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// One human bone of an avatar, resolved across the human skeleton, the
/// name table and the description: what evaluating muscle curves
/// against this avatar needs per bone. See [`Avatar::humanoid_bones`].
#[derive(Clone, Copy, Debug)]
pub struct HumanoidBone<'a> {
    /// The node's index in the human skeleton (0 is the root, which
    /// carries no muscles).
    pub node: usize,
    /// The bone's animation path relative to the Animator root, from
    /// `m_TOS` (`Armature/Hips/Spine`, ...), when registered there.
    pub path: Option<&'a str>,
    /// The humanoid slot (`LeftUpperLeg`, ...), when the description
    /// maps this bone to one.
    pub human_name: Option<&'a str>,
    /// The bone's muscle axes, when it has any (every node but the root).
    pub axes: Option<&'a Axes>,
    /// The bone's local transform in the T-pose.
    pub pose: Option<&'a XForm>,
}

impl Avatar {
    /// The skeleton node path registered for `hash` in `m_TOS`.
    pub fn path_of(&self, hash: u32) -> Option<&str> {
        self.tos
            .iter()
            .find(|(h, _)| *h == hash)
            .map(|(_, p)| p.as_str())
    }

    /// Number of skeleton nodes of the runtime avatar.
    pub fn skeleton_node_count(&self) -> usize {
        self.avatar.skeleton_name_ids.len()
    }

    /// Every human-skeleton node resolved to its path, humanoid slot,
    /// muscle axes and T-pose transform, in node order.
    ///
    /// The slot is found through the avatar skeleton: the human node's
    /// avatar-skeleton node (`m_HumanSkeletonIndexArray`) names the rig
    /// bone by CRC-32 of its name (`m_SkeletonNameIDArray`), and the
    /// description's mapping is keyed by that name. A rig with two
    /// bones of one name resolves to the first mapping of that name.
    pub fn humanoid_bones(&self) -> Vec<HumanoidBone<'_>> {
        let human = &self.avatar.human;
        human
            .skeleton
            .nodes
            .iter()
            .enumerate()
            .map(|(node, skeleton_node)| {
                let path = human
                    .skeleton
                    .ids
                    .get(node)
                    .and_then(|id| self.path_of(*id));
                let human_name = self
                    .avatar
                    .human_skeleton_index
                    .get(node)
                    .and_then(|index| usize::try_from(*index).ok())
                    .and_then(|index| self.avatar.skeleton_name_ids.get(index))
                    .and_then(|name_id| {
                        self.human_description
                            .human
                            .iter()
                            .find(|bone| crc32(&bone.bone_name) == *name_id)
                    })
                    .map(|bone| bone.human_name.as_str());
                let axes = usize::try_from(skeleton_node.axes_id)
                    .ok()
                    .and_then(|index| human.skeleton.axes.get(index));
                HumanoidBone {
                    node,
                    path,
                    human_name,
                    axes,
                    pose: human.skeleton_pose.x.get(node),
                }
            })
            .collect()
    }
}

const HUMAN_LIMIT: &[&str] = &["m_Min", "m_Max", "m_Value", "m_Length", "m_Modified"];

impl Model for HumanLimit {
    fn from_val(v: &Val) -> Result<HumanLimit> {
        Ok(HumanLimit {
            min: opt_model(v, "m_Min")?.unwrap_or(Vec3::ZERO),
            max: opt_model(v, "m_Max")?.unwrap_or(Vec3::ZERO),
            value: opt_model(v, "m_Value")?.unwrap_or(Vec3::ZERO),
            length: opt_f32(v, "m_Length")?.unwrap_or(0.0),
            modified: opt_bool(v, "m_Modified")?.unwrap_or(false),
            rest: Residual::split(v, HUMAN_LIMIT)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Min") {
            modelled.push(("m_Min", self.min.to_val()));
        }
        if self.rest.should_emit("m_Max") {
            modelled.push(("m_Max", self.max.to_val()));
        }
        if self.rest.should_emit("m_Value") {
            modelled.push(("m_Value", self.value.to_val()));
        }
        if self.rest.should_emit("m_Length") {
            modelled.push(("m_Length", Val::F32(self.length)));
        }
        if self.rest.should_emit("m_Modified") {
            modelled.push(("m_Modified", Val::Bool(self.modified)));
        }
        self.rest.assemble(modelled)
    }
}

impl Model for HumanBone {
    fn from_val(v: &Val) -> Result<HumanBone> {
        Ok(HumanBone {
            bone_name: get_string(v, "m_BoneName")?,
            human_name: get_string(v, "m_HumanName")?,
            limit: opt_model(v, "m_Limit")?.unwrap_or_default(),
            rest: Residual::split(v, &["m_BoneName", "m_HumanName", "m_Limit"])?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_BoneName", Val::Str(self.bone_name.clone())),
            ("m_HumanName", Val::Str(self.human_name.clone())),
        ];
        if self.rest.should_emit("m_Limit") {
            modelled.push(("m_Limit", self.limit.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

const SKELETON_BONE: &[&str] = &[
    "m_Name",
    "m_ParentName",
    "m_Position",
    "m_Rotation",
    "m_Scale",
];

impl Model for SkeletonBone {
    fn from_val(v: &Val) -> Result<SkeletonBone> {
        Ok(SkeletonBone {
            name: get_string(v, "m_Name")?,
            parent_name: get_string(v, "m_ParentName")?,
            position: get_model(v, "m_Position")?,
            rotation: get_model(v, "m_Rotation")?,
            scale: get_model(v, "m_Scale")?,
            rest: Residual::split(v, SKELETON_BONE)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_ParentName", Val::Str(self.parent_name.clone())),
            ("m_Position", self.position.to_val()),
            ("m_Rotation", self.rotation.to_val()),
            ("m_Scale", self.scale.to_val()),
        ])
    }
}

const HUMAN_DESCRIPTION: &[&str] = &[
    "m_Human",
    "m_Skeleton",
    "m_ArmTwist",
    "m_ForeArmTwist",
    "m_UpperLegTwist",
    "m_LegTwist",
    "m_ArmStretch",
    "m_LegStretch",
    "m_FeetSpacing",
    "m_GlobalScale",
    "m_RootMotionBoneName",
    "m_HasTranslationDoF",
    "m_HasExtraRoot",
    "m_SkeletonHasParents",
];

impl Model for HumanDescription {
    fn from_val(v: &Val) -> Result<HumanDescription> {
        Ok(HumanDescription {
            human: get_models(v, "m_Human")?,
            skeleton: get_models(v, "m_Skeleton")?,
            arm_twist: opt_f32(v, "m_ArmTwist")?.unwrap_or(0.0),
            fore_arm_twist: opt_f32(v, "m_ForeArmTwist")?.unwrap_or(0.0),
            upper_leg_twist: opt_f32(v, "m_UpperLegTwist")?.unwrap_or(0.0),
            leg_twist: opt_f32(v, "m_LegTwist")?.unwrap_or(0.0),
            arm_stretch: opt_f32(v, "m_ArmStretch")?.unwrap_or(0.0),
            leg_stretch: opt_f32(v, "m_LegStretch")?.unwrap_or(0.0),
            feet_spacing: opt_f32(v, "m_FeetSpacing")?.unwrap_or(0.0),
            global_scale: opt_f32(v, "m_GlobalScale")?.unwrap_or(0.0),
            root_motion_bone_name: opt_string(v, "m_RootMotionBoneName")?.unwrap_or_default(),
            has_translation_dof: opt_bool(v, "m_HasTranslationDoF")?.unwrap_or(false),
            has_extra_root: opt_bool(v, "m_HasExtraRoot")?.unwrap_or(false),
            skeleton_has_parents: opt_bool(v, "m_SkeletonHasParents")?.unwrap_or(false),
            rest: Residual::split(v, HUMAN_DESCRIPTION)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_Human", models_val(&self.human)),
            ("m_Skeleton", models_val(&self.skeleton)),
        ];
        for (name, value) in [
            ("m_ArmTwist", self.arm_twist),
            ("m_ForeArmTwist", self.fore_arm_twist),
            ("m_UpperLegTwist", self.upper_leg_twist),
            ("m_LegTwist", self.leg_twist),
            ("m_ArmStretch", self.arm_stretch),
            ("m_LegStretch", self.leg_stretch),
            ("m_FeetSpacing", self.feet_spacing),
            ("m_GlobalScale", self.global_scale),
        ] {
            if self.rest.should_emit(name) {
                modelled.push((name, Val::F32(value)));
            }
        }
        if self.rest.should_emit("m_RootMotionBoneName") {
            modelled.push((
                "m_RootMotionBoneName",
                Val::Str(self.root_motion_bone_name.clone()),
            ));
        }
        for (name, value) in [
            ("m_HasTranslationDoF", self.has_translation_dof),
            ("m_HasExtraRoot", self.has_extra_root),
            ("m_SkeletonHasParents", self.skeleton_has_parents),
        ] {
            if self.rest.should_emit(name) {
                modelled.push((name, Val::Bool(value)));
            }
        }
        self.rest.assemble(modelled)
    }
}

impl Model for SkeletonNode {
    fn from_val(v: &Val) -> Result<SkeletonNode> {
        Ok(SkeletonNode {
            parent_id: get_i32(v, "m_ParentId")?,
            axes_id: get_i32(v, "m_AxesId")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_ParentId", i(self.parent_id)),
            ("m_AxesId", i(self.axes_id)),
        ])
    }
}

impl Model for AxesLimit {
    fn from_val(v: &Val) -> Result<AxesLimit> {
        Ok(AxesLimit {
            min: get_model(v, "m_Min")?,
            max: get_model(v, "m_Max")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_Min", self.min.to_val()),
            ("m_Max", self.max.to_val()),
        ])
    }
}

const AXES: &[&str] = &[
    "m_PreQ", "m_PostQ", "m_Sgn", "m_Limit", "m_Length", "m_Type",
];

impl Model for Axes {
    fn from_val(v: &Val) -> Result<Axes> {
        Ok(Axes {
            pre_q: get_model(v, "m_PreQ")?,
            post_q: get_model(v, "m_PostQ")?,
            sgn: get_model(v, "m_Sgn")?,
            limit: get_model(v, "m_Limit")?,
            length: get_f32(v, "m_Length")?,
            axes_type: get_i32(v, "m_Type")?,
            rest: Residual::split(v, AXES)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_PreQ", self.pre_q.to_val()),
            ("m_PostQ", self.post_q.to_val()),
            ("m_Sgn", self.sgn.to_val()),
            ("m_Limit", self.limit.to_val()),
            ("m_Length", Val::F32(self.length)),
            ("m_Type", i(self.axes_type)),
        ])
    }
}

/// The `data` struct a runtime skeleton or pose is wrapped in.
fn data_of(v: &Val) -> &Val {
    v.get("data").unwrap_or(v)
}

impl Model for Skeleton {
    fn from_val(v: &Val) -> Result<Skeleton> {
        let data = data_of(v);
        Ok(Skeleton {
            nodes: get_models(data, "m_Node")?,
            ids: get_u32s(data, "m_ID")?,
            axes: get_models(data, "m_AxesArray")?,
            rest: Residual::split(data, &["m_Node", "m_ID", "m_AxesArray"])?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![(
            "data",
            self.rest.assemble(vec![
                ("m_Node", models_val(&self.nodes)),
                ("m_ID", u32s_val(&self.ids)),
                ("m_AxesArray", models_val(&self.axes)),
            ]),
        )])
    }
}

impl Model for XForm {
    fn from_val(v: &Val) -> Result<XForm> {
        Ok(XForm {
            translation: get_model(v, "t")?,
            rotation: get_model(v, "q")?,
            scale: get_model(v, "s")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("t", self.translation.to_val()),
            ("q", self.rotation.to_val()),
            ("s", self.scale.to_val()),
        ])
    }
}

impl Model for SkeletonPose {
    fn from_val(v: &Val) -> Result<SkeletonPose> {
        let data = data_of(v);
        Ok(SkeletonPose {
            x: get_models(data, "m_X")?,
            rest: Residual::split(data, &["m_X"])?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![(
            "data",
            self.rest.assemble(vec![("m_X", models_val(&self.x))]),
        )])
    }
}

impl Model for HandConstant {
    fn from_val(v: &Val) -> Result<HandConstant> {
        let data = data_of(v);
        Ok(HandConstant {
            hand_bone_index: get_i32s(data, "m_HandBoneIndex")?,
            rest: Residual::split(data, &["m_HandBoneIndex"])?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![(
            "data",
            self.rest
                .assemble(vec![("m_HandBoneIndex", i32s_val(&self.hand_bone_index))]),
        )])
    }
}

const HUMAN_CONSTANT: &[&str] = &[
    "m_RootX",
    "m_Skeleton",
    "m_SkeletonPose",
    "m_LeftHand",
    "m_RightHand",
    "m_HumanBoneIndex",
    "m_HumanBoneMass",
    "m_Scale",
    "m_ArmTwist",
    "m_ForeArmTwist",
    "m_UpperLegTwist",
    "m_LegTwist",
    "m_ArmStretch",
    "m_LegStretch",
    "m_FeetSpacing",
    "m_HasLeftHand",
    "m_HasRightHand",
    "m_HasTDoF",
];

impl Model for HumanConstant {
    fn from_val(v: &Val) -> Result<HumanConstant> {
        let data = data_of(v);
        Ok(HumanConstant {
            root_x: opt_model(data, "m_RootX")?.unwrap_or_default(),
            skeleton: opt_model(data, "m_Skeleton")?.unwrap_or_default(),
            skeleton_pose: opt_model(data, "m_SkeletonPose")?.unwrap_or_default(),
            left_hand: opt_model(data, "m_LeftHand")?.unwrap_or_default(),
            right_hand: opt_model(data, "m_RightHand")?.unwrap_or_default(),
            human_bone_index: if data.get("m_HumanBoneIndex").is_some() {
                get_i32s(data, "m_HumanBoneIndex")?
            } else {
                Vec::new()
            },
            human_bone_mass: if data.get("m_HumanBoneMass").is_some() {
                get_f32s(data, "m_HumanBoneMass")?
            } else {
                Vec::new()
            },
            scale: opt_f32(data, "m_Scale")?.unwrap_or(0.0),
            arm_twist: opt_f32(data, "m_ArmTwist")?.unwrap_or(0.0),
            fore_arm_twist: opt_f32(data, "m_ForeArmTwist")?.unwrap_or(0.0),
            upper_leg_twist: opt_f32(data, "m_UpperLegTwist")?.unwrap_or(0.0),
            leg_twist: opt_f32(data, "m_LegTwist")?.unwrap_or(0.0),
            arm_stretch: opt_f32(data, "m_ArmStretch")?.unwrap_or(0.0),
            leg_stretch: opt_f32(data, "m_LegStretch")?.unwrap_or(0.0),
            feet_spacing: opt_f32(data, "m_FeetSpacing")?.unwrap_or(0.0),
            has_left_hand: opt_bool(data, "m_HasLeftHand")?.unwrap_or(false),
            has_right_hand: opt_bool(data, "m_HasRightHand")?.unwrap_or(false),
            has_t_dof: opt_bool(data, "m_HasTDoF")?.unwrap_or(false),
            rest: Residual::split(data, HUMAN_CONSTANT)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled: Vec<(&str, Val)> = Vec::new();
        if self.rest.should_emit("m_RootX") {
            modelled.push(("m_RootX", self.root_x.to_val()));
        }
        if self.rest.should_emit("m_Skeleton") {
            modelled.push(("m_Skeleton", self.skeleton.to_val()));
        }
        if self.rest.should_emit("m_SkeletonPose") {
            modelled.push(("m_SkeletonPose", self.skeleton_pose.to_val()));
        }
        if self.rest.should_emit("m_LeftHand") {
            modelled.push(("m_LeftHand", self.left_hand.to_val()));
        }
        if self.rest.should_emit("m_RightHand") {
            modelled.push(("m_RightHand", self.right_hand.to_val()));
        }
        if self.rest.should_emit("m_HumanBoneIndex") {
            modelled.push(("m_HumanBoneIndex", i32s_val(&self.human_bone_index)));
        }
        if self.rest.should_emit("m_HumanBoneMass") {
            modelled.push(("m_HumanBoneMass", f32s_val(&self.human_bone_mass)));
        }
        for (name, value) in [
            ("m_Scale", self.scale),
            ("m_ArmTwist", self.arm_twist),
            ("m_ForeArmTwist", self.fore_arm_twist),
            ("m_UpperLegTwist", self.upper_leg_twist),
            ("m_LegTwist", self.leg_twist),
            ("m_ArmStretch", self.arm_stretch),
            ("m_LegStretch", self.leg_stretch),
            ("m_FeetSpacing", self.feet_spacing),
        ] {
            if self.rest.should_emit(name) {
                modelled.push((name, Val::F32(value)));
            }
        }
        for (name, value) in [
            ("m_HasLeftHand", self.has_left_hand),
            ("m_HasRightHand", self.has_right_hand),
            ("m_HasTDoF", self.has_t_dof),
        ] {
            if self.rest.should_emit(name) {
                modelled.push((name, Val::Bool(value)));
            }
        }
        obj(vec![("data", self.rest.assemble(modelled))])
    }
}

const CONSTANT: &[&str] = &[
    "m_SkeletonNameIDArray",
    "m_HumanSkeletonIndexArray",
    "m_HumanSkeletonReverseIndexArray",
    "m_RootMotionBoneIndex",
    "m_AvatarSkeleton",
    "m_AvatarSkeletonPose",
    "m_DefaultPose",
    "m_Human",
    "m_RootMotionBoneX",
    "m_RootMotionSkeleton",
    "m_RootMotionSkeletonPose",
    "m_RootMotionSkeletonIndexArray",
];

impl Model for AvatarConstant {
    fn from_val(v: &Val) -> Result<AvatarConstant> {
        Ok(AvatarConstant {
            skeleton_name_ids: get_u32s(v, "m_SkeletonNameIDArray")?,
            human_skeleton_index: get_i32s(v, "m_HumanSkeletonIndexArray")?,
            human_skeleton_reverse_index: get_i32s(v, "m_HumanSkeletonReverseIndexArray")?,
            root_motion_bone_index: get_i32(v, "m_RootMotionBoneIndex")?,
            avatar_skeleton: opt_model(v, "m_AvatarSkeleton")?.unwrap_or_default(),
            avatar_skeleton_pose: opt_model(v, "m_AvatarSkeletonPose")?.unwrap_or_default(),
            default_pose: opt_model(v, "m_DefaultPose")?.unwrap_or_default(),
            human: opt_model(v, "m_Human")?.unwrap_or_default(),
            root_motion_bone_x: opt_model(v, "m_RootMotionBoneX")?.unwrap_or_default(),
            root_motion_skeleton: opt_model(v, "m_RootMotionSkeleton")?.unwrap_or_default(),
            root_motion_skeleton_pose: opt_model(v, "m_RootMotionSkeletonPose")?
                .unwrap_or_default(),
            root_motion_skeleton_index: if v.get("m_RootMotionSkeletonIndexArray").is_some() {
                get_i32s(v, "m_RootMotionSkeletonIndexArray")?
            } else {
                Vec::new()
            },
            rest: Residual::split(v, CONSTANT)?,
        })
    }
    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_SkeletonNameIDArray", u32s_val(&self.skeleton_name_ids)),
            (
                "m_HumanSkeletonIndexArray",
                i32s_val(&self.human_skeleton_index),
            ),
            (
                "m_HumanSkeletonReverseIndexArray",
                i32s_val(&self.human_skeleton_reverse_index),
            ),
            ("m_RootMotionBoneIndex", i(self.root_motion_bone_index)),
        ];
        if self.rest.should_emit("m_AvatarSkeleton") {
            modelled.push(("m_AvatarSkeleton", self.avatar_skeleton.to_val()));
        }
        if self.rest.should_emit("m_AvatarSkeletonPose") {
            modelled.push(("m_AvatarSkeletonPose", self.avatar_skeleton_pose.to_val()));
        }
        if self.rest.should_emit("m_DefaultPose") {
            modelled.push(("m_DefaultPose", self.default_pose.to_val()));
        }
        if self.rest.should_emit("m_Human") {
            modelled.push(("m_Human", self.human.to_val()));
        }
        if self.rest.should_emit("m_RootMotionBoneX") {
            modelled.push(("m_RootMotionBoneX", self.root_motion_bone_x.to_val()));
        }
        if self.rest.should_emit("m_RootMotionSkeleton") {
            modelled.push(("m_RootMotionSkeleton", self.root_motion_skeleton.to_val()));
        }
        if self.rest.should_emit("m_RootMotionSkeletonPose") {
            modelled.push((
                "m_RootMotionSkeletonPose",
                self.root_motion_skeleton_pose.to_val(),
            ));
        }
        if self.rest.should_emit("m_RootMotionSkeletonIndexArray") {
            modelled.push((
                "m_RootMotionSkeletonIndexArray",
                i32s_val(&self.root_motion_skeleton_index),
            ));
        }
        self.rest.assemble(modelled)
    }
}

const AVATAR: &[&str] = &[
    "m_Name",
    "m_AvatarSize",
    "m_Avatar",
    "m_TOS",
    "m_HumanDescription",
];

impl Model for Avatar {
    fn from_val(v: &Val) -> Result<Avatar> {
        Ok(Avatar {
            name: get_string(v, "m_Name")?,
            avatar_size: get_u32(v, "m_AvatarSize")?,
            avatar: get_model(v, "m_Avatar")?,
            tos: get_hash_names(v, "m_TOS")?,
            human_description: get_model(v, "m_HumanDescription")?,
            rest: Residual::split(v, AVATAR)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_AvatarSize", u(self.avatar_size)),
            ("m_Avatar", self.avatar.to_val()),
            ("m_TOS", hash_names_val(&self.tos)),
            ("m_HumanDescription", self.human_description.to_val()),
        ])
    }
}

impl Class for Avatar {
    const CLASS_ID: i32 = ids::AVATAR;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axes() -> Axes {
        // A left upper arm's axes as a real avatar stores them: limits
        // x ±90° (roll), y ±100° (front-back), z -60..100° (down-up),
        // sign z flipped, pre/post a quarter turn about x and its inverse
        // so the zero-muscle rotation is the identity.
        let quarter = std::f32::consts::FRAC_1_SQRT_2;
        Axes {
            pre_q: Quat::new(quarter, 0.0, 0.0, quarter),
            post_q: Quat::new(quarter, 0.0, 0.0, quarter),
            sgn: Vec3::new(1.0, 1.0, -1.0),
            limit: AxesLimit {
                min: Vec3::new(
                    -90.0f32.to_radians(),
                    -100.0f32.to_radians(),
                    -60.0f32.to_radians(),
                ),
                max: Vec3::new(
                    90.0f32.to_radians(),
                    100.0f32.to_radians(),
                    100.0f32.to_radians(),
                ),
            },
            ..Default::default()
        }
    }

    #[test]
    fn muscle_values_scale_to_the_limit_on_their_side_of_zero() {
        let axes = axes();
        // Down-up (axis 2, sign -1): +1 reaches the 100° max, -1 the
        // -60° min, both sign-flipped; past the limit is not clamped.
        assert!((axes.angle(2, 1.0).to_degrees() + 100.0).abs() < 1e-3);
        assert!((axes.angle(2, -1.0).to_degrees() - 60.0).abs() < 1e-3);
        assert!((axes.angle(2, 0.5).to_degrees() + 50.0).abs() < 1e-3);
        assert!((axes.angle(2, 2.0).to_degrees() + 200.0).abs() < 1e-3);
        // Roll (axis 0, sign +1) is symmetric.
        assert!((axes.angle(0, -0.5).to_degrees() + 45.0).abs() < 1e-3);
    }

    #[test]
    fn zero_muscles_give_the_pre_post_rotation() {
        let axes = axes();
        let q = axes.rotation([0.0, 0.0, 0.0]);
        assert!(q.w.abs() > 0.9999, "identity expected, got {q:?}");
        // One driven axis rotates away from it by that axis' angle.
        let q = axes.rotation([0.0, 0.0, 1.0]);
        let angle = 2.0 * q.w.abs().acos().to_degrees();
        assert!((angle - 100.0).abs() < 0.1, "angle {angle}");
    }

    #[test]
    fn humanoid_bones_resolve_path_slot_and_axes() {
        let avatar = Avatar {
            name: "test".to_owned(),
            avatar_size: 0,
            avatar: AvatarConstant {
                skeleton_name_ids: vec![0, crc32("SpineBone")],
                human_skeleton_index: vec![0, 1],
                human: HumanConstant {
                    skeleton: Skeleton {
                        nodes: vec![
                            SkeletonNode {
                                parent_id: -1,
                                axes_id: -1,
                            },
                            SkeletonNode {
                                parent_id: 0,
                                axes_id: 0,
                            },
                        ],
                        ids: vec![crc32("Armature"), crc32("Armature/SpineBone")],
                        axes: vec![axes()],
                        rest: Residual::default(),
                    },
                    skeleton_pose: SkeletonPose {
                        x: vec![XForm::default(), XForm::default()],
                        rest: Residual::default(),
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            tos: vec![
                (crc32("Armature"), "Armature".to_owned()),
                (crc32("Armature/SpineBone"), "Armature/SpineBone".to_owned()),
            ],
            human_description: HumanDescription {
                human: vec![HumanBone {
                    bone_name: "SpineBone".to_owned(),
                    human_name: "Spine".to_owned(),
                    limit: HumanLimit::default(),
                    rest: Residual::default(),
                }],
                skeleton: Vec::new(),
                arm_twist: 0.0,
                fore_arm_twist: 0.0,
                upper_leg_twist: 0.0,
                leg_twist: 0.0,
                arm_stretch: 0.0,
                leg_stretch: 0.0,
                feet_spacing: 0.0,
                global_scale: 0.0,
                root_motion_bone_name: String::new(),
                has_translation_dof: false,
                has_extra_root: false,
                skeleton_has_parents: false,
                rest: Residual::default(),
            },
            rest: Residual::default(),
        };
        let bones = avatar.humanoid_bones();
        assert_eq!(bones.len(), 2);
        assert_eq!(bones[0].path, Some("Armature"));
        assert_eq!(bones[0].human_name, None);
        assert!(bones[0].axes.is_none());
        assert_eq!(bones[1].path, Some("Armature/SpineBone"));
        assert_eq!(bones[1].human_name, Some("Spine"));
        assert!(bones[1].axes.is_some());
        assert!(bones[1].pose.is_some());
    }
}
