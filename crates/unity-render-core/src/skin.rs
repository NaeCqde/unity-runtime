//! The bone palette and the skinned vertex output.
//!
//! [`palette`] builds the bone palette — for each bone, `current bone matrix × inverse bind pose` —
//! that the GPU skinning shader multiplies vertex weights by. [`skin_cpu`] does the same skinning on
//! the CPU, which is what the headless PNG path and the unit tests use when there is no GPU.

use crate::anim::BonePose;
use crate::math::Mat4;
use crate::model::RenderMesh;

/// Build the bone palette for `mesh` from its bind poses and the current bone transforms.
///
/// `poses` is indexed by bone and comes from [`crate::anim::sample_bones`]: `poses[i]` is bone `i`'s
/// local transform at the current time. The palette is a flat list of column-major 4x4 matrices, one
/// per bone, ready for the shader's storage buffer. For each bone the palette entry is
/// `global × bind_pose`, where `global` is the bone's transform accumulated down the hierarchy and
/// `bind_pose` is the mesh's inverse bind matrix, so the palette is the identity at the bind pose.
pub fn palette(mesh: &RenderMesh, poses: &[BonePose]) -> Vec<[f32; 16]> {
    let n = mesh.bones.len();
    if n == 0 {
        return Vec::new();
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
            let parent = mesh.bones[i].parent;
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
    let mut out = vec![[0.0f32; 16]; n];
    for i in 0..n {
        let g = global[i].unwrap_or(local[i]);
        let bp = Mat4(
            mesh.bind_poses
                .get(i)
                .copied()
                .unwrap_or([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        );
        out[i] = g.mul(&bp).0;
    }
    out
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
    for v in 0..count {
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
        out[v] = pos;
    }
    out
}