//! Small column-major 4x4 matrix helpers shared by the camera, the skinning and the loaders.
//!
//! Matrices are stored column-major as `[f32; 16]` with `m[col * 4 + row]`, matching Unity's
//! `Matrix4x4` and the WGSL `mat4x4<f32>` layout the shader uses. Vectors are column vectors, so
//! `mul(a, b)` is the matrix product `a * b` and `transform_point` applies the full transform.

/// A column-major 4x4 matrix, stored as `m[col * 4 + row]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    /// The identity matrix.
    pub fn identity() -> Self {
        Self([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ])
    }

    /// The element at column `c`, row `r`.
    #[inline]
    pub fn get(&self, c: usize, r: usize) -> f32 {
        self.0[c * 4 + r]
    }

    /// The matrix product `self * rhs` (apply `rhs` first, then `self`).
    pub fn mul(&self, rhs: &Mat4) -> Mat4 {
        let mut out = [0.0f32; 16];
        for c in 0..4 {
            for r in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.0[k * 4 + r] * rhs.0[c * 4 + k];
                }
                out[c * 4 + r] = sum;
            }
        }
        Mat4(out)
    }

    /// Transform a point by the full matrix (translation applied), returning the 3D result.
    pub fn transform_point(&self, p: [f32; 3]) -> [f32; 3] {
        let x = self.0[0] * p[0] + self.0[4] * p[1] + self.0[8] * p[2] + self.0[12];
        let y = self.0[1] * p[0] + self.0[5] * p[1] + self.0[9] * p[2] + self.0[13];
        let z = self.0[2] * p[0] + self.0[6] * p[1] + self.0[10] * p[2] + self.0[14];
        [x, y, z]
    }

    /// Transform a direction vector, ignoring translation.
    pub fn transform_vec3(&self, v: [f32; 3]) -> [f32; 3] {
        let x = self.0[0] * v[0] + self.0[4] * v[1] + self.0[8] * v[2];
        let y = self.0[1] * v[0] + self.0[5] * v[1] + self.0[9] * v[2];
        let z = self.0[2] * v[0] + self.0[6] * v[1] + self.0[10] * v[2];
        [x, y, z]
    }

    /// Build a transform from translation, rotation (quaternion `x, y, z, w`) and scale, as
    /// `T * R * S`.
    pub fn from_trs(t: [f32; 3], r: [f32; 4], s: [f32; 3]) -> Self {
        let (qx, qy, qz, qw) = (r[0], r[1], r[2], r[3]);
        // Rotation matrix from a quaternion (column-major).
        let rot = Mat4([
            1.0 - 2.0 * (qy * qy + qz * qz),
            2.0 * (qx * qy + qz * qw),
            2.0 * (qx * qz - qy * qw),
            0.0,
            2.0 * (qx * qy - qz * qw),
            1.0 - 2.0 * (qx * qx + qz * qz),
            2.0 * (qy * qz + qx * qw),
            0.0,
            2.0 * (qx * qz + qy * qw),
            2.0 * (qy * qz - qx * qw),
            1.0 - 2.0 * (qx * qx + qy * qy),
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
        ]);
        let scale = Mat4([
            s[0], 0.0, 0.0, 0.0, 0.0, s[1], 0.0, 0.0, 0.0, 0.0, s[2], 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
        let trans = Mat4([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, t[0], t[1], t[2], 1.0,
        ]);
        trans.mul(&rot.mul(&scale))
    }

    /// A right-handed perspective projection for a vertical field of view `fov_y` (radians),
    /// `aspect` = width/height, and the given near/far planes.
    ///
    /// Depth maps to `0..1`, the convention of every modern graphics API (and of the renderer);
    /// it is not the `-1..1` box of old OpenGL.
    pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = 1.0 / (fov_y * 0.5).tan();
        let mut m = [0.0f32; 16];
        m[0] = f / aspect;
        m[5] = f;
        m[10] = far / (near - far);
        m[11] = -1.0;
        m[14] = (far * near) / (near - far);
        Mat4(m)
    }

    /// A right-handed orthographic projection, with depth mapped to `0..1`.
    ///
    /// The shadow pass uses this: the sun has no perspective, so its depth map is an orthographic
    /// box around the whole scene.
    pub fn orthographic(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Self {
        let mut m = [0.0f32; 16];
        m[0] = 2.0 / (right - left);
        m[5] = 2.0 / (top - bottom);
        m[10] = 1.0 / (near - far);
        m[12] = -(right + left) / (right - left);
        m[13] = -(top + bottom) / (top - bottom);
        m[14] = near / (near - far);
        m[15] = 1.0;
        Mat4(m)
    }

    /// A right-handed view matrix looking from `eye` at `target` with the given `up` vector.
    pub fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Self {
        let z = sub(eye, target);
        let z = normalize(z);
        let x = normalize(cross(up, z));
        let y = cross(z, x);
        Mat4([
            x[0],
            y[0],
            z[0],
            0.0,
            x[1],
            y[1],
            z[1],
            0.0,
            x[2],
            y[2],
            z[2],
            0.0,
            -dot(x, eye),
            -dot(y, eye),
            -dot(z, eye),
            1.0,
        ])
    }

    /// The general 4x4 inverse, by the adjugate/cofactor method. Returns the identity for a
    /// singular matrix.
    pub fn inverse(&self) -> Mat4 {
        let m = &self.0;
        let mut inv = [0.0f32; 16];
        inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
            + m[9] * m[7] * m[14]
            + m[13] * m[6] * m[11]
            - m[13] * m[7] * m[10];
        inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
            - m[8] * m[7] * m[14]
            - m[12] * m[6] * m[11]
            + m[12] * m[7] * m[10];
        inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
            + m[8] * m[7] * m[13]
            + m[12] * m[5] * m[11]
            - m[12] * m[7] * m[9];
        inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
            - m[8] * m[6] * m[13]
            - m[12] * m[5] * m[10]
            + m[12] * m[6] * m[9];
        inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
            - m[9] * m[3] * m[14]
            - m[13] * m[2] * m[11]
            + m[13] * m[3] * m[10];
        inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
            + m[8] * m[3] * m[14]
            + m[12] * m[2] * m[11]
            - m[12] * m[3] * m[10];
        inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
            - m[8] * m[3] * m[13]
            - m[12] * m[1] * m[11]
            + m[12] * m[3] * m[9];
        inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
            + m[8] * m[2] * m[13]
            + m[12] * m[1] * m[10]
            - m[12] * m[2] * m[9];
        inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
            + m[5] * m[3] * m[14]
            + m[13] * m[2] * m[7]
            - m[13] * m[3] * m[6];
        inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
            - m[4] * m[3] * m[14]
            - m[12] * m[2] * m[7]
            + m[12] * m[3] * m[6];
        inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
            + m[4] * m[3] * m[13]
            + m[12] * m[1] * m[7]
            - m[12] * m[3] * m[5];
        inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
            - m[4] * m[2] * m[13]
            - m[12] * m[1] * m[6]
            + m[12] * m[2] * m[5];
        inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
            - m[5] * m[3] * m[10]
            - m[9] * m[2] * m[7]
            + m[9] * m[3] * m[6];
        inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
            + m[4] * m[3] * m[10]
            + m[8] * m[2] * m[7]
            - m[8] * m[3] * m[6];
        inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
            - m[4] * m[3] * m[9]
            - m[8] * m[1] * m[7]
            + m[8] * m[3] * m[5];
        inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
            + m[4] * m[2] * m[9]
            + m[8] * m[1] * m[6]
            - m[8] * m[2] * m[5];
        let det = m[0] * inv[0] + m[1] * inv[4] + m[2] * inv[8] + m[3] * inv[12];
        if det.abs() < 1e-20 {
            return Mat4::identity();
        }
        let inv_det = 1.0 / det;
        for v in inv.iter_mut() {
            *v *= inv_det;
        }
        Mat4(inv)
    }
}

/// The dot product of two 3-vectors.
#[inline]
pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The cross product of two 3-vectors.
#[inline]
pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The difference of two 3-vectors.
#[inline]
pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The sum of two 3-vectors.
#[inline]
pub fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// The length of a 3-vector.
#[inline]
pub fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

/// Normalise a 3-vector, returning the zero vector for a zero-length input.
#[inline]
pub fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = length(v);
    if l < 1e-12 {
        [0.0; 3]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

/// Spherical linear interpolation between two unit quaternions `a` and `b` (`x, y, z, w`).
pub fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut b = b;
    if dot < 0.0 {
        dot = -dot;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    if dot > 0.9995 {
        // Very close: linear interpolate and renormalise.
        let mut out = [0.0f32; 4];
        for i in 0..4 {
            out[i] = a[i] + t * (b[i] - a[i]);
        }
        return normalize_quat(out);
    }
    let theta0 = dot.acos();
    let theta = theta0 * t;
    let sin_theta0 = theta0.sin();
    let s0 = (theta0 - theta).sin() / sin_theta0;
    let s1 = theta.sin() / sin_theta0;
    [
        a[0] * s0 + b[0] * s1,
        a[1] * s0 + b[1] * s1,
        a[2] * s0 + b[2] * s1,
        a[3] * s0 + b[3] * s1,
    ]
}

/// Normalise a quaternion `x, y, z, w`.
pub fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    }
}

