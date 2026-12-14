//! Automatic hidden-mesh closing: an opt-in lightweighting pass.
//!
//! Avatar optimisation often deletes the parts of a body mesh that clothing
//! always covers and caps the hole at the boundary where the mesh becomes
//! invisible. This module does the same automatically, conservatively:
//!
//! 1. Every triangle is tested for visibility from outside: sample points
//!    on the triangle cast rays in many directions; the triangle counts as
//!    visible if any ray escapes without hitting an occluder triangle.
//! 2. Triangles next to a visible triangle (a configurable margin ring)
//!    are kept too, so the cut never sits exactly on the visibility edge.
//! 3. The remaining hidden triangles are removed and the boundary loops
//!    left behind are capped with fan geometry, so no see-through hole
//!    remains.
//!
//! It is off unless the `hidden-mesh-close` feature is enabled *and* the
//! caller runs [`close_hidden_mesh`]: skinning and blend shapes can reveal
//! parts that are hidden in the bind pose, so this is a deliberate
//! lightweighting choice, never a default. Kept vertices keep their full
//! vertex stream, skin weights, UV2 and blend-shape deltas; cap vertices
//! copy the nearest boundary vertex (position moved to the loop centroid).

use std::collections::HashMap;

use crate::math::{add, length, sub};
#[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
use crate::math::{cross, dot};
use crate::model::{RenderMesh, SubMesh};
use crate::precision::Precision;

/// Knobs for [`close_hidden_mesh`]. The defaults are conservative.
#[derive(Debug, Clone, Copy)]
pub struct HiddenMeshCloseOptions {
    /// Escape-ray directions per sample point (Fibonacci sphere).
    pub directions: usize,
    /// Rings of triangles kept around every visible triangle.
    pub margin_rings: usize,
    /// Ray origin offset along the escape direction, relative to the
    /// mesh bounding-sphere radius, so a triangle never occludes itself.
    pub epsilon_scale: f32,
}

impl HiddenMeshCloseOptions {
    /// Options for a user-selected [`Precision`] level: fewer escape
    /// rays and (at `Fast`) no margin ring in exchange for speed.
    /// `Precision::Exact` matches [`Self::default`].
    pub fn for_precision(precision: Precision) -> Self {
        let s = precision.settings();
        Self {
            directions: s.hidden_mesh_directions,
            margin_rings: s.hidden_mesh_margin_rings,
            ..Self::default()
        }
    }
}

impl Default for HiddenMeshCloseOptions {
    fn default() -> Self {
        Self {
            directions: 64,
            margin_rings: 1,
            epsilon_scale: 1e-4,
        }
    }
}

/// What a [`close_hidden_mesh`] run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HiddenMeshCloseStats {
    pub triangles_before: usize,
    pub triangles_removed: usize,
    pub cap_triangles: usize,
    pub triangles_after: usize,
    pub vertices_before: usize,
    pub vertices_after: usize,
}

type Tri = [u32; 3];

/// Everything a visibility determination needs, in world space. Split out
/// from [`close_hidden_mesh`] so another engine (the GPU compute backend
/// in `unity-render-gpu`) can run the ray casting with identical
/// semantics and hand the verdicts back to
/// [`close_hidden_mesh_with_visibility`]; margin dilation, capping and
/// compaction stay here.
#[derive(Debug, Clone)]
pub struct HiddenMeshVisibilityProblem {
    /// Target mesh vertex positions, world space.
    pub target_positions: Vec<[f32; 3]>,
    /// Target triangles (indices into `target_positions`).
    pub target_triangles: Vec<Tri>,
    /// Occluder triangles, world space.
    pub occluder_triangles: Vec<[[f32; 3]; 3]>,
    /// `(occluder index, triangle index)` per occluder triangle, so a
    /// triangle never counts as occluding itself.
    pub occluder_tags: Vec<(usize, usize)>,
    /// Index into the occluders that is the target mesh itself, if the
    /// caller included it.
    pub self_occluder: Option<usize>,
    /// Escape-ray directions (Fibonacci sphere).
    pub directions: Vec<[f32; 3]>,
    /// Ray origin offset along the escape direction.
    pub epsilon: f32,
}

