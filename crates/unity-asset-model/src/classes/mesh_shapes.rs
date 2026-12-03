//! Blend-shape data of a `Mesh` (`m_Shapes`).

use crate::fields::{
    f32s_val, get_bool, get_f32s, get_i32, get_model, get_models, get_string, get_u32, i,
    models_val, obj, u, Model,
};
use crate::math::Vec3;
use anyhow::Result;
use unity_asset_io::Val;

/// One delta vertex of a blend shape (`BlendShapeVertex`).
#[derive(Clone, Debug, PartialEq)]
pub struct BlendShapeVertex {
    /// Position delta.
    pub vertex: Vec3,
    /// Normal delta.
    pub normal: Vec3,
    /// Tangent delta.
    pub tangent: Vec3,
    /// Index of the mesh vertex this delta applies to.
    pub index: u32,
}

/// A range of delta vertices forming one frame (`MeshBlendShape`).
#[derive(Clone, Debug, PartialEq)]
pub struct MeshBlendShape {
    /// First delta vertex in [`BlendShapeData::vertices`].
    pub first_vertex: u32,
    /// Number of delta vertices.
    pub vertex_count: u32,
    /// Whether normal deltas are meaningful.
    pub has_normals: bool,
    /// Whether tangent deltas are meaningful.
    pub has_tangents: bool,
}

/// A named blend-shape channel made of frames (`MeshBlendShapeChannel`).
#[derive(Clone, Debug, PartialEq)]
pub struct MeshBlendShapeChannel {
    /// Channel name.
    pub name: String,
    /// Hash of the name.
    pub name_hash: u32,
    /// Index of the channel's first frame in [`BlendShapeData::shapes`].
    pub frame_index: i32,
    /// Number of frames.
    pub frame_count: i32,
}

/// `Mesh.m_Shapes`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlendShapeData {
    /// All delta vertices.
    pub vertices: Vec<BlendShapeVertex>,
    /// All frames.
    pub shapes: Vec<MeshBlendShape>,
    /// The named channels.
    pub channels: Vec<MeshBlendShapeChannel>,
    /// Full weight of each frame.
    pub full_weights: Vec<f32>,
}

impl Model for BlendShapeVertex {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(BlendShapeVertex {
            vertex: get_model(v, "vertex")?,
            normal: get_model(v, "normal")?,
            tangent: get_model(v, "tangent")?,
            index: get_u32(v, "index")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("vertex", self.vertex.to_val()),
            ("normal", self.normal.to_val()),
            ("tangent", self.tangent.to_val()),
            ("index", u(self.index)),
        ])
    }
}

impl Model for MeshBlendShape {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(MeshBlendShape {
            first_vertex: get_u32(v, "firstVertex")?,
            vertex_count: get_u32(v, "vertexCount")?,
            has_normals: get_bool(v, "hasNormals")?,
            has_tangents: get_bool(v, "hasTangents")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("firstVertex", u(self.first_vertex)),
            ("vertexCount", u(self.vertex_count)),
            ("hasNormals", Val::Bool(self.has_normals)),
            ("hasTangents", Val::Bool(self.has_tangents)),
        ])
    }
}

impl Model for MeshBlendShapeChannel {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(MeshBlendShapeChannel {
            name: get_string(v, "name")?,
            name_hash: get_u32(v, "nameHash")?,
            frame_index: get_i32(v, "frameIndex")?,
            frame_count: get_i32(v, "frameCount")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("name", Val::Str(self.name.clone())),
            ("nameHash", u(self.name_hash)),
            ("frameIndex", i(self.frame_index)),
            ("frameCount", i(self.frame_count)),
        ])
    }
}

impl Model for BlendShapeData {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(BlendShapeData {
            vertices: get_models(v, "vertices")?,
            shapes: get_models(v, "shapes")?,
            channels: get_models(v, "channels")?,
            full_weights: get_f32s(v, "fullWeights")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("vertices", models_val(&self.vertices)),
            ("shapes", models_val(&self.shapes)),
            ("channels", models_val(&self.channels)),
            ("fullWeights", f32s_val(&self.full_weights)),
        ])
    }
}