/// Linear interpolation between two 3-vectors.
#[inline]
pub fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + t * (b[0] - a[0]),
        a[1] + t * (b[1] - a[1]),
        a[2] + t * (b[2] - a[2]),
    ]
}

/// Decompose a column-major 4x4 matrix into translation, rotation (quaternion `x, y, z, w`) and
/// scale, undoing [`Mat4::from_trs`]. A negative determinant flips the X scale so the rotation
/// stays right-handed.
pub fn decompose_trs(m: &Mat4) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let t = [m.0[12], m.0[13], m.0[14]];
    let mut sx = length([m.0[0], m.0[1], m.0[2]]);
    let sy = length([m.0[4], m.0[5], m.0[6]]);
    let sz = length([m.0[8], m.0[9], m.0[10]]);
    // Determinant of the upper-left 3x3, to detect a mirrored transform.
    let det = m.0[0] * (m.0[5] * m.0[10] - m.0[6] * m.0[9])
        - m.0[4] * (m.0[1] * m.0[10] - m.0[2] * m.0[9])
        + m.0[8] * (m.0[1] * m.0[6] - m.0[2] * m.0[5]);
    if det < 0.0 {
        sx = -sx;
    }
    let safe = |v: f32| if v.abs() < 1e-12 { 1.0 } else { v };
    // Rotation matrix columns, scaled to unit length.
    let r = [
        [m.0[0] / safe(sx), m.0[4] / safe(sy), m.0[8] / safe(sz)],
        [m.0[1] / safe(sx), m.0[5] / safe(sy), m.0[9] / safe(sz)],
        [m.0[2] / safe(sx), m.0[6] / safe(sy), m.0[10] / safe(sz)],
    ];
    let q = quat_from_matrix(r);
    (t, q, [sx, sy, sz])
}

