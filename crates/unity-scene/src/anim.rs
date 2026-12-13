//! Evaluating animation-clip curves into bone transforms at a time `t`.
//!
//! [`sample`] walks every track of an [`unity_render_core::model::Animation`], interpolates its keyframes at
//! `t`, and returns the local transform of each bone. The result feeds [`crate::skin`], which turns
//! it into the bone palette the GPU skinning shader uses.

use unity_render_core::math::{decompose_trs, lerp3, slerp, Mat4};
use unity_render_core::model::{Animation, Bone, BoneTrack};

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

impl BonePose {
    /// The neutral pose: no translation, identity rotation, unit scale.
    pub fn neutral() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }

    /// The pose encoded by a column-major 4x4 local matrix.
    pub fn from_matrix(m: &Mat4) -> Self {
        let (translation, rotation, scale) = decompose_trs(m);
        Self {
            translation,
            rotation,
            scale,
        }
    }

    /// The local 4x4 matrix `T * R * S` for this pose.
    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_trs(self.translation, self.rotation, self.scale)
    }
}

/// Sample every track of `animation` at time `t`, returning one [`BonePose`] per bone.
///
/// The returned vector is indexed by bone, so bone `i`'s pose is `poses[i]`, and it is as long as
/// the highest bone index any track drives plus one. Bones the clip does not drive are filled with
/// [`BonePose::neutral`]; the caller replaces those with the bone's bind pose (see
/// [`sample_bones`], which does exactly that).
pub fn sample(animation: &Animation, t: f32) -> Vec<BonePose> {
    let mut max_bone = 0usize;
    for track in &animation.tracks {
        max_bone = max_bone.max(track.bone as usize);
    }
    let mut poses = vec![BonePose::neutral(); max_bone + 1];
    for track in &animation.tracks {
        let idx = track.bone as usize;
        if idx < poses.len() {
            poses[idx] = sample_track(track, t);
        }
    }
    poses
}

/// Sample `animation` at time `t` into one pose per bone of `bones`, filling bones the clip does
/// not drive with their bind pose. This is the form the renderer and [`crate::skin`] consume.
pub fn sample_bones(animation: &Animation, t: f32, bones: &[Bone]) -> Vec<BonePose> {
    let mut poses: Vec<BonePose> = bones
        .iter()
        .map(|b| BonePose::from_matrix(&Mat4(b.bind_local)))
        .collect();
    let sampled = sample(animation, t);
    for (i, pose) in sampled.into_iter().enumerate() {
        if i < poses.len() {
            poses[i] = pose;
        }
    }
    poses
}

/// Interpolate one track at time `t`. Exposed for the unit tests.
///
/// Translations and scales interpolate linearly; rotations slerp. Times outside the keyframe range
/// clamp to the first or last keyframe. An empty track yields [`BonePose::neutral`].
pub fn sample_track(track: &BoneTrack, t: f32) -> BonePose {
    if track.times.is_empty() {
        return BonePose::neutral();
    }
    if track.times.len() == 1 || t <= track.times[0] {
        return keyframe(track, 0);
    }
    let last = track.times.len() - 1;
    if t >= track.times[last] {
        return keyframe(track, last);
    }
    // Find the interval [i, i+1] containing t.
    let mut i = 0;
    while i + 1 < track.times.len() && track.times[i + 1] < t {
        i += 1;
    }
    let t0 = track.times[i];
    let t1 = track.times[i + 1];
    let span = t1 - t0;
    let f = if span.abs() < 1e-12 {
        0.0
    } else {
        (t - t0) / span
    };
    let translation = if track.translations.len() == track.times.len() {
        lerp3(track.translations[i], track.translations[i + 1], f)
    } else {
        [0.0; 3]
    };
    let scale = if track.scales.len() == track.times.len() {
        lerp3(track.scales[i], track.scales[i + 1], f)
    } else {
        [1.0; 3]
    };
    let rotation = if track.rotations.len() == track.times.len() {
        slerp(track.rotations[i], track.rotations[i + 1], f)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    BonePose {
        translation,
        rotation,
        scale,
    }
}

/// The keyframe at index `i` of a track, as a full pose.
fn keyframe(track: &BoneTrack, i: usize) -> BonePose {
    let translation = *track.translations.get(i).unwrap_or(&[0.0; 3]);
    let rotation = *track.rotations.get(i).unwrap_or(&[0.0, 0.0, 0.0, 1.0]);
    let scale = *track.scales.get(i).unwrap_or(&[1.0; 3]);
    BonePose {
        translation,
        rotation,
        scale,
    }
}
