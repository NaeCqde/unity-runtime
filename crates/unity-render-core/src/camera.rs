//! The orbit camera, its view-projection matrix and the scene framing.
//!
//! [`Camera`] is an orbit camera around a target point, the way a model viewer works: the user
//! orbits around the avatar, zooms in and out, and the camera keeps the whole scene framed.
//! [`frame`] computes the target and distance that fit a scene's bounds, so a freshly loaded input
//! is always fully visible.

use crate::math::{length, normalize, sub, Mat4};

/// Preset viewing angles around the camera's current target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPreset {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
    Isometric,
}

impl CameraPreset {
    /// Parse a preset name from CLI flags or user input.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "front" => Some(Self::Front),
            "back" | "rear" => Some(Self::Back),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "iso" | "isometric" => Some(Self::Isometric),
            _ => None,
        }
    }

    /// The `(yaw, pitch)` angles in radians for this preset.
    pub fn angles(self) -> (f32, f32) {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
        match self {
            Self::Front => (0.0, 0.05),
            Self::Back => (PI, 0.05),
            Self::Left => (-FRAC_PI_2, 0.05),
            Self::Right => (FRAC_PI_2, 0.05),
            Self::Top => (0.0, 1.48),
            Self::Bottom => (0.0, -1.48),
            Self::Isometric => (FRAC_PI_4, 0.55),
        }
    }
}

/// An orbit camera around a target point.
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    /// The point the camera orbits around.
    pub target: [f32; 3],
    /// The horizontal orbit angle, in radians.
    pub yaw: f32,
    /// The vertical orbit angle, in radians, clamped away from the poles.
    pub pitch: f32,
    /// The distance from the target.
    pub distance: f32,
    /// The vertical field of view, in radians.
    pub fov: f32,
    /// The near plane.
    pub near: f32,
    /// The far plane.
    pub far: f32,
    /// Multiplier for WASD / fly movement speed (default `1.0`).
    pub move_speed: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: [0.0, 1.0, 0.0],
            yaw: 0.0,
            pitch: 0.3,
            distance: 3.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.01,
            far: 100.0,
            move_speed: 1.0,
        }
    }
}

impl Camera {
    /// The camera's right axis, in world space: the direction the view's +X (screen right) runs.
    pub fn right(&self) -> [f32; 3] {
        [self.yaw.cos(), 0.0, -self.yaw.sin()]
    }

    /// The camera's up axis, in world space: the direction the view's +Y (screen up) runs.
    pub fn up(&self) -> [f32; 3] {
        let pitch = self.pitch.clamp(-1.5, 1.5);
        let (sp, cp) = (pitch.sin(), pitch.cos());
        [-sp * self.yaw.sin(), cp, -sp * self.yaw.cos()]
    }

