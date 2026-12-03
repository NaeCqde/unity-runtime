//! One typed module per Unity class. Every class implements [`crate::Model`]
//! (`from_val` / `to_val`) and, where it maps to a single class id, [`crate::object::Class`].

pub mod animation_clip;
pub mod animation_curves;
pub mod animator;
pub mod avatar;
pub mod game_object;
pub mod material;
pub mod mesh;
pub mod mesh_data;
pub mod mesh_shapes;
pub mod mono_behaviour;
pub mod renderer;
pub mod shader;
pub mod texture;
pub mod transform;

/// Unity class ids used by the model layer.
pub mod ids {
    /// `GameObject`.
    pub const GAME_OBJECT: i32 = 1;
    /// `Transform`.
    pub const TRANSFORM: i32 = 4;
    /// `Material`.
    pub const MATERIAL: i32 = 21;
    /// `MeshRenderer`.
    pub const MESH_RENDERER: i32 = 23;
    /// `Texture2D`.
    pub const TEXTURE_2D: i32 = 28;
    /// `MeshFilter`.
    pub const MESH_FILTER: i32 = 33;
    /// `Mesh`.
    pub const MESH: i32 = 43;
    /// `Shader`.
    pub const SHADER: i32 = 48;
    /// `AnimationClip`.
    pub const ANIMATION_CLIP: i32 = 74;
    /// `Avatar`.
    pub const AVATAR: i32 = 90;
    /// `AnimatorController`.
    pub const ANIMATOR_CONTROLLER: i32 = 91;
    /// `Animator`.
    pub const ANIMATOR: i32 = 95;
    /// `MonoBehaviour`.
    pub const MONO_BEHAVIOUR: i32 = 114;
    /// `SkinnedMeshRenderer`.
    pub const SKINNED_MESH_RENDERER: i32 = 137;
    /// `RectTransform`.
    pub const RECT_TRANSFORM: i32 = 224;
}
