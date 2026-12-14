//! Minimal single-precision linear algebra: vectors, quaternions and 4x4 matrices.
//!
//! Conventions follow Unity: matrices are **column-major** (`m[col * 4 + row]`), points are
//! column vectors (`p' = M * p`), and `Mat4::from_trs` composes `T * R * S`.
//! No coordinate-system conversion is applied: values stay in Unity's left-handed space.

use serde_json::{json, Value};

/// A 2-component vector (UV scale/offset, ...).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
}

/// A 3-component vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3 {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
    /// Z component.
    pub z: f32,
}

/// A 4-component vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec4 {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
    /// Z component.
    pub z: f32,
    /// W component.
    pub w: f32,
}

/// A rotation quaternion (`x, y, z, w`, Unity order).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
    /// Z component.
    pub z: f32,
    /// W (scalar) component.
    pub w: f32,
}

/// A 4x4 matrix stored column-major.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    /// The 16 elements, `m[col * 4 + row]`.
    pub m: [f32; 16],
}

impl Vec2 {
    /// Build a vector.
    pub const fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }
}

impl Vec3 {
    /// The zero vector.
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    /// The all-ones vector.
    pub const ONE: Vec3 = Vec3::new(1.0, 1.0, 1.0);

    /// Build a vector.
    pub const fn new(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3 { x, y, z }
    }

    /// `true` when every component is finite.
    pub fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// The components as an array.
    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    /// Largest absolute component difference to `o`.
    pub fn max_diff(&self, o: &Vec3) -> f32 {
        (self.x - o.x)
            .abs()
            .max((self.y - o.y).abs())
            .max((self.z - o.z).abs())
    }
}

impl Vec4 {
    /// The zero vector.
    pub const ZERO: Vec4 = Vec4::new(0.0, 0.0, 0.0, 0.0);

    /// Build a vector.
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
        Vec4 { x, y, z, w }
    }

    /// The components as an array.
    pub fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }
}

impl Quat {
    /// The identity rotation.
    pub const IDENTITY: Quat = Quat::new(0.0, 0.0, 0.0, 1.0);

    /// Build a quaternion from its components.
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Quat {
        Quat { x, y, z, w }
    }

    /// Squared length.
    pub fn length_sq(&self) -> f32 {
        self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w
    }

    /// The unit quaternion in the same direction (identity for a zero quaternion).
    pub fn normalize(&self) -> Quat {
        let n = self.length_sq().sqrt();
        if n <= f32::EPSILON {
            return Quat::IDENTITY;
        }
        Quat::new(self.x / n, self.y / n, self.z / n, self.w / n)
    }

    /// The multiplicative inverse (`conjugate / |q|²`; identity for a zero quaternion).
    pub fn inverse(&self) -> Quat {
        let n = self.length_sq();
        if n <= f32::EPSILON {
            return Quat::IDENTITY;
        }
        Quat::new(-self.x / n, -self.y / n, -self.z / n, self.w / n)
    }

    /// Hamilton product `self * o` (apply `o` first, then `self`).
    pub fn mul(&self, o: &Quat) -> Quat {
        Quat::new(
            self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
            self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
        )
    }

    /// Rotate a vector.
    pub fn rotate(&self, v: Vec3) -> Vec3 {
        Mat4::from_quat(self).transform_vector(v)
    }
}

impl Mat4 {
    /// The identity matrix.
    pub const IDENTITY: Mat4 = Mat4 {
        m: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    };

    /// Element at `row`, `col`.
    pub fn at(&self, row: usize, col: usize) -> f32 {
        self.m[col * 4 + row]
    }

    /// Set the element at `row`, `col`.
    pub fn set(&mut self, row: usize, col: usize, v: f32) {
        self.m[col * 4 + row] = v;
    }