    /// Move the camera's target, the way dragging the middle button pans a viewer.
    ///
    /// `dx` and `dy` are in pixels and `height` is the viewport height, so a drag of the whole
    /// viewport moves the view by its own height: the scene follows the mouse exactly.
    pub fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let world_per_pixel = 2.0 * self.distance * (self.fov * 0.5).tan() / height.max(1.0);
        let right = self.right();
        let up = self.up();
        for axis in 0..3 {
            // Dragging right moves the scene right, which moves the target left.
            self.target[axis] += (-right[axis] * dx + up[axis] * dy) * world_per_pixel;
        }
    }

    /// The direction the view looks along, in world space.
    pub fn forward(&self) -> [f32; 3] {
        let d = sub(self.target, self.eye());
        let len = length(d).max(1e-6);
        [d[0] / len, d[1] / len, d[2] / len]
    }

    /// Fly the camera: move the target, and with it the eye, by a world-space delta.
    ///
    /// This is what WASD does: the view keeps its angle and moves through the scene, so a walk
    /// around a world is a sequence of these.
    pub fn translate(&mut self, delta: [f32; 3]) {
        for axis in 0..3 {
            self.target[axis] += delta[axis];
        }
    }

    /// Snap yaw and pitch to a preset viewpoint while preserving target and distance.
    pub fn apply_preset(&mut self, preset: CameraPreset) {
        let (yaw, pitch) = preset.angles();
        self.yaw = yaw;
        self.pitch = pitch;
    }

    /// Scale [`Self::move_speed`] by `factor`, clamped to a safe interactive range.
    pub fn adjust_speed(&mut self, factor: f32) {
        self.move_speed = (self.move_speed * factor).clamp(0.05, 20.0);
    }

    /// One frame of WASD movement: `forward`/`right` in view space, `rise` in world up.
    ///
    /// The speed scales with the orbit distance and [`Self::move_speed`], so a step covers the
    /// same fraction of the view near the model and far from it, and `seconds` makes it frame-rate
    /// independent. `boost` is the shift key: four times the speed.
    pub fn fly(&mut self, forward: f32, right: f32, rise: f32, seconds: f32, boost: bool) {
        let mult = if boost { 4.0 } else { 1.0 };
        self.fly_scaled(forward, right, rise, seconds, mult);
    }

    /// One frame of WASD movement with an explicit speed multiplier (e.g. `4.0` for Shift boost,
    /// `0.25` for Ctrl slow precision).
    pub fn fly_scaled(
        &mut self,
        forward: f32,
        right: f32,
        rise: f32,
        seconds: f32,
        multiplier: f32,
    ) {
        let rate = self.distance.max(0.2) * 1.5 * self.move_speed.max(0.05) * multiplier;
        let step = rate * seconds;
        let f = self.forward();
        let r = self.right();
        self.translate([
            (f[0] * forward + r[0] * right) * step,
            (f[1] * forward + rise) * step,
            (f[2] * forward + r[2] * right) * step,
        ]);
    }

    /// World-space picking ray `(origin, direction)` through normalized device coordinates
    /// `ndc_x, ndc_y` in `[-1, 1]` (`-1` left/bottom, `+1` right/top).
    pub fn ray_from_screen(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        let inv_vp = Mat4(self.view_projection(aspect)).inverse();
        let unproject = |z: f32| {
            let m = &inv_vp.0;
            let x = m[0] * ndc_x + m[4] * ndc_y + m[8] * z + m[12];
            let y = m[1] * ndc_x + m[5] * ndc_y + m[9] * z + m[13];
            let pz = m[2] * ndc_x + m[6] * ndc_y + m[10] * z + m[14];
            let w = (m[3] * ndc_x + m[7] * ndc_y + m[11] * z + m[15]).max(1e-8);
            [x / w, y / w, pz / w]
        };
        let near = unproject(0.0);
        let far = unproject(1.0);
        (near, normalize(sub(far, near)))
    }

    /// The camera's eye position, derived from the target, the angles and the distance.
    ///
    /// The pitch is clamped away from the poles so the view never flips over the top.
    pub fn eye(&self) -> [f32; 3] {
        let pitch = self.pitch.clamp(-1.5, 1.5);
        let cp = pitch.cos();
        let offset = [
            self.distance * cp * self.yaw.sin(),
            self.distance * pitch.sin(),
            self.distance * cp * self.yaw.cos(),
        ];
        [
            self.target[0] + offset[0],
            self.target[1] + offset[1],
            self.target[2] + offset[2],
        ]
    }

    /// The view-projection matrix, column-major 4x4, ready for the shader.
    pub fn view_projection(&self, aspect: f32) -> [f32; 16] {
        let eye = self.eye();
        let view = Mat4::look_at(eye, self.target, [0.0, 1.0, 0.0]);
        let proj = Mat4::perspective(self.fov, aspect.max(1e-6), self.near, self.far);
        proj.mul(&view).0
    }
}

/// One eye's view: what a single image needs, and all a VR (or stereo) path asks the renderer for.
///
/// The renderer draws a list of views, so a mono frame is one view, a stereo frame two (a left and
/// a right eye with their own eye position and frustum), and the headset compositor decides the
/// image size. That is the whole shape of the stereo path; nothing in the renderer assumes one eye.
#[derive(Debug, Clone, Copy)]
pub struct View {
    /// The eye position, in world space: the shader's specular term and its fallback need it.
    pub eye: [f32; 3],
    /// The view-projection matrix for this eye, column-major.
    pub view_projection: [f32; 16],
}

impl View {
    /// The mono view of an orbit camera at the given aspect ratio.
    pub fn mono(camera: &Camera, aspect: f32) -> Self {
        Self {
            eye: camera.eye(),
            view_projection: camera.view_projection(aspect),
        }
    }

    /// One eye of a stereo pair, from an orbit camera.
    ///
    /// `separation` is the interpupillary distance and `side` is `-1.0` for the left eye, `1.0` for
    /// the right. The eyes move sideways in camera space and look straight ahead, which is what a
    /// simple stereo view needs; a headset also supplies its own projection per eye, and then a
    /// caller builds the [`View`] directly from the runtime's matrices.
    pub fn eye_of(camera: &Camera, aspect: f32, separation: f32, side: f32) -> Self {
        let eye = camera.eye();
        let forward = crate::math::normalize(crate::math::sub(camera.target, eye));
        let right = crate::math::normalize(crate::math::cross(forward, [0.0, 1.0, 0.0]));
        let offset = separation * 0.5 * side;
        let eye = [
            eye[0] + right[0] * offset,
            eye[1] + right[1] * offset,
            eye[2] + right[2] * offset,
        ];
        let view = Mat4::look_at(eye, camera.target, [0.0, 1.0, 0.0]);
        let proj = Mat4::perspective(camera.fov, aspect.max(1e-6), camera.near, camera.far);
        Self {
            eye,
            view_projection: proj.mul(&view).0,
        }
    }
}

