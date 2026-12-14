//! Procedural Unity built-in primitive meshes (`Library/unity default resources`).
//!
//! Unity's built-in primitives (Cube, Sphere, Capsule, Cylinder, Plane, Quad) are not stored inside
//! user bundles: renderers reference them by external path `Library/unity default resources` (or
//! `Resources/unity_builtin_extra`) and a fixed `pathID` that has been stable across Unity
//! versions. Generating the geometry here lets worlds and prefabs that use built-in primitives draw
//! completely without requiring an installed Unity Editor.

use crate::math::Mat4;
use crate::model::{RenderMesh, SubMesh};

/// The six Unity built-in primitive meshes from `Library/unity default resources`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Primitive {
    /// 1×1×1 unit cube centered at the origin (`pathID` 10202).
    Cube,
    /// Radius 0.5, height 2.0 cylinder along Y (`pathID` 10206).
    Cylinder,
    /// Radius 0.5 UV sphere centered at the origin (`pathID` 10207).
    Sphere,
    /// Radius 0.5, total height 2.0 capsule along Y (`pathID` 10208).
    Capsule,
    /// 10×10 XZ plane with 10×10 subdivisions, +Y normal (`pathID` 10209).
    Plane,
    /// 1×1 XY quad centered at the origin, +Z normal (`pathID` 10210).
    Quad,
}

impl Primitive {
    /// Unity's fixed `pathID` in `Library/unity default resources`.
    pub fn unity_path_id(self) -> i64 {
        match self {
            Self::Cube => 10202,
            Self::Cylinder => 10206,
            Self::Sphere => 10207,
            Self::Capsule => 10208,
            Self::Plane => 10209,
            Self::Quad => 10210,
        }
    }

    /// Map a Unity `pathID` from `unity default resources` to a built-in primitive.
    pub fn from_unity_path_id(path_id: i64) -> Option<Self> {
        match path_id {
            10202 => Some(Self::Cube),
            10206 => Some(Self::Cylinder),
            10207 => Some(Self::Sphere),
            10208 => Some(Self::Capsule),
            10209 => Some(Self::Plane),
            10210 => Some(Self::Quad),
            _ => None,
        }
    }

    /// Deterministic geometry key so every instance of the same primitive batches together.
    pub fn geometry_id(self) -> u64 {
        // High sentinel namespace that will not collide with hashed bundle meshes.
        0x554E_4954_5950_0000u64 | (self.unity_path_id() as u64 & 0xFFFF)
    }
}

/// Whether an external file path points to Unity's built-in default resources.
pub fn is_builtin_resources_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("unity default resources") || lower.contains("unity_builtin_extra")
}

/// Raw vertex and index buffers for a generated primitive.
#[derive(Debug, Clone)]
pub struct PrimitiveMesh {
    /// Interleaved 11-float vertex stream: `pos(3), normal(3), tangent(3), uv(2)`.
    pub vertex_data: Vec<f32>,
    /// Number of vertices.
    pub vertex_count: u32,
    /// Triangle list indices (CCW front-facing).
    pub indices: Vec<u32>,
}

/// Generate a standalone [`RenderMesh`] for `kind` using `material` index and `transform`.
pub fn make_mesh(kind: Primitive, material: usize, transform: Mat4) -> RenderMesh {
    let built = build(kind);
    let index_count = built.indices.len() as u32;
    RenderMesh {
        vertex_data: built.vertex_data,
        vertex_count: built.vertex_count,
        indices: built.indices,
        submeshes: vec![SubMesh {
            index_start: 0,
            index_count,
            material,
        }],
        transform,
        geometry_id: Some(kind.geometry_id()),
        ..Default::default()
    }
}

/// Generate the vertex and index streams for a built-in Unity primitive.
pub fn build(kind: Primitive) -> PrimitiveMesh {
    match kind {
        Primitive::Cube => build_cube(),
        Primitive::Cylinder => build_cylinder(),
        Primitive::Sphere => build_sphere(),
        Primitive::Capsule => build_capsule(),
        Primitive::Plane => build_plane(),
        Primitive::Quad => build_quad(),
    }
}

fn push_vertex(
    out: &mut Vec<f32>,
    pos: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 3],
    uv: [f32; 2],
) {
    out.extend_from_slice(&pos);
    out.extend_from_slice(&normal);
    out.extend_from_slice(&tangent);
    out.extend_from_slice(&uv);
}