/// Build the [`HiddenMeshVisibilityProblem`] for `mesh` occluded by
/// `occluders` (which may include `mesh` itself).
pub fn hidden_mesh_visibility_problem(
    mesh: &RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
) -> HiddenMeshVisibilityProblem {
    let self_index = occluders.iter().position(|m| std::ptr::eq(*m, mesh));
    visibility_problem_inner(mesh, occluders, options, self_index)
}

fn visibility_problem_inner(
    mesh: &RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    self_index: Option<usize>,
) -> HiddenMeshVisibilityProblem {
    let pos = positions(mesh);
    let mut occluder_triangles = Vec::new();
    let mut occluder_tags = Vec::new();
    for (oi, occ_mesh) in occluders.iter().enumerate() {
        let opos = positions(occ_mesh);
        for (ti, t) in triangles(occ_mesh).iter().enumerate() {
            occluder_triangles.push([
                opos[t[0] as usize],
                opos[t[1] as usize],
                opos[t[2] as usize],
            ]);
            occluder_tags.push((oi, ti));
        }
    }
    let (centre, radius) = if pos.is_empty() {
        ([0.0; 3], 0.01)
    } else {
        let sum = pos.iter().fold([0.0f32; 3], |a, p| add(a, *p));
        let centre = [
            sum[0] / pos.len() as f32,
            sum[1] / pos.len() as f32,
            sum[2] / pos.len() as f32,
        ];
        let radius = pos
            .iter()
            .map(|p| length(sub(*p, centre)))
            .fold(0.01f32, f32::max);
        (centre, radius)
    };
    let _ = centre;
    HiddenMeshVisibilityProblem {
        target_positions: pos,
        target_triangles: triangles(mesh),
        occluder_triangles,
        occluder_tags,
        self_occluder: self_index,
        directions: fibonacci_directions(options.directions),
        epsilon: radius * options.epsilon_scale.max(0.0),
    }
}

/// CPU visibility determination: any sample point with any escaping ray
/// keeps the triangle. This is the reference semantics every backend
/// must match.
#[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
pub fn compute_hidden_mesh_visibility_cpu(problem: &HiddenMeshVisibilityProblem) -> Vec<bool> {
    let pos = &problem.target_positions;
    problem
        .target_triangles
        .iter()
        .enumerate()
        .map(|(ti, t)| {
            let [a, b, c] = [pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]];
            let centroid = [
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ];
            let samples = [
                centroid,
                [
                    (a[0] * 2.0 + centroid[0]) / 3.0,
                    (a[1] * 2.0 + centroid[1]) / 3.0,
                    (a[2] * 2.0 + centroid[2]) / 3.0,
                ],
                [
                    (b[0] * 2.0 + centroid[0]) / 3.0,
                    (b[1] * 2.0 + centroid[1]) / 3.0,
                    (b[2] * 2.0 + centroid[2]) / 3.0,
                ],
                [
                    (c[0] * 2.0 + centroid[0]) / 3.0,
                    (c[1] * 2.0 + centroid[1]) / 3.0,
                    (c[2] * 2.0 + centroid[2]) / 3.0,
                ],
            ];
            samples.iter().any(|sample| {
                problem.directions.iter().any(|dir| {
                    let origin = add(
                        *sample,
                        [
                            dir[0] * problem.epsilon,
                            dir[1] * problem.epsilon,
                            dir[2] * problem.epsilon,
                        ],
                    );
                    !problem
                        .occluder_triangles
                        .iter()
                        .zip(&problem.occluder_tags)
                        .any(|(otri, &(oi, oti))| {
                            !(Some(oi) == problem.self_occluder && oti == ti)
                                && ray_hits(origin, *dir, *otri)
                        })
                })
            })
        })
        .collect()
}

fn positions(mesh: &RenderMesh) -> Vec<[f32; 3]> {
    mesh.vertex_data
        .as_chunks::<11>()
        .0
        .iter()
        .map(|v| mesh.transform.transform_point([v[0], v[1], v[2]]))
        .collect()
}

fn triangles(mesh: &RenderMesh) -> Vec<Tri> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| [t[0], t[1], t[2]])
        .filter(|t| t.iter().all(|&i| (i as usize) < mesh.vertex_count as usize))
        .collect()
}

