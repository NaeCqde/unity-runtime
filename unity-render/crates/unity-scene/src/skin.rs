//! The bone palette and the skinned vertex output.
//!
//! [`palette`] builds the bone palette — for each bone, `current bone matrix × inverse bind pose` —
//! that the GPU skinning shader multiplies vertex weights by. [`skin_cpu`] does the same skinning on
//! the CPU, which is what the headless PNG path and the unit tests use when there is no GPU.
//!
//! Blend shapes are evaluated here too: [`apply_blend_shapes_into`] adds the
//! weighted channel deltas to the bind-pose stream, and every skinning path
//! (CPU stream, GPU vertex shader fed the morphed stream, the real-shader
//! pre-skinned stream) skins the morphed vertices, matching Unity's
//! morph-then-skin order.

use crate::anim::BonePose;
use crate::matmul::{batched_mat4_assigned, run_assigned, Assignment, Chip, MatmulProvider};
use unity_render_core::math::Mat4;
use unity_render_core::model::{BlendShape, RenderMesh};
use unity_render_core::Precision;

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
    palette_finish(
        &global,
        &local,
        bind_poses,
        &Assignment::default(),
        &[],
        out,
    );
}

/// [`palette_into`] with the palette products (one 4x4 matmul per bone)
/// divided between chips by `assignment` -- e.g. `gpu@70+npu@30` for
/// load balancing. Providers supply real device paths; shares without
/// one execute on the tiled kernel, reported by the matmul outcome.
/// The default assignment reproduces [`palette_into`] exactly.
pub fn palette_into_with_assignment(
    bones: &[unity_render_core::model::Bone],
    bind_poses: &[[f32; 16]],
    poses: &[BonePose],
    assignment: &Assignment,
    providers: &[&dyn MatmulProvider],
    out: &mut Vec<[f32; 16]>,
) {
    let n = bones.len();
    out.clear();
    if n == 0 {
        return;
    }
    let mut local = vec![Mat4::identity(); n];
    for (i, pose) in poses.iter().enumerate().take(n) {
        local[i] = pose.to_matrix();
    }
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
    palette_finish(&global, &local, bind_poses, assignment, providers, out);
}

fn palette_finish(
    global: &[Option<Mat4>],
    local: &[Mat4],
    bind_poses: &[[f32; 16]],
    assignment: &Assignment,
    providers: &[&dyn MatmulProvider],
    out: &mut Vec<[f32; 16]>,
) {
    // palette[i] = global[i] x bind_pose[i], as batched 4x4 matmuls
    // divided between chips by the assignment.
    let globals: Vec<[f32; 16]> = (0..local.len())
        .map(|i| global[i].unwrap_or(local[i]).0)
        .collect();
    let binds: Vec<[f32; 16]> = (0..local.len())
        .map(|i| {
            bind_poses.get(i).copied().unwrap_or([
                0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ])
        })
        .collect();
    // CPU/GPU shares keep the conventional direct product (the
    // generic matmul form is not faster there); NPU/Tensor shares
    // take the batched-matmul form. One common entry either way.
    let mut palette = vec![[0.0f32; 16]; local.len()];
    run_assigned(
        local.len(),
        assignment,
        &[Chip::Cpu, Chip::Gpu, Chip::Npu, Chip::Tensor],
        |chip, rows| match chip {
            Chip::Cpu | Chip::Gpu => {
                for i in rows {
                    palette[i] = Mat4(globals[i]).mul(&Mat4(binds[i])).0;
                }
                chip
            }
            Chip::Npu | Chip::Tensor => {
                let (done, outcomes) = batched_mat4_assigned(
                    &globals[rows.clone()],
                    &binds[rows.clone()],
                    &Assignment::single(chip),
                    providers,
                );
                palette[rows].copy_from_slice(&done);
                outcomes.first().map(|o| o.executed_on).unwrap_or(Chip::Cpu)
            }
        },
    );
    *out = palette;
}

/// Skin `mesh`'s vertices on the CPU and return the transformed positions.
///
/// This is the fallback path for headless rendering and for the tests; the GPU path does the same
/// maths in the vertex shader. `palette` is the bone palette from [`palette`]. Blend-shape deltas
/// are applied first (in bind space), then each vertex is transformed by the weighted sum of its
/// four bone matrices. A mesh with blend shapes but no skinning returns its morphed positions;
/// a mesh with neither returns an empty vector.
pub fn skin_cpu(mesh: &RenderMesh, palette: &[[f32; 16]]) -> Vec<[f32; 3]> {
    skin_cpu_with_weights(mesh, palette, &mesh.blend_shape_weights)
}