/// Extract a quaternion from a rotation matrix given as rows `r[row][col]`.
fn quat_from_matrix(r: [[f32; 3]; 3]) -> [f32; 4] {
    let trace = r[0][0] + r[1][1] + r[2][2];
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s,
            (r[1][0] - r[0][1]) / s,
            0.25 * s,
        ]
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (r[0][1] + r[1][0]) / s,
            (r[0][2] + r[2][0]) / s,
            (r[2][1] - r[1][2]) / s,
        ]
    } else if r[1][1] > r[2][2] {
        let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.0;
        [
            (r[0][1] + r[1][0]) / s,
            0.25 * s,
            (r[1][2] + r[2][1]) / s,
            (r[0][2] - r[2][0]) / s,
        ]
    } else {
        let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.0;
        [
            (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s,
            0.25 * s,
            (r[1][0] - r[0][1]) / s,
        ]
    }
}

/// Rotate `v` by the quaternion `q` (`x, y, z, w` order), e.g. a light's rotation applied
/// to Unity's +Z forward axis to get the direction it shines along.
pub fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let tx = 2.0 * (y * v[2] - z * v[1]);
    let ty = 2.0 * (z * v[0] - x * v[2]);
    let tz = 2.0 * (x * v[1] - y * v[0]);
    [
        v[0] + w * tx + y * tz - z * ty,
        v[1] + w * ty + z * tx - x * tz,
        v[2] + w * tz + x * ty - y * tx,
    ]
}

#[cfg(test)]
mod quat_tests {
    use super::quat_rotate;

    #[test]
    fn identity_keeps_the_vector_and_a_quarter_turn_about_x_points_down() {
        assert_eq!(
            quat_rotate([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0]),
            [0.0, 0.0, 1.0]
        );
        // +90 degrees about X maps Unity forward (+Z) to straight down (-Y): a sun at noon.
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let down = quat_rotate([s, 0.0, 0.0, s], [0.0, 0.0, 1.0]);
        assert!(down[0].abs() < 1e-6 && (down[1] + 1.0).abs() < 1e-6 && down[2].abs() < 1e-6);
    }
}
