//! `Mesh` (class 43): vertex data, index buffer, sub-meshes, blend shapes, bind pose.
//!
//! Decoding of the vertex/index bytes lives in [`super::mesh_data`].

use super::ids;
use super::mesh_shapes::BlendShapeData;
use crate::fields::{
    get_bool, get_bytes, get_i32, get_model, get_models, get_string, get_u32, get_u32s, i,
    models_val, obj, u, u32s_val, Model, Residual,
};
use crate::math::Mat4;
use crate::object::Class;
use crate::types::{Aabb, MinMaxAabb};
use anyhow::Result;
use unity_asset_io::Val;

/// `ChannelInfo`: where one vertex attribute lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelInfo {
    /// Stream the attribute is stored in.
    pub stream: u8,
    /// Byte offset inside one vertex of that stream.
    pub offset: u8,
    /// Component format (`VertexAttributeFormat`: 0 f32, 1 f16, 2 unorm8, ...).
    pub format: u8,
    /// Number of components (low 4 bits of the stored value).
    pub dimension: u8,
}

/// `VertexData`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VertexData {
    /// `m_VertexCount`.
    pub vertex_count: u32,
    /// `m_Channels`.
    pub channels: Vec<ChannelInfo>,
    /// `m_DataSize`: the interleaved stream bytes.
    pub data: Vec<u8>,
}

/// `SubMesh`.
#[derive(Clone, Debug, PartialEq)]
pub struct SubMesh {
    /// Byte offset of the first index in the index buffer.
    pub first_byte: u32,
    /// Number of indices.
    pub index_count: u32,
    /// Topology (0 triangles, 1 strip, 2 quads, 3 lines, 4 line strip, 5 points).
    pub topology: i32,
    /// Value added to every index.
    pub base_vertex: u32,
    /// First vertex used.
    pub first_vertex: u32,
    /// Number of vertices used.
    pub vertex_count: u32,
    /// Bounds of this sub-mesh.
    pub local_aabb: Aabb,
}

/// A typed `Mesh`.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    /// `m_Name`.
    pub name: String,
    /// `m_SubMeshes`.
    pub sub_meshes: Vec<SubMesh>,
    /// `m_Shapes`.
    pub shapes: BlendShapeData,
    /// `m_BindPose`.
    pub bind_pose: Vec<Mat4>,
    /// `m_BoneNameHashes`.
    pub bone_name_hashes: Vec<u32>,
    /// `m_RootBoneNameHash`.
    pub root_bone_name_hash: u32,
    /// `m_BonesAABB`.
    pub bones_aabb: Vec<MinMaxAabb>,
    /// `m_MeshCompression` (0 = uncompressed).
    pub mesh_compression: u8,
    /// `m_IsReadable`.
    pub is_readable: bool,
    /// `m_KeepVertices`.
    pub keep_vertices: bool,
    /// `m_KeepIndices`.
    pub keep_indices: bool,
    /// `m_IndexFormat` (0 = u16, 1 = u32).
    pub index_format: i32,
    /// `m_IndexBuffer`.
    pub index_buffer: Vec<u8>,
    /// `m_VertexData`.
    pub vertex_data: VertexData,
    /// `m_LocalAABB`.
    pub local_aabb: Aabb,
    /// Fields not modelled above (compressed mesh, collision meshes, ...).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_SubMeshes",
    "m_Shapes",
    "m_BindPose",
    "m_BoneNameHashes",
    "m_RootBoneNameHash",
    "m_BonesAABB",
    "m_MeshCompression",
    "m_IsReadable",
    "m_KeepVertices",
    "m_KeepIndices",
    "m_IndexFormat",
    "m_IndexBuffer",
    "m_VertexData",
    "m_LocalAABB",
];

impl Model for ChannelInfo {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(ChannelInfo {
            stream: get_u32(v, "stream")? as u8,
            offset: get_u32(v, "offset")? as u8,
            format: get_u32(v, "format")? as u8,
            dimension: get_u32(v, "dimension")? as u8,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("stream", u(self.stream)),
            ("offset", u(self.offset)),
            ("format", u(self.format)),
            ("dimension", u(self.dimension)),
        ])
    }
}

impl Model for VertexData {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(VertexData {
            vertex_count: get_u32(v, "m_VertexCount")?,
            channels: get_models(v, "m_Channels")?,
            data: get_bytes(v, "m_DataSize")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_VertexCount", u(self.vertex_count)),
            ("m_Channels", models_val(&self.channels)),
            ("m_DataSize", Val::Typeless(self.data.clone())),
        ])
    }
}

impl Model for SubMesh {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(SubMesh {
            first_byte: get_u32(v, "firstByte")?,
            index_count: get_u32(v, "indexCount")?,
            topology: get_i32(v, "topology")?,
            base_vertex: get_u32(v, "baseVertex")?,
            first_vertex: get_u32(v, "firstVertex")?,
            vertex_count: get_u32(v, "vertexCount")?,
            local_aabb: get_model(v, "localAABB")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("firstByte", u(self.first_byte)),
            ("indexCount", u(self.index_count)),
            ("topology", i(self.topology)),
            ("baseVertex", u(self.base_vertex)),
            ("firstVertex", u(self.first_vertex)),
            ("vertexCount", u(self.vertex_count)),
            ("localAABB", self.local_aabb.to_val()),
        ])
    }
}

impl Model for Mesh {
    fn from_val(v: &Val) -> Result<Self> {
        Ok(Mesh {
            name: get_string(v, "m_Name")?,
            sub_meshes: get_models(v, "m_SubMeshes")?,
            shapes: get_model(v, "m_Shapes")?,
            bind_pose: get_models(v, "m_BindPose")?,
            bone_name_hashes: get_u32s(v, "m_BoneNameHashes")?,
            root_bone_name_hash: get_u32(v, "m_RootBoneNameHash")?,
            bones_aabb: get_models(v, "m_BonesAABB")?,
            mesh_compression: get_u32(v, "m_MeshCompression")? as u8,
            is_readable: get_bool(v, "m_IsReadable")?,
            keep_vertices: get_bool(v, "m_KeepVertices")?,
            keep_indices: get_bool(v, "m_KeepIndices")?,
            index_format: get_i32(v, "m_IndexFormat")?,
            index_buffer: get_bytes(v, "m_IndexBuffer")?,
            vertex_data: get_model(v, "m_VertexData")?,
            local_aabb: get_model(v, "m_LocalAABB")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("m_Name", Val::Str(self.name.clone())),
            ("m_SubMeshes", models_val(&self.sub_meshes)),
            ("m_Shapes", self.shapes.to_val()),
            ("m_BindPose", models_val(&self.bind_pose)),
            ("m_BoneNameHashes", u32s_val(&self.bone_name_hashes)),
            ("m_RootBoneNameHash", u(self.root_bone_name_hash)),
            ("m_BonesAABB", models_val(&self.bones_aabb)),
            ("m_MeshCompression", u(self.mesh_compression)),
            ("m_IsReadable", Val::Bool(self.is_readable)),
            ("m_KeepVertices", Val::Bool(self.keep_vertices)),
            ("m_KeepIndices", Val::Bool(self.keep_indices)),
            ("m_IndexFormat", i(self.index_format)),
            ("m_IndexBuffer", Val::Bytes(self.index_buffer.clone())),
            ("m_VertexData", self.vertex_data.to_val()),
            ("m_LocalAABB", self.local_aabb.to_val()),
        ])
    }
}

impl Class for Mesh {
    const CLASS_ID: i32 = ids::MESH;
}
