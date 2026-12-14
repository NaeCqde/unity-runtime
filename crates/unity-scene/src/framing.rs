//! Scene framing: the camera target and distance that put a loaded scene in view.
//!
//! Framing needs the geometry as it is actually *drawn* at a given time — a skinned mesh lives in its
//! bind pose in the scene but appears elsewhere once the clip is applied — so this module sits with the
//! evaluation layer rather than in `unity-render-core`'s pure camera maths. The orbit camera itself,
//! its presets and the raw bounds fitting stay in [`unity_render_core::camera`].

use unity_render_core::camera::{frame, Camera};

/// Frame a scene's trimmed bounds, the way a viewer should open on a model.
///
/// The distance is fitted for a 16:9 view; use [`frame_scene_at`] with the real aspect ratio when
/// the output is not 16:9, or the model is cropped on the narrower axis.
pub fn frame_scene(scene: &unity_render_core::model::RenderScene) -> Camera {
    frame_scene_at(scene, 0.0, 16.0 / 9.0)
}

/// Frame the geometry as it is actually drawn at `time`.
///
/// A skinned mesh is stored in its bind pose, which is not where it appears once the clip is
/// applied: an idle pose can stand a model well off the centre of its bind-pose bounds, so framing
/// from the bind pose leaves the model off-centre in the view. This skins the vertices on the CPU at
/// `time` (the same palette the renderer builds) and frames those positions.
pub fn frame_scene_at(
    scene: &unity_render_core::model::RenderScene,
    time: f32,
    aspect: f32,
) -> Camera {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    for mesh in scene.meshes.iter().filter(|mesh| mesh.active) {
        // A blend-shape mesh frames at its morphed positions too, even
        // without bones (`skin_cpu` morphs, then skins when it can).
        // The weights the clip drives at `time`, over the authored ones.
        let mut weights = mesh.blend_shape_weights.clone();
        if let Some(clip) = mesh.animations.first() {
            crate::anim::sample_blend_shapes(clip, time, &mut weights);
        }
        let morph_active =
            !mesh.blend_shapes.is_empty() && weights.iter().any(|w| *w != 0.0 && w.is_finite());
        let skinned =
            ((mesh.skin.is_some() && !mesh.bones.is_empty()) || morph_active).then(|| {
                let poses = mesh.animations.first().map_or_else(
                    || {
                        mesh.bones
                            .iter()
                            .map(|b| {
                                crate::anim::BonePose::from_matrix(&unity_render_core::Mat4(
                                    b.bind_local,
                                ))
                            })
                            .collect::<Vec<_>>()
                    },
                    |clip| crate::anim::sample_bones(clip, time, &mesh.bones),
                );
                let palette = crate::skin::palette(mesh, &poses);
                crate::skin::skin_cpu_with_weights(mesh, &palette, &weights)
            });
        let placed = |p: [f32; 3]| mesh.transform.transform_point(p);
        match skinned {
            Some(vertices) => positions.extend(vertices.into_iter().map(placed)),
            None => positions.extend(
                mesh.vertex_data
                    .as_chunks::<11>()
                    .0
                    .iter()
                    .map(|chunk| placed([chunk[0], chunk[1], chunk[2]])),
            ),
        }
    }
    frame(
        unity_render_core::model::trimmed_bounds(positions.into_iter()),
        aspect,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_scene_frames_to_the_origin() {
        let scene = unity_render_core::model::RenderScene::default();
        let cam = frame_scene_at(&scene, 0.0, 16.0 / 9.0);
        // A scene with no geometry still produces a finite, sane camera rather than panicking.
        assert!(cam.distance.is_finite());
        assert!(cam.target.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn framing_is_aspect_aware() {
        let mut scene = unity_render_core::model::RenderScene::default();
        scene.meshes.push(unity_render_core::model::RenderMesh {
            vertex_data: {
                let mut verts = vec![0.0_f32; 11 * 8];
                verts[0] = -4.0; // first vertex sits far off-centre on the wide axis
                verts
            },
            ..Default::default()
        });
        let wide = frame_scene_at(&scene, 0.0, 16.0 / 9.0);
        let narrow = frame_scene_at(&scene, 0.0, 9.0 / 16.0);
        assert!(
            narrow.distance > wide.distance,
            "narrow view must back off further"
        );
    }
}