fn fibonacci_directions(n: usize) -> Vec<[f32; 3]> {
    let golden = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    (0..n.max(1))
        .map(|i| {
            let y = 1.0 - (i as f32 / (n.max(1) - 1).max(1) as f32) * 2.0;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let theta = golden * i as f32;
            [theta.cos() * r, y, theta.sin() * r]
        })
        .collect()
}

/// Möller–Trumbore: does the ray hit the triangle at a positive distance?
#[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
fn ray_hits(origin: [f32; 3], dir: [f32; 3], tri: [[f32; 3]; 3]) -> bool {
    let e1 = sub(tri[1], tri[0]);
    let e2 = sub(tri[2], tri[0]);
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let t = sub(origin, tri[0]);
    let u = dot(t, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = cross(t, e1);
    let v = dot(dir, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    dot(e2, q) * inv > 0.0
}

/// Remove triangles of `mesh` that no outside viewpoint can see (occluded
/// by `occluders`, which may include `mesh` itself), cap the boundary
/// loops, and compact the vertex streams. Returns run statistics; a mesh
/// with nothing hidden is left byte-identical.
#[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
pub fn close_hidden_mesh(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
) -> HiddenMeshCloseStats {
    let self_index = occluders.iter().position(|m| std::ptr::eq(*m, mesh));
    close_hidden_mesh_inner(mesh, occluders, options, self_index, None)
}

/// [`close_hidden_mesh`] with visibility verdicts computed elsewhere
/// (e.g. the GPU backend), one per target triangle in
/// [`HiddenMeshVisibilityProblem::target_triangles`] order. A length
/// mismatch falls back to the CPU determination.
pub fn close_hidden_mesh_with_visibility(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    visible: &[bool],
) -> HiddenMeshCloseStats {
    let self_index = occluders.iter().position(|m| std::ptr::eq(*m, mesh));
    close_hidden_mesh_inner(mesh, occluders, options, self_index, Some(visible))
}

#[allow(unused_variables)] // occluders/self_index unused in a GPU-only build
fn close_hidden_mesh_inner(
    mesh: &mut RenderMesh,
    occluders: &[&RenderMesh],
    options: HiddenMeshCloseOptions,
    self_index: Option<usize>,
    visible_override: Option<&[bool]>,
) -> HiddenMeshCloseStats {
    let tris = triangles(mesh);
    let pos = positions(mesh);
    let mut stats = HiddenMeshCloseStats {
        triangles_before: tris.len(),
        vertices_before: mesh.vertex_count as usize,
        ..Default::default()
    };
    if tris.is_empty() || pos.is_empty() {
        stats.triangles_after = stats.triangles_before;
        stats.vertices_after = stats.vertices_before;
        return stats;
    }

    #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
    let problem = visibility_problem_inner(mesh, occluders, options, self_index);
    let visible = match visible_override {
        Some(v) if v.len() == tris.len() => v.to_vec(),
        #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
        _ => compute_hidden_mesh_visibility_cpu(&problem),
        // GPU-only build with no verdicts supplied: keep everything
        // visible (no closing) rather than linking the CPU ray loop.
        #[cfg(not(any(feature = "backend-cpu", not(feature = "backend-gpu"))))]
        _ => vec![true; tris.len()],
    };

    // Margin: dilate the visible set across shared edges.
    let mut edge_tris: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (ti, t) in tris.iter().enumerate() {
        for e in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            edge_tris
                .entry((e.0.min(e.1), e.0.max(e.1)))
                .or_default()
                .push(ti);
        }
    }
    let mut keep = visible.clone();
    for _ in 0..options.margin_rings {
        let mut next = keep.clone();
        for sharing in edge_tris.values() {
            if sharing.iter().any(|&ti| keep[ti]) {
                for &ti in sharing {
                    next[ti] = true;
                }
            }
        }
        keep = next;
    }
    if keep.iter().all(|&k| k) {
        stats.triangles_after = stats.triangles_before;
        stats.vertices_after = stats.vertices_before;
        return stats;
    }
    stats.triangles_removed = keep.iter().filter(|&&k| !k).count();

    // Submesh of each triangle, for cap material assignment.
    let tri_submesh: Vec<usize> = {
        let mut v = vec![0usize; tris.len()];
        for (si, sm) in mesh.submeshes.iter().enumerate() {
            let start = (sm.index_start / 3) as usize;
            let end = ((sm.index_start + sm.index_count) / 3) as usize;
            for slot in v.iter_mut().take(end.min(tris.len())).skip(start) {
                *slot = si;
            }
        }
        v
    };
    let submesh_count = mesh.submeshes.len().max(1);
    let mut kept_by_submesh: Vec<Vec<Tri>> = vec![Vec::new(); submesh_count];
    for (ti, t) in tris.iter().enumerate() {
        if keep[ti] {
            kept_by_submesh[tri_submesh[ti]].push(*t);
        }
    }

    // Boundary edges: kept-triangle edges whose neighbour was removed (or
    // absent is *not* capped — an authored open edge stays open).
    let mut boundary: Vec<(u32, u32, usize)> = Vec::new(); // (from, to, submesh)
    for (ti, t) in tris.iter().enumerate() {
        if !keep[ti] {
            continue;
        }
        for e in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let key = (e.0.min(e.1), e.0.max(e.1));
            let neighbours = &edge_tris[&key];
            if neighbours.iter().any(|&n| n != ti && !keep[n]) {
                boundary.push((e.0, e.1, tri_submesh[ti]));
            }
        }
    }

    // Chain boundary edges into loops and fan-cap each loop around a new
    // centroid vertex. Winding reverses the kept edge so the cap faces
    // outward, away from the kept surface.
    let mut next_edge: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, (from, _, _)) in boundary.iter().enumerate() {
        next_edge.entry(*from).or_default().push(i);
    }
    let mut used = vec![false; boundary.len()];
    let mut cap_tris: Vec<(Tri, usize, u32)> = Vec::new(); // (tri, submesh, donor vertex)
    let mut cap_centroids: Vec<([f32; 3], u32)> = Vec::new(); // (local pos, donor)
    let inv_transform = mesh.transform.inverse();
    for start in 0..boundary.len() {
        if used[start] {
            continue;
        }
        let mut loop_vs: Vec<u32> = Vec::new();
        let mut submesh;
        let mut cur = start;
        loop {
            used[cur] = true;
            let (from, to, sm) = boundary[cur];
            submesh = sm;
            loop_vs.push(from);
            match next_edge
                .get(&to)
                .and_then(|cands| cands.iter().find(|&&i| !used[i]))
            {
                Some(&n) => cur = n,
                None => break,
            }
            if loop_vs.len() > boundary.len() {
                break;
            }
        }
        if loop_vs.len() < 3 {
            continue;
        }
        let centroid_world = loop_vs
            .iter()
            .fold([0.0f32; 3], |a, &v| add(a, pos[v as usize]));
        let n = loop_vs.len() as f32;
        let centroid_world = [
            centroid_world[0] / n,
            centroid_world[1] / n,
            centroid_world[2] / n,
        ];
        let donor = *loop_vs
            .iter()
            .min_by(|&&a, &&b| {
                length(sub(pos[a as usize], centroid_world))
                    .partial_cmp(&length(sub(pos[b as usize], centroid_world)))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        let centroid_local = inv_transform.transform_point(centroid_world);
        let cap_index = u32::MAX - cap_centroids.len() as u32; // placeholder, remapped below
        cap_centroids.push((centroid_local, donor));
        for i in 0..loop_vs.len() {
            let a = loop_vs[i];
            let b = loop_vs[(i + 1) % loop_vs.len()];
            cap_tris.push(([b, a, cap_index], submesh, donor));
        }
    }
    stats.cap_triangles = cap_tris.len();

    // Compact vertices: kept-triangle vertices plus one per cap loop.
    let mut remap: HashMap<u32, u32> = HashMap::new();
    let mut new_vertex_data: Vec<f32> = Vec::new();
    let mut new_uv2: Vec<[f32; 2]> = Vec::new();
    let mut new_skin_indices: Vec<u32> = Vec::new();
    let mut new_skin_weights: Vec<f32> = Vec::new();
    let has_uv2 = mesh.uv2.len() == mesh.vertex_count as usize;
    let push_vertex = |old: u32,
                       position_override: Option<[f32; 3]>,
                       mesh: &RenderMesh,
                       new_vertex_data: &mut Vec<f32>,
                       new_uv2: &mut Vec<[f32; 2]>,
                       new_skin_indices: &mut Vec<u32>,
                       new_skin_weights: &mut Vec<f32>|
     -> u32 {
        let idx = (new_vertex_data.len() / 11) as u32;
        let base = old as usize * 11;
        let mut vertex: [f32; 11] = mesh.vertex_data[base..base + 11].try_into().unwrap();
        if let Some(p) = position_override {
            vertex[0] = p[0];
            vertex[1] = p[1];
            vertex[2] = p[2];
        }
        new_vertex_data.extend_from_slice(&vertex);
        if has_uv2 {
            new_uv2.push(mesh.uv2[old as usize]);
        }
        if let Some(skin) = &mesh.skin {
            new_skin_indices
                .extend_from_slice(&skin.indices[old as usize * 4..old as usize * 4 + 4]);
            new_skin_weights
                .extend_from_slice(&skin.weights[old as usize * 4..old as usize * 4 + 4]);
        }
        idx
    };
    let remap_vertex = |old: u32,
                        mesh: &RenderMesh,
                        remap: &mut HashMap<u32, u32>,
                        new_vertex_data: &mut Vec<f32>,
                        new_uv2: &mut Vec<[f32; 2]>,
                        new_skin_indices: &mut Vec<u32>,
                        new_skin_weights: &mut Vec<f32>|
     -> u32 {
        if let Some(&i) = remap.get(&old) {
            return i;
        }
        let idx = push_vertex(
            old,
            None,
            mesh,
            new_vertex_data,
            new_uv2,
            new_skin_indices,
            new_skin_weights,
        );
        remap.insert(old, idx);
        idx
    };

    let mut cap_remap: HashMap<u32, u32> = HashMap::new();
    for (i, (centroid_local, donor)) in cap_centroids.iter().enumerate() {
        let idx = push_vertex(
            *donor,
            Some(*centroid_local),
            mesh,
            &mut new_vertex_data,
            &mut new_uv2,
            &mut new_skin_indices,
            &mut new_skin_weights,
        );
        cap_remap.insert(u32::MAX - i as u32, idx);
    }

    let mut new_indices: Vec<u32> = Vec::new();
    let mut new_submeshes: Vec<SubMesh> = Vec::new();
    for (si, kept) in kept_by_submesh.iter().enumerate() {
        let start = new_indices.len() as u32;
        for t in kept {
            for &v in t {
                let i = remap_vertex(
                    v,
                    mesh,
                    &mut remap,
                    &mut new_vertex_data,
                    &mut new_uv2,
                    &mut new_skin_indices,
                    &mut new_skin_weights,
                );
                new_indices.push(i);
            }
        }
        for (t, _sm, _) in cap_tris.iter().filter(|(_, sm, _)| *sm == si) {
            for &v in t {
                let i = match cap_remap.get(&v) {
                    Some(&i) => i,
                    None => remap_vertex(
                        v,
                        mesh,
                        &mut remap,
                        &mut new_vertex_data,
                        &mut new_uv2,
                        &mut new_skin_indices,
                        &mut new_skin_weights,
                    ),
                };
                new_indices.push(i);
            }
        }
        let material = mesh.submeshes.get(si).map(|s| s.material).unwrap_or(0);
        new_submeshes.push(SubMesh {
            index_start: start,
            index_count: new_indices.len() as u32 - start,
            material,
        });
    }

    // Blend-shape deltas: keep only surviving vertices, remapped. Cap
    // vertices carry no delta (they copy the donor's bind-pose data).
    for shape in &mut mesh.blend_shapes {
        for frame in &mut shape.frames {
            frame.deltas.retain(|d| remap.contains_key(&d.index));
            for d in &mut frame.deltas {
                d.index = remap[&d.index];
            }
        }
    }

    mesh.vertex_count = (new_vertex_data.len() / 11) as u32;
    mesh.vertex_data = new_vertex_data;
    mesh.indices = new_indices;
    mesh.submeshes = new_submeshes;
    if has_uv2 {
        mesh.uv2 = new_uv2;
    }
    if let Some(skin) = &mut mesh.skin {
        skin.indices = new_skin_indices;
        skin.weights = new_skin_weights;
    }
    mesh.geometry_id = None;

    stats.triangles_after = mesh.indices.len() / 3;
    stats.vertices_after = mesh.vertex_count as usize;
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn mesh_from(positions: &[[f32; 3]], indices: &[u32]) -> RenderMesh {
        let mut vertex_data = Vec::new();
        for p in positions {
            vertex_data
                .extend_from_slice(&[p[0], p[1], p[2], 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        }
        RenderMesh {
            vertex_count: positions.len() as u32,
            vertex_data,
            indices: indices.to_vec(),
            submeshes: vec![SubMesh {
                index_start: 0,
                index_count: indices.len() as u32,
                material: 0,
            }],
            ..Default::default()
        }
    }

    pub(crate) fn box_mesh(half: f32) -> RenderMesh {
        let p = [
            [-half, -half, -half],
            [half, -half, -half],
            [half, half, -half],
            [-half, half, -half],
            [-half, -half, half],
            [half, -half, half],
            [half, half, half],
            [-half, half, half],
        ];
        let idx = [
            0, 1, 2, 0, 2, 3, 4, 6, 5, 4, 7, 6, 0, 4, 5, 0, 5, 1, 2, 6, 7, 2, 7, 3, 0, 3, 7, 0, 7,
            4, 1, 5, 6, 1, 6, 2,
        ];
        mesh_from(&p, &idx)
    }

    #[test]
    fn enclosed_inner_mesh_is_removed() {
        let outer = box_mesh(2.0);
        let mut inner = box_mesh(0.5);
        let stats = close_hidden_mesh(&mut inner, &[&outer], HiddenMeshCloseOptions::default());
        assert_eq!(stats.triangles_before, 12);
        assert_eq!(stats.triangles_removed, 12);
        assert_eq!(stats.triangles_after, 0);
        assert_eq!(inner.vertex_count, 0);
    }

    #[test]
    fn visible_mesh_is_untouched() {
        let mut mesh = box_mesh(1.0);
        let before = mesh.vertex_data.clone();
        let stats = close_hidden_mesh(&mut mesh, &[], HiddenMeshCloseOptions::default());
        assert_eq!(stats.triangles_removed, 0);
        assert_eq!(mesh.vertex_data, before);
        assert_eq!(mesh.indices.len(), 36);
    }

    #[test]
    fn partially_hidden_mesh_is_capped() {
        // A 3x3 quad grid in the z=0 plane; a closed box around the centre
        // quad hides it from every direction, leaving a 4-edge boundary
        // loop that must be capped.
        let mut positions = Vec::new();
        for y in 0..=3 {
            for x in 0..=3 {
                positions.push([x as f32, y as f32, 0.0]);
            }
        }
        let mut indices = Vec::new();
        for y in 0..3u32 {
            for x in 0..3u32 {
                let a = y * 4 + x;
                indices.extend_from_slice(&[a, a + 1, a + 5, a, a + 5, a + 4]);
            }
        }
        let mut grid = mesh_from(&positions, &indices);
        let mut occ = box_mesh(0.6);
        occ.transform =
            crate::math::Mat4::from_trs([1.5, 1.5, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        let stats = close_hidden_mesh(
            &mut grid,
            &[&occ],
            HiddenMeshCloseOptions {
                margin_rings: 0,
                ..Default::default()
            },
        );
        assert_eq!(stats.triangles_removed, 2, "centre quad removed: {stats:?}");
        assert!(stats.cap_triangles > 0, "boundary capped: {stats:?}");
        assert_eq!(
            stats.triangles_after,
            stats.triangles_before - stats.triangles_removed + stats.cap_triangles
        );
        assert!(grid.indices.iter().all(|&i| i < grid.vertex_count));
    }
}

/// Identity of the avatar state a visibility determination depends on:
/// which renderers are visible/active, plus caller-supplied toggle and
/// material-alpha values (quantised by the caller into `u64`s). When the
/// state changes — clothing removed, a renderer toggled, alpha changed —
/// the key changes and the cached determination no longer applies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AvatarStateKey {
    /// `(renderer id, visible/active)` pairs; order does not matter.
    pub renderer_visibility: Vec<(u64, bool)>,
    /// `(toggle id, value)` pairs: clothing toggles, material alpha bits,
    /// anything else that changes what occludes what.
    pub toggles: Vec<(u64, u64)>,
}

impl AvatarStateKey {
    pub fn new(mut renderer_visibility: Vec<(u64, bool)>, mut toggles: Vec<(u64, u64)>) -> Self {
        renderer_visibility.sort_unstable();
        toggles.sort_unstable();
        Self {
            renderer_visibility,
            toggles,
        }
    }
}

/// A non-destructive closing result for one avatar state: the closed mesh
/// to draw while that state holds. The original mesh is never mutated, so
/// removing the clothing (a different [`AvatarStateKey`]) brings the inner
/// mesh back exactly as authored.
#[derive(Debug, Clone)]
pub struct HiddenMeshPlan {
    /// The closed mesh for this state (a clone; draw this instead of the
    /// original while the state holds).
    pub mesh: RenderMesh,
    pub stats: HiddenMeshCloseStats,
}

/// State-keyed cache of hidden-mesh determinations.
///
/// The visibility determination (ray casting every triangle) may be
/// heavy, so it runs once per avatar state and is reused until the state
/// changes. Invalidation is by key: a visibility/active/material change
/// produces a different [`AvatarStateKey`], which misses and recomputes
/// with the now-current occluders. [`Self::invalidate`] drops everything
/// for changes the key cannot see (e.g. a mesh was edited in place).
#[derive(Debug, Default)]
pub struct HiddenMeshCache {
    entries: HashMap<AvatarStateKey, HiddenMeshPlan>,
    pub hits: usize,
    pub misses: usize,
}

impl HiddenMeshCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The plan for `state`, computing it from the currently visible
    /// `occluders` on a cache miss. `mesh` itself is left untouched.
    #[cfg(any(feature = "backend-cpu", not(feature = "backend-gpu")))]
    pub fn plan_for(
        &mut self,
        state: AvatarStateKey,
        mesh: &RenderMesh,
        occluders: &[&RenderMesh],
        options: HiddenMeshCloseOptions,
    ) -> &HiddenMeshPlan {
        if self.entries.contains_key(&state) {
            self.hits += 1;
        } else {
            self.misses += 1;
            let mut closed = mesh.clone();
            // Self-occlusion: if the caller included `mesh` among the
            // occluders, point that entry at the clone so the
            // self-triangle exemption still applies.
            let self_index = occluders.iter().position(|m| std::ptr::eq(*m, mesh));
            let stats = close_hidden_mesh_inner(&mut closed, occluders, options, self_index, None);
            self.entries.insert(
                state.clone(),
                HiddenMeshPlan {
                    mesh: closed,
                    stats,
                },
            );
        }
        &self.entries[&state]
    }

    /// Drop every cached determination.
    pub fn invalidate(&mut self) {
        self.entries.clear();
    }

    pub fn cached_states(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod dynamic_tests {
    use super::tests::*;
    use super::*;

    #[test]
    fn clothing_removal_restores_inner_mesh_and_cache_hits() {
        let outer = box_mesh(2.0);
        let inner = box_mesh(0.5);
        let mut cache = HiddenMeshCache::new();
        let dressed = AvatarStateKey::new(vec![(1, true), (2, true)], vec![(7, 1)]);
        let undressed = AvatarStateKey::new(vec![(1, false), (2, true)], vec![(7, 0)]);

        // Dressed: inner mesh fully hidden in the plan, original intact.
        let plan = cache.plan_for(
            dressed.clone(),
            &inner,
            &[&outer],
            HiddenMeshCloseOptions::default(),
        );
        assert_eq!(plan.stats.triangles_after, 0);
        assert_eq!(inner.indices.len(), 36, "original mesh untouched");

        // Same state again: cache hit, no recomputation.
        let plan = cache.plan_for(
            dressed,
            &inner,
            &[&outer],
            HiddenMeshCloseOptions::default(),
        );
        assert_eq!(plan.stats.triangles_after, 0);
        assert_eq!((cache.hits, cache.misses), (1, 1));

        // Clothing removed: different key, occluder gone, inner visible.
        let plan = cache.plan_for(undressed, &inner, &[], HiddenMeshCloseOptions::default());
        assert_eq!(plan.stats.triangles_removed, 0);
        assert_eq!(plan.mesh.indices.len(), 36);
        assert_eq!(cache.cached_states(), 2);

        cache.invalidate();
        assert_eq!(cache.cached_states(), 0);
    }
}