fn push_quad_face(
    verts: &mut Vec<f32>,
    indices: &mut Vec<u32>,
    corners: [[f32; 3]; 4],
    normal: [f32; 3],
    tangent: [f32; 3],
) {
    let base = (verts.len() / 11) as u32;
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for i in 0..4 {
        push_vertex(verts, corners[i], normal, tangent, uvs[i]);
    }
    // CCW when corners are ordered bottom-left, bottom-right, top-right, top-left facing +normal.
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn build_cube() -> PrimitiveMesh {
    let mut verts = Vec::with_capacity(24 * 11);
    let mut indices = Vec::with_capacity(36);
    let h = 0.5;
    // +Z (front)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[-h, -h, h], [h, -h, h], [h, h, h], [-h, h, h]],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
    );
    // -Z (back)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[h, -h, -h], [-h, -h, -h], [-h, h, -h], [h, h, -h]],
        [0.0, 0.0, -1.0],
        [-1.0, 0.0, 0.0],
    );
    // +X (right)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[h, -h, h], [h, -h, -h], [h, h, -h], [h, h, h]],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
    );
    // -X (left)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[-h, -h, -h], [-h, -h, h], [-h, h, h], [-h, h, -h]],
        [-1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
    );
    // +Y (top)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[-h, h, h], [h, h, h], [h, h, -h], [-h, h, -h]],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
    );
    // -Y (bottom)
    push_quad_face(
        &mut verts,
        &mut indices,
        [[-h, -h, -h], [h, -h, -h], [h, -h, h], [-h, -h, h]],
        [0.0, -1.0, 0.0],
        [1.0, 0.0, 0.0],
    );
    PrimitiveMesh {
        vertex_count: (verts.len() / 11) as u32,
        vertex_data: verts,
        indices,
    }
}

