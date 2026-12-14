//! `MeshRenderer` (23), `SkinnedMeshRenderer` (137) and `MeshFilter` (33).

use super::ids;
use crate::fields::{
    f32s_val, get_bool, get_f32s, get_model, get_models, i, models_val, opt_i32, opt_model, Model,
    Residual,
};
use crate::math::Vec4;
use crate::object::Class;
use crate::types::{opt_pptr, Aabb, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `MeshRenderer` or `SkinnedMeshRenderer`. Skinned-only fields are `None` /
/// empty for plain mesh renderers.
#[derive(Clone, Debug, PartialEq)]
pub struct Renderer {
    /// The Unity class id this value was read from (23 or 137).
    pub class_id: i32,
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Materials`: one `PPtr<Material>` per sub-mesh slot.
    pub materials: Vec<PPtr>,
    /// `m_Mesh` (skinned renderers only; plain ones take it from their `MeshFilter`).
    pub mesh: Option<PPtr>,
    /// `m_Bones`: one `PPtr<Transform>` per bind pose.
    pub bones: Vec<PPtr>,
    /// `m_RootBone`.
    pub root_bone: Option<PPtr>,
    /// `m_BlendShapeWeights`: one weight per blend-shape channel of the mesh
    /// (0 = no influence, 100 = the channel frame's full weight), in channel
    /// order. Empty for plain mesh renderers and when the serialized form
    /// does not carry it.
    pub blend_shape_weights: Vec<f32>,
    /// `m_AABB`.
    pub aabb: Option<Aabb>,
    /// `m_LightmapIndex`: index into `LightmapSettings`' `m_Lightmaps` array, or `None` when the
    /// serialized form does not carry it (the editor YAML form). Unity writes `-1` (signed) or
    /// `65535` (the unsigned sentinel) for "not lightmapped"; see [`Renderer::lightmap_index`].
    pub lightmap_index_raw: Option<i32>,
    /// `m_LightmapScaleOffset`: `x, y` scale and `z, w` offset mapping the mesh's second UV set
    /// into its lightmap atlas page.
    pub lightmap_scale_offset: Option<Vec4>,
    /// `m_RealtimeLightmapIndex`: the realtime-GI counterpart of `m_LightmapIndex`.
    pub realtime_lightmap_index_raw: Option<i32>,
    /// `m_RealtimeLightmapScaleOffset`: the realtime-GI counterpart of `m_LightmapScaleOffset`.
    pub realtime_lightmap_scale_offset: Option<Vec4>,
    /// Fields not modelled above.
    pub rest: Residual,
}

/// A typed `MeshFilter`.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshFilter {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Mesh`.
    pub mesh: PPtr,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Materials",
    "m_Mesh",
    "m_Bones",
    "m_RootBone",
    "m_BlendShapeWeights",
    "m_AABB",
    "m_LightmapIndex",
    "m_LightmapScaleOffset",
    "m_RealtimeLightmapIndex",
    "m_RealtimeLightmapScaleOffset",
];

/// The unsigned "not lightmapped" sentinel Unity serializes into `m_LightmapIndex` in some
/// forms (the signed form writes `-1`).
pub const NO_LIGHTMAP_INDEX: i32 = 65535;

impl Renderer {
    /// `true` for a `SkinnedMeshRenderer`.
    pub fn is_skinned(&self) -> bool {
        self.class_id == ids::SKINNED_MESH_RENDERER
    }

    /// The baked-lightmap atlas page this renderer samples, when it is lightmapped at all:
    /// `None` for a missing field, `-1`, or the [`NO_LIGHTMAP_INDEX`] sentinel.
    pub fn lightmap_index(&self) -> Option<usize> {
        valid_lightmap_index(self.lightmap_index_raw)
    }

    /// The realtime-GI lightmap page, under the same rules as [`Renderer::lightmap_index`].
    pub fn realtime_lightmap_index(&self) -> Option<usize> {
        valid_lightmap_index(self.realtime_lightmap_index_raw)
    }

    /// Read a renderer of class `class_id` (the id is not part of the field tree).
    pub fn from_val_with_class(v: &Val, class_id: i32) -> Result<Renderer> {
        Ok(Renderer {
            class_id,
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            materials: get_models(v, "m_Materials")?,
            mesh: opt_pptr(v, "m_Mesh")?,
            bones: if v.get("m_Bones").is_some() {
                get_models(v, "m_Bones")?
            } else {
                Vec::new()
            },
            root_bone: opt_pptr(v, "m_RootBone")?,
            blend_shape_weights: if v.get("m_BlendShapeWeights").is_some() {
                get_f32s(v, "m_BlendShapeWeights")?
            } else {
                Vec::new()
            },
            aabb: match v.get("m_AABB") {
                Some(a) => Some(Aabb::from_val(a)?),
                None => None,
            },
            lightmap_index_raw: opt_i32(v, "m_LightmapIndex")?,
            lightmap_scale_offset: opt_model(v, "m_LightmapScaleOffset")?,
            realtime_lightmap_index_raw: opt_i32(v, "m_RealtimeLightmapIndex")?,
            realtime_lightmap_scale_offset: opt_model(v, "m_RealtimeLightmapScaleOffset")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }
}

impl Model for Renderer {
    /// Reads as a `SkinnedMeshRenderer` when it has `m_Bones`, else as a `MeshRenderer`.
    fn from_val(v: &Val) -> Result<Renderer> {
        let class_id = if v.get("m_Bones").is_some() {
            ids::SKINNED_MESH_RENDERER
        } else {
            ids::MESH_RENDERER
        };
        Renderer::from_val_with_class(v, class_id)
    }

    fn to_val(&self) -> Val {
        let mut f = vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
            ("m_Materials", models_val(&self.materials)),
        ];
        if let Some(m) = &self.mesh {
            f.push(("m_Mesh", m.to_val()));
        }
        if self.is_skinned() {
            f.push(("m_Bones", models_val(&self.bones)));
        }
        if let Some(r) = &self.root_bone {
            f.push(("m_RootBone", r.to_val()));
        }
        if self.is_skinned() {
            f.push(("m_BlendShapeWeights", f32s_val(&self.blend_shape_weights)));
        }
        if let Some(a) = &self.aabb {
            f.push(("m_AABB", a.to_val()));
        }
        if let Some(n) = self.lightmap_index_raw {
            f.push(("m_LightmapIndex", i(n)));
        }
        if let Some(st) = &self.lightmap_scale_offset {
            f.push(("m_LightmapScaleOffset", st.to_val()));
        }
        if let Some(n) = self.realtime_lightmap_index_raw {
            f.push(("m_RealtimeLightmapIndex", i(n)));
        }
        if let Some(st) = &self.realtime_lightmap_scale_offset {
            f.push(("m_RealtimeLightmapScaleOffset", st.to_val()));
        }
        self.rest.assemble(f)
    }
}

impl Class for Renderer {
    const CLASS_ID: i32 = ids::MESH_RENDERER;

    fn accepts(class_id: i32) -> bool {
        class_id == ids::MESH_RENDERER || class_id == ids::SKINNED_MESH_RENDERER
    }
}

impl Model for MeshFilter {
    fn from_val(v: &Val) -> Result<MeshFilter> {
        Ok(MeshFilter {
            game_object: get_model(v, "m_GameObject")?,
            mesh: get_model(v, "m_Mesh")?,
            rest: Residual::split(v, &["m_GameObject", "m_Mesh"])?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Mesh", self.mesh.to_val()),
        ])
    }
}

impl Class for MeshFilter {
    const CLASS_ID: i32 = ids::MESH_FILTER;
}

/// A serialized lightmap index as an atlas-page number: `None` when absent or a "not
/// lightmapped" sentinel (`-1` signed, [`NO_LIGHTMAP_INDEX`] unsigned).
fn valid_lightmap_index(raw: Option<i32>) -> Option<usize> {
    match raw {
        Some(n) if n >= 0 && n != NO_LIGHTMAP_INDEX => Some(n as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn renderer_val(extra: Vec<(&str, Val)>) -> Val {
        let mut f = vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 7,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
            ("m_Materials", Val::Arr(Vec::new())),
        ];
        f.extend(extra);
        obj(f)
    }

    #[test]
    fn reads_the_lightmap_assignment() {
        let v = renderer_val(vec![
            ("m_LightmapIndex", i(2)),
            (
                "m_LightmapScaleOffset",
                Vec4::new(0.5, 0.25, 0.125, 0.75).to_val(),
            ),
            ("m_RealtimeLightmapIndex", i(0)),
            (
                "m_RealtimeLightmapScaleOffset",
                Vec4::new(1.0, 1.0, 0.0, 0.0).to_val(),
            ),
        ]);
        let r = Renderer::from_val(&v).expect("parse");
        assert_eq!(r.lightmap_index(), Some(2));
        let st = r.lightmap_scale_offset.expect("scale offset");
        assert_eq!((st.x, st.y, st.z, st.w), (0.5, 0.25, 0.125, 0.75));
        assert_eq!(r.realtime_lightmap_index(), Some(0));
        let back = Renderer::from_val(&r.to_val()).expect("re-parse");
        assert_eq!(back, r);
    }

    #[test]
    fn reads_blend_shape_weights() {
        let v = renderer_val(vec![
            ("m_Bones", Val::Arr(Vec::new())),
            (
                "m_BlendShapeWeights",
                Val::Arr(vec![Val::F32(0.0), Val::F32(55.5), Val::F32(100.0)]),
            ),
        ]);
        let r = Renderer::from_val(&v).expect("parse");
        assert!(r.is_skinned());
        assert_eq!(r.blend_shape_weights, vec![0.0, 55.5, 100.0]);
        let back = Renderer::from_val(&r.to_val()).expect("re-parse");
        assert_eq!(back, r);
        // Absent on a plain renderer: empty, and nothing is invented on write.
        let plain = Renderer::from_val(&renderer_val(Vec::new())).expect("parse");
        assert!(plain.blend_shape_weights.is_empty());
        assert!(plain.to_val().get("m_BlendShapeWeights").is_none());
    }

    #[test]
    fn missing_and_sentinel_indices_mean_not_lightmapped() {
        let r = Renderer::from_val(&renderer_val(Vec::new())).expect("parse");
        assert_eq!(r.lightmap_index(), None);
        assert_eq!(r.lightmap_scale_offset, None);
        for raw in [-1, NO_LIGHTMAP_INDEX] {
            let v = renderer_val(vec![("m_LightmapIndex", i(raw))]);
            let r = Renderer::from_val(&v).expect("parse");
            assert_eq!(r.lightmap_index(), None, "raw {raw}");
            // The raw value still round-trips so a rewrite does not invent a different sentinel.
            assert_eq!(r.lightmap_index_raw, Some(raw));
        }
    }
}
