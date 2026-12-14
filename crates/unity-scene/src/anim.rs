//! Evaluating animation-clip curves into bone transforms and blend-shape
//! weights at a time `t`.
//!
//! [`sample`] walks every track of an [`unity_render_core::model::Animation`], interpolates its keyframes at
//! `t`, and returns the local transform of each bone. The result feeds [`crate::skin`], which turns
//! it into the bone palette the GPU skinning shader uses. The same clip's
//! blend-shape tracks are sampled by [`sample_blend_shapes`] into the
//! mesh's weights, which [`crate::skin`] morphs with before skinning.

use unity_render_core::math::{decompose_trs, Mat4};
use unity_render_core::model::{Animation, Bone, BoneTrack, CurveKey};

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
/// the highest bone index any track drives plus one. Bones the clip does not drive, and axes a
/// track does not drive, are filled from [`BonePose::neutral`]; the caller that knows the bind
/// pose replaces those with it (see [`sample_bones`], which does exactly that).
pub fn sample(animation: &Animation, t: f32) -> Vec<BonePose> {
    let Some(max_bone) = animation.tracks.iter().map(|track| track.bone).max() else {
        return Vec::new();
    };
    let mut poses = vec![BonePose::neutral(); max_bone as usize + 1];
    for track in &animation.tracks {
        let idx = track.bone as usize;
        poses[idx] = sample_track(track, t, poses[idx]);
    }
    poses
}

/// Sample `animation` at time `t` into one pose per bone of `bones`, filling bones (and axes)
/// the clip does not drive with their bind pose. This is the form the renderer and
/// [`crate::skin`] consume.
pub fn sample_bones(animation: &Animation, t: f32, bones: &[Bone]) -> Vec<BonePose> {
    let mut poses: Vec<BonePose> = bones
        .iter()
        .map(|b| BonePose::from_matrix(&Mat4(b.bind_local)))
        .collect();
    for track in &animation.tracks {
        if let Some(pose) = poses.get_mut(track.bone as usize) {
            *pose = sample_track(track, t, *pose);
        }
    }
    poses
}

/// Sample one track at time `t` over `base` (the bone's bind pose): an axis
/// the track drives takes its curve's value then, an axis it does not
/// keeps `base`'s, so a rotation-only track leaves the position and scale
/// at the bind pose. Curve segments are the cubic polynomials Unity baked,
/// so easing and stepped keys reproduce exactly; a driven quaternion is
/// normalized (a degenerate one keeps `base`'s rotation), and Euler angles
/// (degrees, Unity's Z-X-Y application order) are used only when no
/// quaternion axis is driven.
pub fn sample_track(track: &BoneTrack, t: f32, base: BonePose) -> BonePose {
    let mut pose = base;
    for axis in 0..3 {
        if let Some(value) = sample_curve(&track.position[axis], t) {
            pose.translation[axis] = value;
        }
        if let Some(value) = sample_curve(&track.scale[axis], t) {
            pose.scale[axis] = value;
        }
    }
    if track.rotation.iter().any(|curve| !curve.is_empty()) {
        let mut quat = base.rotation;
        for axis in 0..4 {
            if let Some(value) = sample_curve(&track.rotation[axis], t) {
                quat[axis] = value;
            }
        }
        let norm = quat.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 1e-6 && norm.is_finite() {
            pose.rotation = quat.map(|v| v / norm);
        }
    } else if track.euler.iter().any(|curve| !curve.is_empty()) {
        let degrees = [0, 1, 2].map(|axis| sample_curve(&track.euler[axis], t).unwrap_or(0.0));
        pose.rotation = quat_from_euler_degrees(degrees);
    }
    pose
}

/// One curve's value at time `t`, or `None` when the curve is empty (the
/// axis is not driven). Times before the first key clamp to its value and
/// after the last key to the last key's value.
fn sample_curve(keys: &[CurveKey], t: f32) -> Option<f32> {
    let first = keys.first()?;
    if t <= first.time {
        return Some(first.coeff[3]);
    }
    let last = keys[keys.len() - 1];
    if t >= last.time {
        return Some(last.coeff[3]);
    }
    let n = keys.partition_point(|k| k.time <= t);
    let key = keys[n - 1];
    // Double precision: short segments carry huge coefficients that cancel.
    let s = f64::from(t - key.time);
    let [a, b, c, d] = key.coeff.map(f64::from);
    Some((((a * s + b) * s + c) * s + d) as f32)
}

