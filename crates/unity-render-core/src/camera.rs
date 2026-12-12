//! The orbit camera, its view-projection matrix and the scene framing.
//!
//! [`Camera`] is an orbit camera around a target point, the way a model viewer works: the user
//! orbits around the avatar, zooms in and out, and the camera keeps the whole scene framed.
//! [`frame`] computes the target and distance that fit a scene's bounds, so a freshly loaded input
//! is always fully visible.

use crate::math::{length, sub, Mat4};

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
        }
    }
}

impl Camera {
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

/// Compute the camera target and distance that frame a scene's bounds.
///
/// `bounds` is the scene's axis-aligned bounding box as `min, max`. The returned camera keeps the
/// whole box in view from a comfortable three-quarter angle, with the near and far planes set to
/// bracket the box.
pub fn frame(bounds: ([f32; 3], [f32; 3])) -> Camera {
    let (min, max) = bounds;
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let extent = sub(max, min);
    let radius = (length(extent) * 0.5).max(1e-4);
    // Fit the bounding sphere in the smaller of the vertical and horizontal fields of view.
    let fov = std::f32::consts::FRAC_PI_4;
    let aspect = 16.0 / 9.0;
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
    }
}