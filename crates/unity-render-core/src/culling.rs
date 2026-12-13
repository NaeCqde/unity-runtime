//! Frustum culling, bounding spheres and distance-based LOD selection/simplification.
//!
//! Everything here is pure math on CPU data so both the GPU renderer and headless tests use the
//! exact same visibility and LOD rules.

use std::collections::HashMap;

use crate::camera::View;
use crate::math::{length, sub, Mat4};

/// A world- or local-space bounding sphere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingSphere {
    /// Center of the sphere.
    pub center: [f32; 3],
    /// Non-negative radius.
    pub radius: f32,
}

impl Default for BoundingSphere {
    fn default() -> Self {
        Self {
            center: [0.0; 3],
            radius: 0.0,
        }
    }
}

impl BoundingSphere {
    /// Compute a tight bounding sphere from an interleaved 11-float vertex stream.
    pub fn from_vertices(vertex_data: &[f32]) -> Self {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        let mut any = false;
        for chunk in vertex_data.as_chunks::<11>().0 {
            for k in 0..3 {
                min[k] = min[k].min(chunk[k]);
                max[k] = max[k].max(chunk[k]);
            }
            any = true;
        }
        if !any {
            return Self::default();
        }
        let center = [
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ];
        let mut max_r2 = 0.0f32;
        for chunk in vertex_data.as_chunks::<11>().0 {
            let dx = chunk[0] - center[0];
            let dy = chunk[1] - center[1];
            let dz = chunk[2] - center[2];
            let r2 = dx * dx + dy * dy + dz * dz;
            if r2 > max_r2 {
                max_r2 = r2;
            }
        }
        Self {
            center,
            radius: max_r2.sqrt(),
        }
    }

    /// Transform a local bounding sphere into world space using `model`.
    ///
    /// Non-uniform scales conservatively take the largest column scale so the transformed sphere
    /// always encloses the transformed geometry.
    pub fn transformed(&self, model: &Mat4) -> Self {
        let center = model.transform_point(self.center);
        let sx = length([model.0[0], model.0[1], model.0[2]]);
        let sy = length([model.0[4], model.0[5], model.0[6]]);
        let sz = length([model.0[8], model.0[9], model.0[10]]);
        let scale = sx.max(sy).max(sz);
        Self {
            center,
            radius: self.radius * scale,
        }
    }

    /// Return a sphere scaled by `factor` around the same center (used to pad skinned bounds).
    pub fn expanded(&self, factor: f32) -> Self {
        Self {
            center: self.center,
            radius: self.radius * factor.max(1.0),
        }
    }
}

