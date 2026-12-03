//! The class layouts, in the key order of Unity 2022.3.22f1's own YAML output.
//!
//! Mesh: `refmesh.asset`; GameObject, Transform, SkinnedMeshRenderer, Animator:
//! `refprefab.prefab` (both Unity-authored). MeshRenderer and MeshFilter follow the same
//! renderer block (from Unity's field set, not from a reference file).

use super::objects::{
    ANIMATOR, GAME_OBJECT, MESH_FILTER, MESH_RENDERER, SKINNED_MESH_RENDERER, TRANSFORM,
};
use super::Def::{Int, Str};
use super::Field::{self, Const, Each, Header, Or, Src, Sub};

/// `Mesh` (class 43), `serializedVersion: 11`.
pub const MESH: &[Field] = &[
    Header,
    Src("m_Name"),
    Const("serializedVersion", Int(11)),
    Each("m_SubMeshes", SUB_MESH),
    Sub("m_Shapes", SHAPES),
    Src("m_BindPose"),
    Src("m_BoneNameHashes"),
    Src("m_RootBoneNameHash"),
    Src("m_BonesAABB"),
    Sub("m_VariableBoneCountWeights", &[Src("m_Data")]),
    Src("m_MeshCompression"),
    Src("m_IsReadable"),
    Src("m_KeepVertices"),
    Src("m_KeepIndices"),
    Src("m_IndexFormat"),
    Src("m_IndexBuffer"),
    Sub("m_VertexData", VERTEX_DATA),
    Src("m_CompressedMesh"),
    Src("m_LocalAABB"),
    Src("m_MeshUsageFlags"),
    Src("m_CookingOptions"),
    Src("m_BakedConvexCollisionMesh"),
    Src("m_BakedTriangleCollisionMesh"),
    Src("m_MeshMetrics[0]"),
    Src("m_MeshMetrics[1]"),
    Or("m_MeshOptimizationFlags", Int(1)),
    Sub("m_StreamData", STREAM_DATA),
];

/// `Mesh.m_SubMeshes[]`: the entry carries its own `serializedVersion: 2`.
const SUB_MESH: &[Field] = &[
    Const("serializedVersion", Int(2)),
    Src("firstByte"),
    Src("indexCount"),
    Src("topology"),
    Src("baseVertex"),
    Src("firstVertex"),
    Src("vertexCount"),
    Src("localAABB"),
];

const SHAPES: &[Field] = &[
    Src("vertices"),
    Src("shapes"),
    Src("channels"),
    Src("fullWeights"),
];

/// `VertexData`: `m_DataSize` is `TypelessData`, written as size + `_typelessdata`.
const VERTEX_DATA: &[Field] = &[
    Const("serializedVersion", Int(3)),
    Src("m_VertexCount"),
    Src("m_Channels"),
    Src("m_DataSize"),
];

const STREAM_DATA: &[Field] = &[
    Const("serializedVersion", Int(2)),
    Src("offset"),
    Src("size"),
    Or("path", Str("")),
];

/// The layout of `class_id`, when the exporter knows it.
pub(super) fn layout(class_id: i32) -> Option<&'static [Field]> {
    Some(match class_id {
        1 => GAME_OBJECT,
        4 => TRANSFORM,
        23 => MESH_RENDERER,
        33 => MESH_FILTER,
        43 => MESH,
        95 => ANIMATOR,
        137 => SKINNED_MESH_RENDERER,
        _ => return None,
    })
}
