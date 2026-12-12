//! Evaluating animation-clip curves into bone transforms at a time `t`.
//!
//! [`sample`] walks every track of an [`crate::model::Animation`], interpolates its keyframes at
//! `t`, and returns the local transform of each bone. The result feeds [`crate::skin`], which turns
//! it into the bone palette the GPU skinning shader uses.

use crate::model::{Animation, BoneTrack};

/// The local transform of one bone at time `t`: translation, rotation and scale.
#[derive(Debug, Clone, Copy, Default)]
pub struct BonePose {
    /// The bone's local translation.
    pub translation: [f32; 3],
    /// The bone's local rotation, as a quaternion `x, y, z, w`.
    pub rotation: [f32; 4],
    /// The bone's local scale.
    pub scale: [f32; 3],
}

/// Sample every track of `animation` at time `t`, returning one [`BonePose`] per bone.
///
/// The returned vector is indexed by bone, so bone `i`'s pose is `poses[i]`. Bones the clip does
/// not drive keep their bind pose, which the caller fills in from [`crate::model::Bone::bind_local`].
pub fn sample(animation: &Animation, t: f32) -> Vec<BonePose> {
    let _ = (animation, t);
    todo!("interpolate every track at t")
}

/// Interpolate one track at time `t`. Exposed for the unit tests.
pub fn sample_track(track: &BoneTrack, t: f32) -> BonePose {
    let _ = (track, t);
    todo!("interpolate one track at t")
}