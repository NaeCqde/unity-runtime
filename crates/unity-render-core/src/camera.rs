//! The orbit camera, its view-projection matrix and the scene framing.
//!
//! [`Camera`] is an orbit camera around a target point, the way a model viewer works: the user
//! orbits around the avatar, zooms in and out, and the camera keeps the whole scene framed.
//! [`frame`] computes the target and distance that fit a scene's bounds, so a freshly loaded input
//! is always fully visible.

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
    pub fn eye(&self) -> [f32; 3] {
        let _ = self;
        todo!("target + spherical(yaw, pitch, distance)")
    }

    /// The view-projection matrix, column-major 4x4, ready for the shader.
    pub fn view_projection(&self, aspect: f32) -> [f32; 16] {
        let _ = (self, aspect);
        todo!("projection × view")
    }
}

/// Compute the camera target and distance that frame a scene's bounds.
///
/// `bounds` is the scene's axis-aligned bounding box as `min, max`. The returned camera keeps the
/// whole box in view from a comfortable three-quarter angle.
pub fn frame(bounds: ([f32; 3], [f32; 3])) -> Camera {
    let _ = bounds;
    todo!("fit the bounds into the camera")
}