    /// The rotation matrix of a (normalised) quaternion.
    pub fn from_quat(q: &Quat) -> Mat4 {
        let q = q.normalize();
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);
        let mut r = Mat4::IDENTITY;
        r.set(0, 0, 1.0 - 2.0 * (y * y + z * z));
        r.set(0, 1, 2.0 * (x * y - z * w));
        r.set(0, 2, 2.0 * (x * z + y * w));
        r.set(1, 0, 2.0 * (x * y + z * w));
        r.set(1, 1, 1.0 - 2.0 * (x * x + z * z));
        r.set(1, 2, 2.0 * (y * z - x * w));
        r.set(2, 0, 2.0 * (x * z - y * w));
        r.set(2, 1, 2.0 * (y * z + x * w));
        r.set(2, 2, 1.0 - 2.0 * (x * x + y * y));
        r
    }

    /// Compose translation, rotation and scale as `T * R * S`.
    pub fn from_trs(t: Vec3, r: Quat, s: Vec3) -> Mat4 {
        let mut m = Mat4::from_quat(&r);
        for row in 0..3 {
            m.set(row, 0, m.at(row, 0) * s.x);
            m.set(row, 1, m.at(row, 1) * s.y);
            m.set(row, 2, m.at(row, 2) * s.z);
        }
        m.set(0, 3, t.x);
        m.set(1, 3, t.y);
        m.set(2, 3, t.z);
        m
    }

    /// Matrix product `self * o` (apply `o` first).
    pub fn mul(&self, o: &Mat4) -> Mat4 {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut acc = 0.0;
                for k in 0..4 {
                    acc += self.at(row, k) * o.at(k, col);
                }
                out[col * 4 + row] = acc;
            }
        }
        Mat4 { m: out }
    }

    /// Transform a point (translation applies).
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        Vec3::new(
            self.at(0, 0) * p.x + self.at(0, 1) * p.y + self.at(0, 2) * p.z + self.at(0, 3),
            self.at(1, 0) * p.x + self.at(1, 1) * p.y + self.at(1, 2) * p.z + self.at(1, 3),
            self.at(2, 0) * p.x + self.at(2, 1) * p.y + self.at(2, 2) * p.z + self.at(2, 3),
        )
    }

    /// Transform a direction (translation ignored).
    pub fn transform_vector(&self, v: Vec3) -> Vec3 {
        Vec3::new(
            self.at(0, 0) * v.x + self.at(0, 1) * v.y + self.at(0, 2) * v.z,
            self.at(1, 0) * v.x + self.at(1, 1) * v.y + self.at(1, 2) * v.z,
            self.at(2, 0) * v.x + self.at(2, 1) * v.y + self.at(2, 2) * v.z,
        )
    }

    /// The translation column.
    pub fn translation(&self) -> Vec3 {
        Vec3::new(self.at(0, 3), self.at(1, 3), self.at(2, 3))
    }

    /// The general inverse (cofactor expansion), or `None` for a singular matrix.
    /// Used for world → local conversion.
    pub fn inverse(&self) -> Option<Mat4> {
        let m = &self.m;
        let mut inv = [0.0f64; 16];
        let f = |i: usize| f64::from(m[i]);
        inv[0] = f(5) * f(10) * f(15) - f(5) * f(11) * f(14) - f(9) * f(6) * f(15)
            + f(9) * f(7) * f(14)
            + f(13) * f(6) * f(11)
            - f(13) * f(7) * f(10);
        inv[4] = -f(4) * f(10) * f(15) + f(4) * f(11) * f(14) + f(8) * f(6) * f(15)
            - f(8) * f(7) * f(14)
            - f(12) * f(6) * f(11)
            + f(12) * f(7) * f(10);
        inv[8] = f(4) * f(9) * f(15) - f(4) * f(11) * f(13) - f(8) * f(5) * f(15)
            + f(8) * f(7) * f(13)
            + f(12) * f(5) * f(11)
            - f(12) * f(7) * f(9);
        inv[12] = -f(4) * f(9) * f(14) + f(4) * f(10) * f(13) + f(8) * f(5) * f(14)
            - f(8) * f(6) * f(13)
            - f(12) * f(5) * f(10)
            + f(12) * f(6) * f(9);
        inv[1] = -f(1) * f(10) * f(15) + f(1) * f(11) * f(14) + f(9) * f(2) * f(15)
            - f(9) * f(3) * f(14)
            - f(13) * f(2) * f(11)
            + f(13) * f(3) * f(10);
        inv[5] = f(0) * f(10) * f(15) - f(0) * f(11) * f(14) - f(8) * f(2) * f(15)
            + f(8) * f(3) * f(14)
            + f(12) * f(2) * f(11)
            - f(12) * f(3) * f(10);
        inv[9] = -f(0) * f(9) * f(15) + f(0) * f(11) * f(13) + f(8) * f(1) * f(15)
            - f(8) * f(3) * f(13)
            - f(12) * f(1) * f(11)
            + f(12) * f(3) * f(9);
        inv[13] = f(0) * f(9) * f(14) - f(0) * f(10) * f(13) - f(8) * f(1) * f(14)
            + f(8) * f(2) * f(13)
            + f(12) * f(1) * f(10)
            - f(12) * f(2) * f(9);
        inv[2] = f(1) * f(6) * f(15) - f(1) * f(7) * f(14) - f(5) * f(2) * f(15)
            + f(5) * f(3) * f(14)
            + f(13) * f(2) * f(7)
            - f(13) * f(3) * f(6);
        inv[6] = -f(0) * f(6) * f(15) + f(0) * f(7) * f(14) + f(4) * f(2) * f(15)
            - f(4) * f(3) * f(14)
            - f(12) * f(2) * f(7)
            + f(12) * f(3) * f(6);
        inv[10] = f(0) * f(5) * f(15) - f(0) * f(7) * f(13) - f(4) * f(1) * f(15)
            + f(4) * f(3) * f(13)
            + f(12) * f(1) * f(7)
            - f(12) * f(3) * f(5);
        inv[14] = -f(0) * f(5) * f(14) + f(0) * f(6) * f(13) + f(4) * f(1) * f(14)
            - f(4) * f(2) * f(13)
            - f(12) * f(1) * f(6)
            + f(12) * f(2) * f(5);
        inv[3] = -f(1) * f(6) * f(11) + f(1) * f(7) * f(10) + f(5) * f(2) * f(11)
            - f(5) * f(3) * f(10)
            - f(9) * f(2) * f(7)
            + f(9) * f(3) * f(6);
        inv[7] = f(0) * f(6) * f(11) - f(0) * f(7) * f(10) - f(4) * f(2) * f(11)
            + f(4) * f(3) * f(10)
            + f(8) * f(2) * f(7)
            - f(8) * f(3) * f(6);
        inv[11] = -f(0) * f(5) * f(11) + f(0) * f(7) * f(9) + f(4) * f(1) * f(11)
            - f(4) * f(3) * f(9)
            - f(8) * f(1) * f(7)
            + f(8) * f(3) * f(5);
        inv[15] = f(0) * f(5) * f(10) - f(0) * f(6) * f(9) - f(4) * f(1) * f(10)
            + f(4) * f(2) * f(9)
            + f(8) * f(1) * f(6)
            - f(8) * f(2) * f(5);
        let det = f(0) * inv[0] + f(1) * inv[4] + f(2) * inv[8] + f(3) * inv[12];
        if det.abs() < 1e-30 || !det.is_finite() {
            return None;
        }
        let mut out = [0.0f32; 16];
        for (o, i) in out.iter_mut().zip(inv.iter()) {
            *o = (i / det) as f32;
        }
        Some(Mat4 { m: out })
    }

    /// Largest absolute element difference to `o`.
    pub fn max_diff(&self, o: &Mat4) -> f32 {
        self.m
            .iter()
            .zip(o.m.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    }

    /// Column-major JSON array of the 16 elements.
    pub fn to_json(&self) -> Value {
        json!(self.m)
    }
}