/// Six normalized inward-facing frustum planes (`a*x + b*y + c*z + d >= 0` is inside).
#[derive(Debug, Clone, Copy)]
pub struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    /// Extract the six frustum planes from a column-major view-projection matrix whose clip-space
    /// depth runs `0..=1` (wgpu / Vulkan / Metal / DX12 convention).
    pub fn from_view_projection(vp: &[f32; 16]) -> Self {
        let row = |r: usize| [vp[r], vp[4 + r], vp[8 + r], vp[12 + r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);

        let add4 = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub4 = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
        let normalize_plane = |p: [f32; 4]| {
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            if len > 1e-8 {
                [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        };

        Self {
            planes: [
                normalize_plane(add4(r3, r0)), // Left:   x + w >= 0
                normalize_plane(sub4(r3, r0)), // Right:  w - x >= 0
                normalize_plane(add4(r3, r1)), // Bottom: y + w >= 0
                normalize_plane(sub4(r3, r1)), // Top:    w - y >= 0
                normalize_plane(r2),           // Near:   z >= 0 (0..1 depth)
                normalize_plane(sub4(r3, r2)), // Far:    w - z >= 0
            ],
        }
    }

    /// Whether `sphere` intersects or lies inside the frustum.
    #[inline]
    pub fn intersects_sphere(&self, sphere: BoundingSphere) -> bool {
        let [cx, cy, cz] = sphere.center;
        let r = sphere.radius;
        for p in &self.planes {
            let dist = p[0] * cx + p[1] * cy + p[2] * cz + p[3];
            if dist < -r {
                return false;
            }
        }
        true
    }
}

/// Controls frustum culling and distance-based LOD selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodSettings {
    /// Master switch for frustum culling.
    pub frustum_culling: bool,
    /// Master switch for distance-based LOD switching and tiny-object culling.
    pub lod_enabled: bool,
    /// Minimum projected screen-height fraction below which an object is culled.
    pub min_screen_fraction: f32,
    /// Projected screen-height fraction below which LOD 1 is chosen (when available).
    pub lod1_screen_fraction: f32,
    /// Projected screen-height fraction below which LOD 2 is chosen (when available).
    pub lod2_screen_fraction: f32,
}

impl Default for LodSettings {
    fn default() -> Self {
        Self {
            frustum_culling: true,
            lod_enabled: true,
            min_screen_fraction: 0.002,
            lod1_screen_fraction: 0.14,
            lod2_screen_fraction: 0.045,
        }
    }
}

impl LodSettings {
    /// Disable both frustum culling and distance LOD (draw everything at LOD 0).
    pub fn disabled() -> Self {
        Self {
            frustum_culling: false,
            lod_enabled: false,
            ..Self::default()
        }
    }
}

/// Estimate the vertical projection scale `1 / tan(fov_y / 2)` from a view-projection matrix.
#[inline]
pub fn vertical_projection_scale(vp: &[f32; 16]) -> f32 {
    let row1 = [vp[1], vp[5], vp[9]];
    length(row1).max(1e-4)
}

/// Pick the LOD level (`0` = highest detail) for `sphere` seen from `view`, or `None` if it is
/// too small on screen to draw.
pub fn select_lod(
    sphere: BoundingSphere,
    view: &View,
    proj_y: f32,
    settings: &LodSettings,
    available_lods: usize,
) -> Option<usize> {
    if !settings.lod_enabled {
        return Some(0);
    }
    let dist = length(sub(sphere.center, view.eye));
    // Inside or right next to the object: always full detail.
    if dist <= sphere.radius * 1.5 || sphere.radius <= 0.0 {
        return Some(0);
    }
    // Projected height fraction ~= (2 * radius) / (2 * dist * tan(fov_y / 2)) = radius * proj_y / dist.
    let screen_fraction = (sphere.radius * proj_y) / dist.max(1e-4);
    if screen_fraction < settings.min_screen_fraction {
        return None;
    }
    if available_lods >= 3 && screen_fraction < settings.lod2_screen_fraction {
        Some(2)
    } else if available_lods >= 2 && screen_fraction < settings.lod1_screen_fraction {
        Some(1)
    } else {
        Some(0)
    }
}

/// Simplify a triangle index list by spatial vertex clustering onto a `grid_cells^3` grid.
///
/// The returned indices reference the original `vertex_data` unchanged (zero extra vertex memory),
/// keeping one representative vertex per occupied cell and dropping triangles that collapse to an
/// edge or point.
pub fn simplify_indices(vertex_data: &[f32], indices: &[u32], grid_cells: u32) -> Vec<u32> {
    if indices.len() < 9 || grid_cells < 2 {
        return indices.to_vec();
    }
    let vertex_count = (vertex_data.len() / 11) as u32;
    if vertex_count == 0 {
        return Vec::new();
    }

    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for &idx in indices {
        if idx >= vertex_count {
            continue;
        }
        let base = idx as usize * 11;
        for k in 0..3 {
            let v = vertex_data[base + k];
            min[k] = min[k].min(v);
            max[k] = max[k].max(v);
        }
    }
    let extent = [
        (max[0] - min[0]).max(1e-6),
        (max[1] - min[1]).max(1e-6),
        (max[2] - min[2]).max(1e-6),
    ];
    let scale = [
        (grid_cells - 1) as f32 / extent[0],
        (grid_cells - 1) as f32 / extent[1],
        (grid_cells - 1) as f32 / extent[2],
    ];

    // Map quantized cell coordinates -> first representative vertex index.
    let mut cell_rep: HashMap<(u32, u32, u32), u32> = HashMap::new();
    let mut remap: HashMap<u32, u32> = HashMap::new();

    for &idx in indices {
        if idx >= vertex_count || remap.contains_key(&idx) {
            continue;
        }
        let base = idx as usize * 11;
        let gx = ((vertex_data[base] - min[0]) * scale[0])
            .round()
            .clamp(0.0, (grid_cells - 1) as f32) as u32;
        let gy = ((vertex_data[base + 1] - min[1]) * scale[1])
            .round()
            .clamp(0.0, (grid_cells - 1) as f32) as u32;
        let gz = ((vertex_data[base + 2] - min[2]) * scale[2])
            .round()
            .clamp(0.0, (grid_cells - 1) as f32) as u32;
        let rep = *cell_rep.entry((gx, gy, gz)).or_insert(idx);
        remap.insert(idx, rep);
    }

    let mut out = Vec::with_capacity(indices.len() / 2);
    for tri in indices.as_chunks::<3>().0 {
        let (Some(&a), Some(&b), Some(&c)) =
            (remap.get(&tri[0]), remap.get(&tri[1]), remap.get(&tri[2]))
        else {
            continue;
        };
        if a != b && b != c && a != c {
            out.push(a);
            out.push(b);
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;
    use crate::primitives::{self, Primitive};

    #[test]
    fn frustum_accepts_center_and_rejects_behind_or_side() {
        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 5.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 50.0,
            ..Default::default()
        };
        let vp = cam.view_projection(16.0 / 9.0);
        let frustum = Frustum::from_view_projection(&vp);

        // At target (0,0,0), well inside frustum.
        assert!(frustum.intersects_sphere(BoundingSphere {
            center: [0.0, 0.0, 0.0],
            radius: 0.5,
        }));
        // Behind camera (eye is at z=+5 looking toward z=0, so z=+10 is behind).
        assert!(!frustum.intersects_sphere(BoundingSphere {
            center: [0.0, 0.0, 10.0],
            radius: 0.5,
        }));
        // Beyond far plane (z=-60 is 65 units from eye, far=50).
        assert!(!frustum.intersects_sphere(BoundingSphere {
            center: [0.0, 0.0, -60.0],
            radius: 0.5,
        }));
        // Way off to the right.
        assert!(!frustum.intersects_sphere(BoundingSphere {
            center: [50.0, 0.0, 0.0],
            radius: 0.5,
        }));
    }

    #[test]
    fn select_lod_picks_coarser_levels_with_distance_and_culls_subpixel() {
        let cam = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 5.0,
            fov: std::f32::consts::FRAC_PI_4,
            near: 0.1,
            far: 2000.0,
            ..Default::default()
        };
        let view = View::mono(&cam, 16.0 / 9.0);
        let proj_y = vertical_projection_scale(&view.view_projection);
        let settings = LodSettings::default();

        // Close: LOD 0.
        assert_eq!(
            select_lod(
                BoundingSphere {
                    center: [0.0, 0.0, 0.0],
                    radius: 1.0
                },
                &view,
                proj_y,
                &settings,
                3
            ),
            Some(0)
        );
        // Medium distance (~30m): LOD 1.
        assert_eq!(
            select_lod(
                BoundingSphere {
                    center: [0.0, 0.0, -25.0],
                    radius: 1.0
                },
                &view,
                proj_y,
                &settings,
                3
            ),
            Some(1)
        );
        // Far (~100m): LOD 2.
        assert_eq!(
            select_lod(
                BoundingSphere {
                    center: [0.0, 0.0, -95.0],
                    radius: 1.0
                },
                &view,
                proj_y,
                &settings,
                3
            ),
            Some(2)
        );
        // Very far (~2000m): distance-culled.
        assert_eq!(
            select_lod(
                BoundingSphere {
                    center: [0.0, 0.0, -2000.0],
                    radius: 1.0
                },
                &view,
                proj_y,
                &settings,
                3
            ),
            None
        );
    }

    #[test]
    fn simplify_indices_reduces_sphere_triangle_count() {
        let sphere = primitives::build(Primitive::Sphere);
        let lod1 = simplify_indices(&sphere.vertex_data, &sphere.indices, 8);
        assert!(!lod1.is_empty());
        assert_eq!(lod1.len() % 3, 0);
        assert!(lod1.len() < sphere.indices.len());
        for &idx in &lod1 {
            assert!(idx < sphere.vertex_count);
        }
    }
}