fn build_quad() -> PrimitiveMesh {
    let mut verts = Vec::with_capacity(4 * 11);
    let mut indices = Vec::with_capacity(6);
    let h = 0.5;
    push_quad_face(
        &mut verts,
        &mut indices,
        [[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
    );
    PrimitiveMesh {
        vertex_count: 4,
        vertex_data: verts,
        indices,
    }
}

fn build_plane() -> PrimitiveMesh {
    // Unity's Plane is 10x10 units on XZ with 10x10 quads (11x11 vertices), +Y normal.
    const SUBDIVS: u32 = 10;
    const SIZE: f32 = 10.0;
    let half = SIZE * 0.5;
    let row = SUBDIVS + 1;
    let mut verts = Vec::with_capacity((row * row) as usize * 11);
    let mut indices = Vec::with_capacity((SUBDIVS * SUBDIVS * 6) as usize);

    for iz in 0..=SUBDIVS {
        let vz = iz as f32 / SUBDIVS as f32;
        let z = -half + vz * SIZE;
        for ix in 0..=SUBDIVS {
            let ux = ix as f32 / SUBDIVS as f32;
            let x = -half + ux * SIZE;
            push_vertex(
                &mut verts,
                [x, 0.0, z],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [ux, vz],
            );
        }
    }

    for iz in 0..SUBDIVS {
        for ix in 0..SUBDIVS {
            let i0 = iz * row + ix;
            let i1 = i0 + 1;
            let i2 = i0 + row;
            let i3 = i2 + 1;
            // Looking down from +Y: (x0,z0) -> (x0,z1) -> (x1,z1) is CCW for +Y normal.
            indices.extend_from_slice(&[i0, i2, i3, i0, i3, i1]);
        }
    }

    PrimitiveMesh {
        vertex_count: row * row,
        vertex_data: verts,
        indices,
    }
}

fn build_sphere() -> PrimitiveMesh {
    const SEGS_U: u32 = 24;
    const SEGS_V: u32 = 16;
    const RADIUS: f32 = 0.5;
    let mut verts = Vec::with_capacity(((SEGS_U + 1) * (SEGS_V + 1)) as usize * 11);
    let mut indices = Vec::with_capacity((SEGS_U * SEGS_V * 6) as usize);
    let ring = SEGS_U + 1;

    for iv in 0..=SEGS_V {
        let v = iv as f32 / SEGS_V as f32;
        // phi goes from 0 (+Y pole) to PI (-Y pole).
        let phi = v * std::f32::consts::PI;
        let (sp, cp) = phi.sin_cos();
        for iu in 0..=SEGS_U {
            let u = iu as f32 / SEGS_U as f32;
            let theta = u * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            let nx = sp * ct;
            let ny = cp;
            let nz = sp * st;
            let tangent = [-st, 0.0, ct];
            push_vertex(
                &mut verts,
                [nx * RADIUS, ny * RADIUS, nz * RADIUS],
                [nx, ny, nz],
                tangent,
                [u, 1.0 - v],
            );
        }
    }

    for iv in 0..SEGS_V {
        for iu in 0..SEGS_U {
            let a = iv * ring + iu;
            let b = a + 1;
            let c = a + ring;
            let d = c + 1;
            // For x = sin(phi)cos(theta), z = sin(phi)sin(theta), increasing theta goes clockwise
            // around +Y; therefore (a, b, d) and (a, d, c) have outward normals.
            if iv > 0 {
                indices.extend_from_slice(&[a, b, d]);
            }
            if iv + 1 < SEGS_V {
                indices.extend_from_slice(&[a, d, c]);
            }
        }
    }

    PrimitiveMesh {
        vertex_count: (verts.len() / 11) as u32,
        vertex_data: verts,
        indices,
    }
}

fn build_cylinder() -> PrimitiveMesh {
    const SEGS: u32 = 20;
    const RADIUS: f32 = 0.5;
    const HALF_H: f32 = 1.0; // Unity cylinder has total height 2.0.
    let mut verts = Vec::new();
    let mut indices = Vec::new();

    // Side wall: two rings (top y = +HALF_H, bottom y = -HALF_H).
    let side_base = 0u32;
    for row in 0..2 {
        let y = if row == 0 { HALF_H } else { -HALF_H };
        let v = if row == 0 { 1.0 } else { 0.0 };
        for i in 0..=SEGS {
            let u = i as f32 / SEGS as f32;
            let theta = u * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            push_vertex(
                &mut verts,
                [ct * RADIUS, y, st * RADIUS],
                [ct, 0.0, st],
                [-st, 0.0, ct],
                [u, v],
            );
        }
    }
    let ring = SEGS + 1;
    for i in 0..SEGS {
        let top0 = side_base + i;
        let top1 = top0 + 1;
        let bot0 = top0 + ring;
        let bot1 = bot0 + 1;
        indices.extend_from_slice(&[top0, top1, bot1, top0, bot1, bot0]);
    }

    // Top cap (+Y normal).
    let top_center = (verts.len() / 11) as u32;
    push_vertex(
        &mut verts,
        [0.0, HALF_H, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.5, 0.5],
    );
    let top_ring = (verts.len() / 11) as u32;
    for i in 0..=SEGS {
        let theta = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
        let (st, ct) = theta.sin_cos();
        push_vertex(
            &mut verts,
            [ct * RADIUS, HALF_H, st * RADIUS],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [ct * 0.5 + 0.5, st * 0.5 + 0.5],
        );
    }
    for i in 0..SEGS {
        // Increasing theta is CW from +Y, so reverse order for CCW outward (+Y) normal.
        indices.extend_from_slice(&[top_center, top_ring + i + 1, top_ring + i]);
    }

    // Bottom cap (-Y normal).
    let bot_center = (verts.len() / 11) as u32;
    push_vertex(
        &mut verts,
        [0.0, -HALF_H, 0.0],
        [0.0, -1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.5, 0.5],
    );
    let bot_ring = (verts.len() / 11) as u32;
    for i in 0..=SEGS {
        let theta = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
        let (st, ct) = theta.sin_cos();
        push_vertex(
            &mut verts,
            [ct * RADIUS, -HALF_H, st * RADIUS],
            [0.0, -1.0, 0.0],
            [1.0, 0.0, 0.0],
            [ct * 0.5 + 0.5, 0.5 - st * 0.5],
        );
    }
    for i in 0..SEGS {
        indices.extend_from_slice(&[bot_center, bot_ring + i, bot_ring + i + 1]);
    }

    PrimitiveMesh {
        vertex_count: (verts.len() / 11) as u32,
        vertex_data: verts,
        indices,
    }
}

fn build_capsule() -> PrimitiveMesh {
    // Unity Capsule: radius 0.5, total height 2.0 (cylinder body from -0.5 to +0.5 + two caps).
    const SEGS_U: u32 = 24;
    const HEMI_RINGS: u32 = 8;
    const RADIUS: f32 = 0.5;
    const HALF_CYL: f32 = 0.5;

    let mut ring_profile: Vec<(f32, f32, f32, f32)> = Vec::new(); // (y, r, ny, nr)
                                                                  // Top hemisphere: phi from 0 (+Y pole) to PI/2 (equator at +HALF_CYL).
    for i in 0..=HEMI_RINGS {
        let phi = (i as f32 / HEMI_RINGS as f32) * std::f32::consts::FRAC_PI_2;
        let (sp, cp) = phi.sin_cos();
        ring_profile.push((HALF_CYL + cp * RADIUS, sp * RADIUS, cp, sp));
    }
    // Bottom hemisphere: phi from PI/2 (equator at -HALF_CYL) to PI (-Y pole).
    for i in 0..=HEMI_RINGS {
        let phi = std::f32::consts::FRAC_PI_2
            + (i as f32 / HEMI_RINGS as f32) * std::f32::consts::FRAC_PI_2;
        let (sp, cp) = phi.sin_cos();
        ring_profile.push((-HALF_CYL + cp * RADIUS, sp * RADIUS, cp, sp));
    }

    let rows = ring_profile.len() as u32;
    let ring = SEGS_U + 1;
    let mut verts = Vec::with_capacity((rows * ring) as usize * 11);
    let mut indices = Vec::with_capacity(((rows - 1) * SEGS_U * 6) as usize);

    for (iv, &(y, r, ny, nr)) in ring_profile.iter().enumerate() {
        let v = 1.0 - (iv as f32 / (rows - 1) as f32);
        for iu in 0..=SEGS_U {
            let u = iu as f32 / SEGS_U as f32;
            let theta = u * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            push_vertex(
                &mut verts,
                [r * ct, y, r * st],
                [nr * ct, ny, nr * st],
                [-st, 0.0, ct],
                [u, v],
            );
        }
    }

    for iv in 0..(rows - 1) {
        for iu in 0..SEGS_U {
            let a = iv * ring + iu;
            let b = a + 1;
            let c = a + ring;
            let d = c + 1;
            if iv > 0 {
                indices.extend_from_slice(&[a, b, d]);
            }
            if iv + 2 < rows {
                indices.extend_from_slice(&[a, d, c]);
            }
        }
    }

    PrimitiveMesh {
        vertex_count: (verts.len() / 11) as u32,
        vertex_data: verts,
        indices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{cross, dot, sub};

    #[test]
    fn unity_path_ids_round_trip() {
        let all = [
            Primitive::Cube,
            Primitive::Cylinder,
            Primitive::Sphere,
            Primitive::Capsule,
            Primitive::Plane,
            Primitive::Quad,
        ];
        for p in all {
            assert_eq!(Primitive::from_unity_path_id(p.unity_path_id()), Some(p));
        }
        assert_eq!(Primitive::from_unity_path_id(99999), None);
        assert!(is_builtin_resources_path("Library/unity default resources"));
        assert!(is_builtin_resources_path("Resources/unity_builtin_extra"));
        assert!(!is_builtin_resources_path("sharedassets0.assets"));
    }

    #[test]
    fn every_primitive_has_outward_ccw_winding_and_valid_indices() {
        let all = [
            Primitive::Cube,
            Primitive::Cylinder,
            Primitive::Sphere,
            Primitive::Capsule,
            Primitive::Plane,
            Primitive::Quad,
        ];
        for kind in all {
            let mesh = build(kind);
            assert!(mesh.vertex_count > 0, "{kind:?} has no vertices");
            assert_eq!(mesh.vertex_data.len(), mesh.vertex_count as usize * 11);
            assert!(!mesh.indices.is_empty());
            assert_eq!(mesh.indices.len() % 3, 0);

            for tri in mesh.indices.as_chunks::<3>().0 {
                for &idx in tri {
                    assert!(
                        idx < mesh.vertex_count,
                        "{kind:?} index {idx} out of bounds"
                    );
                }
                let pos = |i: u32| {
                    let o = i as usize * 11;
                    [
                        mesh.vertex_data[o],
                        mesh.vertex_data[o + 1],
                        mesh.vertex_data[o + 2],
                    ]
                };
                let nrm = |i: u32| {
                    let o = i as usize * 11 + 3;
                    [
                        mesh.vertex_data[o],
                        mesh.vertex_data[o + 1],
                        mesh.vertex_data[o + 2],
                    ]
                };
                let p0 = pos(tri[0]);
                let p1 = pos(tri[1]);
                let p2 = pos(tri[2]);
                let face_n = cross(sub(p1, p0), sub(p2, p0));
                let avg_n = [
                    nrm(tri[0])[0] + nrm(tri[1])[0] + nrm(tri[2])[0],
                    nrm(tri[0])[1] + nrm(tri[1])[1] + nrm(tri[2])[1],
                    nrm(tri[0])[2] + nrm(tri[1])[2] + nrm(tri[2])[2],
                ];
                assert!(
                    dot(face_n, avg_n) > 0.0,
                    "{kind:?} has inverted triangle winding: face_n={face_n:?}, avg_n={avg_n:?}"
                );
            }
        }
    }
}