#[cfg(test)]
mod tests {
    use super::{Mat4, Quat, Vec3};

    #[test]
    fn trs_and_inverse_round_trip() {
        let q = Quat::new(0.2, -0.4, 0.1, 0.9).normalize();
        let m = Mat4::from_trs(Vec3::new(1.0, 2.0, 3.0), q, Vec3::new(2.0, 0.5, 1.5));
        let inv = m.inverse().unwrap();
        let id = m.mul(&inv);
        assert!(id.max_diff(&Mat4::IDENTITY) < 1e-5);
        let p = Vec3::new(0.3, -1.0, 4.0);
        let back = inv.transform_point(m.transform_point(p));
        assert!(back.max_diff(&p) < 1e-5);
    }

    #[test]
    fn quaternion_rotates_and_inverts() {
        // 90 degrees about Z maps X to Y.
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let q = Quat::new(0.0, 0.0, s, s);
        let v = q.rotate(Vec3::new(1.0, 0.0, 0.0));
        assert!(v.max_diff(&Vec3::new(0.0, 1.0, 0.0)) < 1e-6);
        let id = q.mul(&q.inverse());
        assert!((id.w - 1.0).abs() < 1e-6 && id.x.abs() < 1e-6);
    }

    #[test]
    fn composition_applies_right_operand_first() {
        let a = Mat4::from_trs(Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY, Vec3::ONE);
        let b = Mat4::from_trs(Vec3::ZERO, Quat::IDENTITY, Vec3::new(2.0, 2.0, 2.0));
        let p = a.mul(&b).transform_point(Vec3::new(1.0, 0.0, 0.0));
        assert!((p.x - 3.0).abs() < 1e-6);
    }

    #[test]
    fn vec4_basics() {
        assert_eq!(super::Vec4::ZERO.to_array(), [0.0, 0.0, 0.0, 0.0]);
        let v = super::Vec4::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!(v.to_array(), [1.0, 2.0, 3.0, 4.0]);
    }
}
