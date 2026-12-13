//! The bone palette and the skinned vertex output.
//!
//! [`palette`] builds the bone palette — for each bone, `current bone matrix × inverse bind pose` —
//! that the GPU skinning shader multiplies vertex weights by. [`skin_cpu`] does the same skinning on
//! the CPU, which is what the headless PNG path and the unit tests use when there is no GPU.

use crate::anim::BonePose;
use unity_render_core::math::Mat4;
use unity_render_core::model::RenderMesh;

/// Build the bone palette for `mesh` from its bind poses and the current bone transforms.
///
/// `poses` is indexed by bone and comes from [`crate::anim::sample_bones`]: `poses[i]` is bone `i`'s
/// local transform at the current time. The palette is a flat list of column-major 4x4 matrices, one
/// per bone, ready for the shader's storage buffer. For each bone the palette entry is
/// `global × bind_pose`, where `global` is the bone's transform accumulated down the hierarchy and
/// `bind_pose` is the mesh's inverse bind matrix, so the palette is the identity at the bind pose.
pub fn palette(mesh: &RenderMesh, poses: &[BonePose]) -> Vec<[f32; 16]> {
    palette_from(&mesh.bones, &mesh.bind_poses, poses)
}

/// The same palette, from the bone list and bind poses alone.
///
/// The renderer keeps the bones and the bind poses of a skinned mesh — not a whole
/// [`RenderMesh`] — so it can rebuild the palette every frame without copying the vertex data.
pub fn palette_from(
    bones: &[unity_render_core::model::Bone],
    bind_poses: &[[f32; 16]],
    poses: &[BonePose],
) -> Vec<[f32; 16]> {
    let mut out = Vec::new();
    palette_into(bones, bind_poses, poses, &mut out);
    out
}

/// Build the palette into `out`, reusing its allocation: the per-frame path allocates nothing.
pub fn palette_into(
    bones: &[unity_render_core::model::Bone],
    bind_poses: &[[f32; 16]],
    poses: &[BonePose],
    out: &mut Vec<[f32; 16]>,
) {
    let n = bones.len();
    out.clear();
    if n == 0 {
        return;
    }
    // Local matrix per bone from the current pose.
    let mut local = vec![Mat4::identity(); n];
    for (i, pose) in poses.iter().enumerate().take(n) {
        local[i] = pose.to_matrix();
    }
    // Accumulate the global matrix down the hierarchy. Resolve iteratively so any bone order works:
    // each pass resolves every bone whose parent is already resolved, until nothing progresses.
    let mut global: Vec<Option<Mat4>> = vec![None; n];
    for _ in 0..n {
        let mut progressed = false;
        for i in 0..n {
            if global[i].is_some() {
                continue;
            }
            let parent = bones[i].parent;
            if parent == u32::MAX {
                global[i] = Some(local[i]);
                progressed = true;
            } else if (parent as usize) < n {
                if let Some(pm) = global[parent as usize] {
                    global[i] = Some(pm.mul(&local[i]));
                    progressed = true;
                }
            }
        }
        if !progressed {
            break;
        }
    }
    // palette[i] = global[i] × bind_pose[i].
    out.resize(n, [0.0f32; 16]);
    for i in 0..n {
        let g = global[i].unwrap_or(local[i]);
        let bp = Mat4(bind_poses.get(i).copied().unwrap_or([
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]));
        out[i] = g.mul(&bp).0;
    }
}

/// Skin `mesh`'s vertices on the CPU and return the transformed positions.
///
/// This is the fallback path for headless rendering and for the tests; the GPU path does the same
/// maths in the vertex shader. `palette` is the bone palette from [`palette`]. Each vertex is
/// transformed by the weighted sum of its four bone matrices. Returns an empty vector for a mesh
/// without skinning data.
pub fn skin_cpu(mesh: &RenderMesh, palette: &[[f32; 16]]) -> Vec<[f32; 3]> {
    let skin = match &mesh.skin {
        Some(s) => s,
        None => return Vec::new(),
    };
    let count = mesh.vertex_count as usize;
    let mut out = vec![[0.0f32; 3]; count];
    for (v, slot) in out.iter_mut().enumerate() {
        let base = v * 11;
        if base + 2 >= mesh.vertex_data.len() {
            break;
        }
        let p = [
            mesh.vertex_data[base],
            mesh.vertex_data[base + 1],
            mesh.vertex_data[base + 2],
        ];
        let mut pos = [0.0f32; 3];
        for k in 0..4 {
            let wi = v * 4 + k;
            if wi >= skin.indices.len() || wi >= skin.weights.len() {
                break;
            }
            let w = skin.weights[wi];
            let bi = skin.indices[wi] as usize;
            if w != 0.0 && bi < palette.len() {
                let sp = Mat4(palette[bi]).transform_point(p);
                pos[0] += w * sp[0];
                pos[1] += w * sp[1];
                pos[2] += w * sp[2];
            }
        }
        *slot = pos;
    }
    out
}

/// Skin a whole interleaved vertex stream (`position, normal, tangent, uv`, stride 11) on the
/// CPU into `out`, reusing its allocation. This is the CPU evaluation path paired with the GPU
/// vertex-shader path: the renderer uploads `out` as-is and gives the shader an identity palette
/// with a single unit weight per vertex, so both paths draw through the same pipeline.
pub fn skin_cpu_stream_into(
    vertex_data: &[f32],
    indices: &[u32],
    weights: &[f32],
    palette: &[[f32; 16]],
    out: &mut Vec<f32>,
) {
    out.clear();
    out.extend_from_slice(vertex_data);
    let count = vertex_data.len() / 11;
    for v in 0..count {
        let base = v * 11;
        let mut pos = [0.0f32; 3];
        let mut normal = [0.0f32; 3];
        let mut tangent = [0.0f32; 3];
        for k in 0..4 {
            let wi = v * 4 + k;
            if wi >= indices.len() || wi >= weights.len() {
                break;
            }
            let w = weights[wi];
            let bi = indices[wi] as usize;
            if w == 0.0 || bi >= palette.len() {
                continue;
            }
            let m = Mat4(palette[bi]);
            let sp = m.transform_point([
                vertex_data[base],
                vertex_data[base + 1],
                vertex_data[base + 2],
            ]);
            let sn = m.transform_vec3([
                vertex_data[base + 3],
                vertex_data[base + 4],
                vertex_data[base + 5],
            ]);
            let st = m.transform_vec3([
                vertex_data[base + 6],
                vertex_data[base + 7],
                vertex_data[base + 8],
            ]);
            for i in 0..3 {
                pos[i] += w * sp[i];
                normal[i] += w * sn[i];
                tangent[i] += w * st[i];
            }
        }
        out[base..base + 3].copy_from_slice(&pos);
        out[base + 3..base + 6].copy_from_slice(&normal);
        out[base + 6..base + 9].copy_from_slice(&tangent);
    }
}
