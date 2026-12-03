//! `MeshRenderer` (23), `SkinnedMeshRenderer` (137) and `MeshFilter` (33).

use super::ids;
use crate::fields::{get_bool, get_model, get_models, models_val, Model, Residual};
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
    /// `m_AABB`.
    pub aabb: Option<Aabb>,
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
    "m_AABB",
];

impl Renderer {
    /// `true` for a `SkinnedMeshRenderer`.
    pub fn is_skinned(&self) -> bool {
        self.class_id == ids::SKINNED_MESH_RENDERER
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
            aabb: match v.get("m_AABB") {
                Some(a) => Some(Aabb::from_val(a)?),
                None => None,
            },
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
        if let Some(a) = &self.aabb {
            f.push(("m_AABB", a.to_val()));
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