/// The quaternion `x, y, z, w` of Euler angles in degrees, applied in
/// Unity's order: around Z, then X, then Y (`q = qy * qx * qz`).
fn quat_from_euler_degrees(degrees: [f32; 3]) -> [f32; 4] {
    let half = degrees.map(|d| (d.to_radians() * 0.5).sin_cos());
    let [(sx, cx), (sy, cy), (sz, cz)] = half;
    [
        cy * sx * cz + sy * cx * sz,
        sy * cx * cz - cy * sx * sz,
        cy * cx * sz - sy * sx * cz,
        cy * cx * cz + sy * sx * sz,
    ]
}

/// Sample one blend-shape track at time `t`: the weight (Unity's 0..=100
/// scale) its `blendShape.<name>` curve holds then. Times before the first
/// key and after the last clamp to that key's weight; inside the range the
/// segment's cubic polynomial is evaluated as Unity baked it, so easing
/// and stepped keys reproduce exactly. An empty track yields 0.
pub fn sample_blend_shape_track(track: &unity_render_core::model::BlendShapeTrack, t: f32) -> f32 {
    sample_curve(&track.keys, t).unwrap_or(0.0)
}

/// Drive `weights` (a mesh's [`unity_render_core::model::RenderMesh::blend_shape_weights`])
/// from `animation`'s blend-shape tracks at time `t`, the weight half of
/// the same single-clip playback [`sample_bones`] does for bones: a channel
/// the clip drives takes the curve's weight, a channel it does not keeps
/// the weight it already has (the authored or runtime-set one). `weights`
/// grows with zeros to cover every driven channel. Returns whether any
/// weight actually changed, so the caller can mark the morph dirty only
/// then — a clip holding a weight constant does not re-upload the mesh
/// every frame.
pub fn sample_blend_shapes(animation: &Animation, t: f32, weights: &mut Vec<f32>) -> bool {
    let mut changed = false;
    for track in &animation.blend_shape_tracks {
        let channel = track.channel as usize;
        if weights.len() <= channel {
            weights.resize(channel + 1, 0.0);
        }
        let weight = sample_blend_shape_track(track, t);
        if weights[channel] != weight {
            weights[channel] = weight;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::model::{BlendShapeKey, BlendShapeTrack};

    fn track(channel: u32, keys: Vec<(f32, [f32; 4])>) -> BlendShapeTrack {
        BlendShapeTrack {
            channel,
            keys: keys
                .into_iter()
                .map(|(time, coeff)| BlendShapeKey { time, coeff })
                .collect(),
        }
    }

    /// A smoothstep 0 -> 100 over the first second, then flat: the shape a
    /// baked streamed curve carries.
    fn smile() -> BlendShapeTrack {
        track(
            1,
            vec![
                (0.0, [-200.0, 300.0, 0.0, 0.0]),
                (1.0, [0.0, 0.0, 0.0, 100.0]),
            ],
        )
    }

    #[test]
    fn blend_shape_weight_follows_the_curve_over_time() {
        let track = smile();
        assert_eq!(sample_blend_shape_track(&track, -1.0), 0.0);
        assert_eq!(sample_blend_shape_track(&track, 0.0), 0.0);
        assert!((sample_blend_shape_track(&track, 0.5) - 50.0).abs() < 1e-4);
        assert_eq!(sample_blend_shape_track(&track, 1.0), 100.0);
        assert_eq!(sample_blend_shape_track(&track, 2.0), 100.0);
    }

    #[test]
    fn stepped_keys_hold_until_the_next_key() {
        let track = track(
            0,
            vec![(0.0, [0.0, 0.0, 0.0, 0.0]), (0.5, [0.0, 0.0, 0.0, 100.0])],
        );
        assert_eq!(sample_blend_shape_track(&track, 0.49), 0.0);
        assert_eq!(sample_blend_shape_track(&track, 0.5), 100.0);
    }

    #[test]
    fn sampling_drives_only_the_channels_the_clip_owns() {
        let animation = Animation {
            name: "smile".to_owned(),
            length: 1.0,
            tracks: Vec::new(),
            blend_shape_tracks: vec![smile()],
        };
        // Channel 0 keeps its authored weight; channel 1 is driven.
        let mut weights = vec![25.0];
        assert!(sample_blend_shapes(&animation, 0.5, &mut weights));
        assert_eq!(weights.len(), 2);
        assert_eq!(weights[0], 25.0);
        assert!((weights[1] - 50.0).abs() < 1e-4);
        // The same time again changes nothing: no dirty morph.
        assert!(!sample_blend_shapes(&animation, 0.5, &mut weights));
        // A later time moves the weight again.
        assert!(sample_blend_shapes(&animation, 1.0, &mut weights));
        assert_eq!(weights[1], 100.0);
    }

    /// A linear curve `from -> to` over the first second, then flat.
    fn ramp(from: f32, to: f32) -> Vec<CurveKey> {
        vec![
            CurveKey {
                time: 0.0,
                coeff: [0.0, 0.0, to - from, from],
            },
            CurveKey {
                time: 1.0,
                coeff: [0.0, 0.0, 0.0, to],
            },
        ]
    }

    fn bone(translation: [f32; 3]) -> Bone {
        Bone {
            parent: u32::MAX,
            name: String::new(),
            path: String::new(),
            bind_local: Mat4::from_trs(translation, [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 2.0]).0,
        }
    }

    #[test]
    fn bone_pose_follows_its_curves_over_time() {
        // Bone 1 rotates from identity to 90 degrees around Y (quaternion
        // y/w ramps, normalized when sampled) and rises; bone 0 is not
        // driven and keeps its bind pose at every time.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let animation = Animation {
            name: "wave".to_owned(),
            length: 1.0,
            tracks: vec![BoneTrack {
                bone: 1,
                position: [Vec::new(), ramp(0.5, 1.5), Vec::new()],
                rotation: [Vec::new(), ramp(0.0, half), Vec::new(), ramp(1.0, half)],
                euler: Default::default(),
                scale: Default::default(),
            }],
            blend_shape_tracks: Vec::new(),
        };
        let bones = [bone([1.0, 0.0, 0.0]), bone([0.0, 0.5, 0.0])];

        let start = sample_bones(&animation, 0.0, &bones);
        assert_eq!(start[0].translation, [1.0, 0.0, 0.0]);
        assert_eq!(start[1].translation, [0.0, 0.5, 0.0]);
        assert!((start[1].rotation[3] - 1.0).abs() < 1e-6);

        let end = sample_bones(&animation, 1.0, &bones);
        assert_eq!(end[0].translation, [1.0, 0.0, 0.0]);
        assert_eq!(end[1].translation, [0.0, 1.5, 0.0]);
        assert!((end[1].rotation[1] - half).abs() < 1e-6);
        assert!((end[1].rotation[3] - half).abs() < 1e-6);
        // The axes the clip does not drive keep the bind pose: x/z
        // position and the whole scale.
        assert_eq!(end[1].scale, [2.0, 2.0, 2.0]);

        // Halfway the pose is between the two, and past the end it clamps.
        let mid = sample_bones(&animation, 0.5, &bones);
        assert!((mid[1].translation[1] - 1.0).abs() < 1e-6);
        assert!(mid[1].rotation[1] > 0.0 && mid[1].rotation[1] < half);
        let past = sample_bones(&animation, 5.0, &bones);
        assert_eq!(past[1].translation, end[1].translation);
    }

    #[test]
    fn euler_track_rotates_in_degrees() {
        let animation = Animation {
            tracks: vec![BoneTrack {
                bone: 0,
                euler: [Vec::new(), ramp(0.0, 90.0), Vec::new()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let poses = sample(&animation, 1.0);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!((poses[0].rotation[1] - half).abs() < 1e-6);
        assert!((poses[0].rotation[3] - half).abs() < 1e-6);
        // No tracks at all samples to nothing.
        assert!(sample(&Animation::default(), 0.0).is_empty());
    }
}