/// Compute the camera target and distance that frame a scene's bounds.
///
/// `bounds` is the scene's axis-aligned bounding box as `min, max`. The returned camera keeps the
/// whole box in view from a comfortable three-quarter angle, with the near and far planes set to
/// bracket the box.
/// Frame a scene's trimmed bounds, the way a viewer should open on a model.
///
/// The distance is fitted for a 16:9 view; use [`frame_scene_at`] with the real aspect ratio when
/// the output is not 16:9, or the model is cropped on the narrower axis.
pub fn frame_scene(scene: &crate::model::RenderScene) -> Camera {
    frame_scene_at(scene, 0.0, 16.0 / 9.0)
}

/// Frame the geometry as it is actually drawn at `time`.
///
/// A skinned mesh is stored in its bind pose, which is not where it appears once the clip is
/// applied: an idle pose can stand a model well off the centre of its bind-pose bounds, so framing
/// from the bind pose leaves the model off-centre in the view. This skins the vertices on the CPU at
/// `time` (the same palette the renderer builds) and frames those positions.
pub fn frame_scene_at(scene: &crate::model::RenderScene, time: f32, aspect: f32) -> Camera {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    for mesh in &scene.meshes {
        let skinned = (mesh.skin.is_some() && !mesh.bones.is_empty()).then(|| {
            let poses = mesh.animations.first().map_or_else(
                || {
                    mesh.bones
                        .iter()
                        .map(|b| crate::anim::BonePose::from_matrix(&crate::Mat4(b.bind_local)))
                        .collect::<Vec<_>>()
                },
                |clip| crate::anim::sample_bones(clip, time, &mesh.bones),
            );
            let palette = crate::skin::palette(mesh, &poses);
            crate::skin::skin_cpu(mesh, &palette)
        });
        let placed = |p: [f32; 3]| mesh.transform.transform_point(p);
        match skinned {
            Some(vertices) => positions.extend(vertices.into_iter().map(placed)),
            None => positions.extend(
                mesh.vertex_data
                    .as_chunks::<11>()
                    .0
                    .iter()
                    .map(|chunk| placed([chunk[0], chunk[1], chunk[2]])),
            ),
        }
    }
    frame(crate::model::trimmed_bounds(positions.into_iter()), aspect)
}

pub fn frame(bounds: ([f32; 3], [f32; 3]), aspect: f32) -> Camera {
    let (min, max) = bounds;
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let extent = sub(max, min);
    // Fit the widest of the three axes, not the box diagonal: a model with long arms or a weapon
    // leaves a lot of empty view when the diagonal is used, and the depth of a character is the axis
    // the camera looks along, so it costs nothing.
    let widest = extent[0].max(extent[1]).max(extent[2]);
    let radius = (widest * 0.5).max(length(extent) * 0.25).max(1e-4);
    // Fit the bounding sphere in the smaller of the vertical and horizontal fields of view. The
    // horizontal field narrows with the aspect ratio, so a portrait or square view needs a larger
    // distance than a wide one: fitting for a fixed 16:9 would crop the model on the narrow axis.
    let fov = std::f32::consts::FRAC_PI_4;
    let aspect = aspect.max(1e-6);
    let fov_h = 2.0 * ((fov * 0.5).tan() * aspect).atan();
    let fov_eff = fov.min(fov_h);
    let distance = (radius / (fov_eff * 0.5).sin()) * 1.15;
    Camera {
        target: center,
        yaw: std::f32::consts::FRAC_PI_4,
        pitch: 0.35,
        distance,
        fov,
        near: (distance - radius).max(0.01),
        far: distance + radius * 4.0 + 10.0,
        move_speed: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_speed_adjustment_work() {
        let mut cam = Camera::default();
        cam.apply_preset(CameraPreset::Top);
        assert!(cam.pitch > 1.4);
        assert_eq!(
            CameraPreset::from_name("iso"),
            Some(CameraPreset::Isometric)
        );
        assert_eq!(CameraPreset::from_name("unknown"), None);

        cam.adjust_speed(2.0);
        assert!((cam.move_speed - 2.0).abs() < 1e-6);
        cam.adjust_speed(100.0);
        assert!((cam.move_speed - 20.0).abs() < 1e-6);
        cam.adjust_speed(0.0001);
        assert!((cam.move_speed - 0.05).abs() < 1e-6);
    }

    #[test]
    fn center_screen_ray_points_along_camera_forward() {
        let cam = Camera::default();
        let (_orig, dir) = cam.ray_from_screen(0.0, 0.0, 16.0 / 9.0);
        let fwd = cam.forward();
        let alignment = crate::math::dot(dir, fwd);
        assert!(alignment > 0.999, "alignment={alignment}");
    }
}