/// [`skin_cpu`] with explicit blend-shape weights instead of the mesh's
/// own — the weights an animation clip drives at the framing time (see
/// [`crate::anim::sample_blend_shapes`]).
pub fn skin_cpu_with_weights(
    mesh: &RenderMesh,
    palette: &[[f32; 16]],
    blend_shape_weights: &[f32],
) -> Vec<[f32; 3]> {
    if mesh.skin.is_none() && mesh.blend_shapes.is_empty() {
        return Vec::new();
    }
    let mut morphed = Vec::new();
    let morph_active = !mesh.blend_shapes.is_empty()
        && blend_shape_weights
            .iter()
            .any(|w| *w != 0.0 && w.is_finite());
    let vertex_data: &[f32] = if morph_active {
        apply_blend_shapes_into(
            &mesh.vertex_data,
            &mesh.blend_shapes,
            blend_shape_weights,
            &mut morphed,
        );
        &morphed
    } else {
        &mesh.vertex_data
    };
    let count = mesh.vertex_count as usize;
    let mut out = vec![[0.0f32; 3]; count];
    let Some(skin) = &mesh.skin else {
        for (v, slot) in out.iter_mut().enumerate() {
            let base = v * 11;
            if base + 2 >= vertex_data.len() {
                break;
            }
            *slot = [
                vertex_data[base],
                vertex_data[base + 1],
                vertex_data[base + 2],
            ];
        }
        return out;
    };
    for (v, slot) in out.iter_mut().enumerate() {
        let base = v * 11;
        if base + 2 >= vertex_data.len() {
            break;
        }
        let p = [
            vertex_data[base],
            vertex_data[base + 1],
            vertex_data[base + 2],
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
    skin_cpu_stream_into_with_precision(
        vertex_data,
        indices,
        weights,
        palette,
        // Highest preset compiled into this build (Exact unless excluded).
        Precision::default(),
        out,
    );
}

/// [`skin_cpu_stream_into`] at a user-selected [`Precision`]: below
/// `Exact`, only the top-N bone influences per vertex (by weight) are
/// evaluated and their weights renormalized, trading a small pose
/// error for fewer matrix transforms.
pub fn skin_cpu_stream_into_with_precision(
    vertex_data: &[f32],
    indices: &[u32],
    weights: &[f32],
    palette: &[[f32; 16]],
    precision: Precision,
    out: &mut Vec<f32>,
) {
    let max_influences = precision.settings().skinning_influences.clamp(1, 4);
    out.clear();
    out.extend_from_slice(vertex_data);
    let count = vertex_data.len() / 11;
    for v in 0..count {
        let base = v * 11;
        let mut pos = [0.0f32; 3];
        let mut normal = [0.0f32; 3];
        let mut tangent = [0.0f32; 3];
        // Rank this vertex's influences by weight, keep the top N.
        let mut order = [0usize, 1, 2, 3];
        if max_influences < 4 {
            order.sort_by(|&a, &b| {
                let wa = weights.get(v * 4 + a).copied().unwrap_or(0.0).abs();
                let wb = weights.get(v * 4 + b).copied().unwrap_or(0.0).abs();
                wb.total_cmp(&wa)
            });
        }
        let kept_weight: f32 = order[..max_influences]
            .iter()
            .map(|&k| weights.get(v * 4 + k).copied().unwrap_or(0.0))
            .sum();
        let renorm = if kept_weight.abs() > 1e-8 {
            1.0 / kept_weight
        } else {
            1.0
        };
        for &k in &order[..max_influences] {
            let wi = v * 4 + k;
            if wi >= indices.len() || wi >= weights.len() {
                break;
            }
            let w = weights[wi] * renorm;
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

/// The frame coefficients one channel weight evaluates to: `(frame index,
/// coefficient)` pairs whose deltas sum to the channel's contribution.
///
/// The channel is a piecewise-linear curve through the origin (weight 0,
/// no delta) and each frame's `(weight, deltas)` point: between two points
/// the deltas lerp, and outside the end points the end segment extrapolates
/// (so a single 100-weight frame at weight 150 contributes 1.5x its deltas,
/// and a negative weight mirrors it). Frames are taken in ascending weight
/// order regardless of storage order.
fn channel_coefficients(shape: &BlendShape, weight: f32) -> Vec<(usize, f32)> {
    if !weight.is_finite() || weight == 0.0 || shape.frames.is_empty() {
        return Vec::new();
    }
    // Points on the curve: (weight, frame index), with the origin inserted
    // when no frame sits at weight 0.
    let mut points: Vec<(f32, Option<usize>)> = shape
        .frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.weight.is_finite())
        .map(|(i, f)| (f.weight, Some(i)))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    if !points.iter().any(|(w, _)| *w == 0.0) {
        let at = points.partition_point(|(w, _)| *w < 0.0);
        points.insert(at, (0.0, None));
    }
    if points.len() < 2 {
        return Vec::new();
    }
    // The segment containing `weight`, clamped to the end segments so
    // out-of-range weights extrapolate along them.
    let mut seg = points.len() - 2;
    for i in 0..points.len() - 1 {
        if weight <= points[i + 1].0 {
            seg = i;
            break;
        }
    }
    // Skip a zero-length segment (duplicate frame weights) when possible.
    while seg + 1 < points.len() - 1 && points[seg + 1].0 == points[seg].0 {
        seg += 1;
    }
    let (w0, f0) = points[seg];
    let (w1, f1) = points[seg + 1];
    if w1 == w0 {
        return Vec::new();
    }
    let t = (weight - w0) / (w1 - w0);
    let mut out = Vec::with_capacity(2);
    if let Some(i) = f0 {
        if 1.0 - t != 0.0 {
            out.push((i, 1.0 - t));
        }
    }
    if let Some(i) = f1 {
        if t != 0.0 {
            out.push((i, t));
        }
    }
    out
}

/// Apply blend shapes to an interleaved vertex stream (`position, normal,
/// tangent, uv`, stride 11) into `out`, reusing its allocation: `out` is
/// `vertex_data` plus, per channel, the delta sum its weight in `weights`
/// (parallel to `shapes`, Unity's 0..=100 scale) evaluates to. Position,
/// normal and tangent deltas are added; the tangent w and the uv are left
/// alone. Deltas naming a vertex outside the stream are skipped. With no
/// active channel `out` is a plain copy, so callers can feed it onward
/// unconditionally.
pub fn apply_blend_shapes_into(
    vertex_data: &[f32],
    shapes: &[BlendShape],
    weights: &[f32],
    out: &mut Vec<f32>,
) {
    out.clear();
    out.extend_from_slice(vertex_data);
    let count = vertex_data.len() / 11;
    for (shape, &weight) in shapes.iter().zip(weights.iter()) {
        for (frame_idx, coeff) in channel_coefficients(shape, weight) {
            for delta in &shape.frames[frame_idx].deltas {
                let v = delta.index as usize;
                if v >= count {
                    continue;
                }
                let base = v * 11;
                for k in 0..3 {
                    out[base + k] += coeff * delta.position[k];
                    out[base + 3 + k] += coeff * delta.normal[k];
                    out[base + 6 + k] += coeff * delta.tangent[k];
                }
            }
        }
    }
}

/// [`skin_cpu_stream_into`] with blend shapes applied first: morph the
/// bind-pose stream by `shapes`/`shape_weights`, then skin it. This is the
/// whole CPU evaluation of a skinned, morphed mesh in one call.
#[allow(clippy::too_many_arguments)]
pub fn skin_cpu_stream_with_blend_shapes_into(
    vertex_data: &[f32],
    shapes: &[BlendShape],
    shape_weights: &[f32],
    indices: &[u32],
    weights: &[f32],
    palette: &[[f32; 16]],
    out: &mut Vec<f32>,
) {
    if shapes.is_empty() || !shape_weights.iter().any(|w| *w != 0.0 && w.is_finite()) {
        skin_cpu_stream_into(vertex_data, indices, weights, palette, out);
        return;
    }
    let mut morphed = Vec::new();
    apply_blend_shapes_into(vertex_data, shapes, shape_weights, &mut morphed);
    skin_cpu_stream_into(&morphed, indices, weights, palette, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_render_core::model::{BlendShapeDelta, BlendShapeFrame, SkinWeights};

    fn stream(positions: &[[f32; 3]]) -> Vec<f32> {
        let mut data = Vec::new();
        for p in positions {
            data.extend_from_slice(p);
            data.extend_from_slice(&[0.0, 0.0, 1.0]); // normal
            data.extend_from_slice(&[1.0, 0.0, 0.0]); // tangent
            data.extend_from_slice(&[0.25, 0.75]); // uv
        }
        data
    }

    fn delta(index: u32, position: [f32; 3]) -> BlendShapeDelta {
        BlendShapeDelta {
            index,
            position,
            normal: [0.0, 1.0, 0.0],
            tangent: [0.0, 0.0, 2.0],
        }
    }

    fn shape(name: &str, frames: Vec<(f32, Vec<BlendShapeDelta>)>) -> BlendShape {
        BlendShape {
            name: name.to_owned(),
            frames: frames
                .into_iter()
                .map(|(weight, deltas)| BlendShapeFrame { weight, deltas })
                .collect(),
        }
    }

    #[test]
    fn single_frame_scales_with_weight() {
        let data = stream(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        let shapes = vec![shape(
            "smile",
            vec![(100.0, vec![delta(1, [0.0, 2.0, 0.0])])],
        )];
        let mut out = Vec::new();
        // Half weight: half the delta, on position, normal and tangent.
        apply_blend_shapes_into(&data, &shapes, &[50.0], &mut out);
        assert_eq!(out[11..14], [1.0, 1.0, 0.0]);
        assert_eq!(out[14..17], [0.0, 0.5, 1.0]);
        assert_eq!(out[17..20], [1.0, 0.0, 1.0]);
        assert_eq!(out[20..22], [0.25, 0.75]);
        // The untouched vertex stays put; zero weight is a plain copy.
        assert_eq!(out[0..11], data[0..11]);
        apply_blend_shapes_into(&data, &shapes, &[0.0], &mut out);
        assert_eq!(out, data);
        // Past full weight extrapolates; negative mirrors.
        apply_blend_shapes_into(&data, &shapes, &[150.0], &mut out);
        assert_eq!(out[11..14], [1.0, 3.0, 0.0]);
        apply_blend_shapes_into(&data, &shapes, &[-100.0], &mut out);
        assert_eq!(out[11..14], [1.0, -2.0, 0.0]);
    }

    #[test]
    fn multi_frame_channel_interpolates_between_frames() {
        let data = stream(&[[0.0, 0.0, 0.0]]);
        let shapes = vec![shape(
            "open",
            vec![
                (50.0, vec![delta(0, [1.0, 0.0, 0.0])]),
                (100.0, vec![delta(0, [1.0, 4.0, 0.0])]),
            ],
        )];
        let mut out = Vec::new();
        // Between origin and the first frame: scaled toward it.
        apply_blend_shapes_into(&data, &shapes, &[25.0], &mut out);
        assert_eq!(out[0..3], [0.5, 0.0, 0.0]);
        // At a frame weight: that frame exactly.
        apply_blend_shapes_into(&data, &shapes, &[50.0], &mut out);
        assert_eq!(out[0..3], [1.0, 0.0, 0.0]);
        // Between frames: the deltas lerp.
        apply_blend_shapes_into(&data, &shapes, &[75.0], &mut out);
        assert_eq!(out[0..3], [1.0, 2.0, 0.0]);
        apply_blend_shapes_into(&data, &shapes, &[100.0], &mut out);
        assert_eq!(out[0..3], [1.0, 4.0, 0.0]);
    }

    #[test]
    fn channels_sum_and_out_of_range_deltas_are_skipped() {
        let data = stream(&[[0.0, 0.0, 0.0]]);
        let shapes = vec![
            shape(
                "a",
                vec![(100.0, vec![delta(0, [1.0, 0.0, 0.0]), delta(9, [9.0; 3])])],
            ),
            shape("b", vec![(100.0, vec![delta(0, [0.0, 1.0, 0.0])])]),
        ];
        let mut out = Vec::new();
        apply_blend_shapes_into(&data, &shapes, &[100.0, 100.0], &mut out);
        assert_eq!(out[0..3], [1.0, 1.0, 0.0]);
        // A missing weight entry reads as zero.
        apply_blend_shapes_into(&data, &shapes, &[100.0], &mut out);
        assert_eq!(out[0..3], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn skin_cpu_morphs_before_skinning() {
        // One vertex at the origin, morphed +X, skinned by a bone that
        // scales X by 2: morph-then-skin gives x=2, skin-then-morph x=1.
        let mut mesh = RenderMesh {
            vertex_data: stream(&[[0.0, 0.0, 0.0]]),
            vertex_count: 1,
            skin: Some(SkinWeights {
                indices: vec![0, 0, 0, 0],
                weights: vec![1.0, 0.0, 0.0, 0.0],
            }),
            blend_shapes: vec![shape("a", vec![(100.0, vec![delta(0, [1.0, 0.0, 0.0])])])],
            blend_shape_weights: vec![100.0],
            ..Default::default()
        };
        let palette = [[
            2.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ]];
        assert_eq!(skin_cpu(&mesh, &palette), vec![[2.0, 0.0, 0.0]]);
        // Runtime weight change re-evaluates.
        assert!(mesh.set_blend_shape_weight_by_name("a", 50.0));
        assert_eq!(skin_cpu(&mesh, &palette), vec![[1.0, 0.0, 0.0]]);
        assert!(!mesh.set_blend_shape_weight(3, 10.0));
        // Morph without skinning still moves the vertex.
        mesh.skin = None;
        assert_eq!(skin_cpu(&mesh, &[]), vec![[0.5, 0.0, 0.0]]);
    }
}
