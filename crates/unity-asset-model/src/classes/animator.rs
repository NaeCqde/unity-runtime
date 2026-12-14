//! `Animator` (95) and `AnimatorController` (91).

use super::ids;
use crate::fields::{
    get_bool, get_hash_names, get_i32, get_model, get_models, get_string, hash_names_val, i,
    models_val, Model, Residual,
};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Animator` component.
#[derive(Clone, Debug, PartialEq)]
pub struct Animator {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Avatar`.
    pub avatar: PPtr,
    /// `m_Controller`.
    pub controller: PPtr,
    /// `m_CullingMode`.
    pub culling_mode: i32,
    /// `m_ApplyRootMotion`.
    pub apply_root_motion: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// A typed `AnimatorController`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatorController {
    /// `m_Name`.
    pub name: String,
    /// `m_TOS`: CRC-32 → name table for layers, states, parameters and paths.
    pub tos: Vec<(u32, String)>,
    /// `m_AnimationClips`: one `PPtr<AnimationClip>` per clip slot.
    pub animation_clips: Vec<PPtr>,
    /// `m_ControllerSize`.
    pub controller_size: i32,
    /// Fields not modelled above (the `m_Controller` state-machine constant).
    pub rest: Residual,
}

const ANIMATOR_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Avatar",
    "m_Controller",
    "m_CullingMode",
    "m_ApplyRootMotion",
];

const CONTROLLER_MODELLED: &[&str] = &["m_Name", "m_TOS", "m_AnimationClips", "m_ControllerSize"];

impl AnimatorController {
    /// The name registered for `hash` in `m_TOS`.
    pub fn name_of(&self, hash: u32) -> Option<&str> {
        self.tos
            .iter()
            .find(|(h, _)| *h == hash)
            .map(|(_, n)| n.as_str())
    }

    /// Number of layers in the state-machine constant.
    pub fn layer_count(&self) -> usize {
        self.rest
            .get("m_Controller")
            .and_then(|c| c.get("m_LayerArray"))
            .and_then(Val::as_arr)
            .map_or(0, <[Val]>::len)
    }
}

impl Model for Animator {
    fn from_val(v: &Val) -> Result<Animator> {
        Ok(Animator {
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            avatar: get_model(v, "m_Avatar")?,
            controller: get_model(v, "m_Controller")?,
            culling_mode: get_i32(v, "m_CullingMode")?,
            apply_root_motion: get_bool(v, "m_ApplyRootMotion")?,
            rest: Residual::split(v, ANIMATOR_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Avatar", self.avatar.to_val()),
            ("m_Controller", self.controller.to_val()),
            ("m_CullingMode", i(self.culling_mode)),
            ("m_ApplyRootMotion", Val::Bool(self.apply_root_motion)),
        ])
    }
}

impl Class for Animator {
    const CLASS_ID: i32 = ids::ANIMATOR;
}

impl Model for AnimatorController {
    fn from_val(v: &Val) -> Result<AnimatorController> {
        Ok(AnimatorController {
            name: get_string(v, "m_Name")?,
            tos: get_hash_names(v, "m_TOS")?,
            animation_clips: get_models(v, "m_AnimationClips")?,
            controller_size: get_i32(v, "m_ControllerSize")?,
            rest: Residual::split(v, CONTROLLER_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_TOS", hash_names_val(&self.tos)),
            ("m_AnimationClips", models_val(&self.animation_clips)),
            ("m_ControllerSize", i(self.controller_size)),
        ])
    }
}

impl Class for AnimatorController {
    const CLASS_ID: i32 = ids::ANIMATOR_CONTROLLER;
}
