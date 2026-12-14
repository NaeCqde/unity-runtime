//! Layouts of the prefab-member classes (see [`super::specs`] for the sources).

use super::Def::{Float, Int, Null, Str, Zero3};
use super::Field::{self, Const, Folded, Header, Make, Or, Src, Sub};
use unity_asset_io::Val;

/// Built-in tag ids (`m_Tag`) and their names; custom tags need the project's TagManager.
const TAGS: [&str; 7] = [
    "Untagged",
    "Respawn",
    "Finish",
    "EditorOnly",
    "MainCamera",
    "Player",
    "GameController",
];

fn tag_string(v: &Val) -> Val {
    let name = v
        .get("m_Tag")
        .and_then(Val::as_i64)
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| TAGS.get(i))
        .copied()
        .unwrap_or("Untagged");
    Val::Str(name.to_owned())
}

/// `GameObject` (1), `serializedVersion: 6`. The runtime `m_Tag` index becomes `m_TagString`.
pub const GAME_OBJECT: &[Field] = &[
    Header,
    Const("serializedVersion", Int(6)),
    Src("m_Component"),
    Src("m_Layer"),
    Src("m_Name"),
    Make("m_TagString", tag_string),
    Folded("m_Tag"),
    Or("m_Icon", Null),
    Or("m_NavMeshLayer", Int(0)),
    Or("m_StaticEditorFlags", Int(0)),
    Src("m_IsActive"),
];

/// `Transform` (4), `serializedVersion: 2`.
pub const TRANSFORM: &[Field] = &[
    Header,
    Src("m_GameObject"),
    Const("serializedVersion", Int(2)),
    Src("m_LocalRotation"),
    Src("m_LocalPosition"),
    Src("m_LocalScale"),
    Or("m_ConstrainProportionsScale", Int(0)),
    Src("m_Children"),
    Src("m_Father"),
    Or("m_LocalEulerAnglesHint", Zero3),
];

const STATIC_BATCH: &[Field] = &[Src("firstSubMesh"), Src("subMeshCount")];

/// The renderer block shared by MeshRenderer and SkinnedMeshRenderer, then `$tail`.
macro_rules! renderer_layout {
    ($($tail:expr),* $(,)?) => {
        &[
            Header,
            Src("m_GameObject"),
            Src("m_Enabled"),
            Src("m_CastShadows"),
            Src("m_ReceiveShadows"),
            Src("m_DynamicOccludee"),
            Src("m_StaticShadowCaster"),
            Src("m_MotionVectors"),
            Src("m_LightProbeUsage"),
            Src("m_ReflectionProbeUsage"),
            Src("m_RayTracingMode"),
            Src("m_RayTraceProcedural"),
            Src("m_RenderingLayerMask"),
            Src("m_RendererPriority"),
            Src("m_Materials"),
            Sub("m_StaticBatchInfo", STATIC_BATCH),
            Src("m_StaticBatchRoot"),
            Src("m_ProbeAnchor"),
            Src("m_LightProbeVolumeOverride"),
            Or("m_ScaleInLightmap", Int(1)),
            Or("m_ReceiveGI", Int(1)),
            Or("m_PreserveUVs", Int(0)),
            Or("m_IgnoreNormalsForChartDetection", Int(0)),
            Or("m_ImportantGI", Int(0)),
            Or("m_StitchLightmapSeams", Int(1)),
            Or("m_SelectedEditorRenderState", Int(3)),
            Or("m_MinimumChartSize", Int(4)),
            Or("m_AutoUVMaxDistance", Float(0.5)),
            Or("m_AutoUVMaxAngle", Float(89.0)),
            Or("m_LightmapParameters", Null),
            Src("m_SortingLayerID"),
            Src("m_SortingLayer"),
            Src("m_SortingOrder"),
            $($tail),*
        ]
    };
}

/// `SkinnedMeshRenderer` (137): the renderer block, then `serializedVersion: 2` and the
/// skinning fields (`refprefab.prefab`).
pub const SKINNED_MESH_RENDERER: &[Field] = renderer_layout![
    Const("serializedVersion", Int(2)),
    Src("m_Quality"),
    Src("m_UpdateWhenOffscreen"),
    Src("m_SkinnedMotionVectors"),
    Src("m_Mesh"),
    Src("m_Bones"),
    Src("m_BlendShapeWeights"),
    Src("m_RootBone"),
    Src("m_AABB"),
    Src("m_DirtyAABB"),
];

/// `MeshRenderer` (23): the renderer block and `m_AdditionalVertexStreams`.
pub const MESH_RENDERER: &[Field] = renderer_layout![Or("m_AdditionalVertexStreams", Null)];

/// `MeshFilter` (33).
pub const MESH_FILTER: &[Field] = &[Header, Src("m_GameObject"), Src("m_Mesh")];

/// `Animator` (95), `serializedVersion: 5`, first in the document (`refprefab.prefab`).
pub const ANIMATOR: &[Field] = &[
    Const("serializedVersion", Int(5)),
    Header,
    Src("m_GameObject"),
    Src("m_Enabled"),
    Src("m_Avatar"),
    Src("m_Controller"),
    Src("m_CullingMode"),
    Src("m_UpdateMode"),
    Src("m_ApplyRootMotion"),
    Src("m_LinearVelocityBlending"),
    Or("m_StabilizeFeet", Int(0)),
    Or("m_WarningMessage", Str("")),
    Src("m_HasTransformHierarchy"),
    Src("m_AllowConstantClipSamplingOptimization"),
    Src("m_KeepAnimatorStateOnDisable"),
    Src("m_WriteDefaultValuesOnDisable"),
];
