//! `Avatar` (90): humanoid bone mapping, skeleton description and the `m_TOS` name table.

use super::ids;
use crate::fields::{
    get_hash_names, get_i32, get_i32s, get_model, get_models, get_string, get_u32s, hash_names_val,
    i, i32s_val, models_val, u32s_val, Model, Residual,
};
use crate::math::{Quat, Vec3};
use crate::object::Class;
use anyhow::Result;
use unity_asset_io::Val;

/// One `HumanBone`: the rig bone a humanoid slot is mapped to.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanBone {
    /// `m_BoneName`: the name of the rig GameObject.
    pub bone_name: String,
    /// `m_HumanName`: the humanoid slot (`LeftUpperLeg`, ...).
    pub human_name: String,
    /// Fields not modelled above (`m_Limit`).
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
    /// Fields not modelled above (muscle limits, twists, ...).
    pub rest: Residual,
}

/// The structural part of `m_Avatar` (`AvatarConstant`).
#[derive(Clone, Debug, PartialEq)]
pub struct AvatarConstant {
    /// `m_SkeletonNameIDArray`: CRC-32 of each skeleton node's path.
    pub skeleton_name_ids: Vec<u32>,
    /// `m_HumanSkeletonIndexArray`: skeleton node index per human bone.
    pub human_skeleton_index: Vec<i32>,
    /// `m_HumanSkeletonReverseIndexArray`: human bone index per skeleton node (or -1).
    pub human_skeleton_reverse_index: Vec<i32>,
    /// `m_RootMotionBoneIndex`.
    pub root_motion_bone_index: i32,
    /// Fields not modelled above (skeleton, poses, the human constant).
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
}

impl Model for HumanBone {
    fn from_val(v: &Val) -> Result<HumanBone> {
        Ok(HumanBone {
            bone_name: get_string(v, "m_BoneName")?,
            human_name: get_string(v, "m_HumanName")?,
            rest: Residual::split(v, &["m_BoneName", "m_HumanName"])?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_BoneName", Val::Str(self.bone_name.clone())),
            ("m_HumanName", Val::Str(self.human_name.clone())),
        ])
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

impl Model for HumanDescription {
    fn from_val(v: &Val) -> Result<HumanDescription> {
        Ok(HumanDescription {
            human: get_models(v, "m_Human")?,
            skeleton: get_models(v, "m_Skeleton")?,
            rest: Residual::split(v, &["m_Human", "m_Skeleton"])?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Human", models_val(&self.human)),
            ("m_Skeleton", models_val(&self.skeleton)),
        ])
    }
}

const CONSTANT: &[&str] = &[
    "m_SkeletonNameIDArray",
    "m_HumanSkeletonIndexArray",
    "m_HumanSkeletonReverseIndexArray",
    "m_RootMotionBoneIndex",
];

impl Model for AvatarConstant {
    fn from_val(v: &Val) -> Result<AvatarConstant> {
        Ok(AvatarConstant {
            skeleton_name_ids: get_u32s(v, "m_SkeletonNameIDArray")?,
            human_skeleton_index: get_i32s(v, "m_HumanSkeletonIndexArray")?,
            human_skeleton_reverse_index: get_i32s(v, "m_HumanSkeletonReverseIndexArray")?,
            root_motion_bone_index: get_i32(v, "m_RootMotionBoneIndex")?,
            rest: Residual::split(v, CONSTANT)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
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
        ])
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
            avatar_size: crate::fields::get_u32(v, "m_AvatarSize")?,
            avatar: get_model(v, "m_Avatar")?,
            tos: get_hash_names(v, "m_TOS")?,
            human_description: get_model(v, "m_HumanDescription")?,
            rest: Residual::split(v, AVATAR)?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_AvatarSize", crate::fields::u(self.avatar_size)),
            ("m_Avatar", self.avatar.to_val()),
            ("m_TOS", hash_names_val(&self.tos)),
            ("m_HumanDescription", self.human_description.to_val()),
        ])
    }
}

impl Class for Avatar {
    const CLASS_ID: i32 = ids::AVATAR;
}
