//! One typed module per Unity class. Every class implements [`crate::Model`]
//! (`from_val` / `to_val`) and, where it maps to a single class id, [`crate::object::Class`].

pub mod animation_clip;
pub mod animation_curves;
pub mod animator;
pub mod avatar;
pub mod canvas;
pub mod cubemap;
pub mod curves;
pub mod font;
pub mod game_object;
pub mod humanoid;
pub mod light;
pub mod light_probes;
pub mod lightmap_settings;
pub mod line_renderer;
pub mod lod_group;
pub mod material;
pub mod mesh;
pub mod mesh_data;
pub mod mesh_shapes;
pub mod mono_behaviour;
pub mod mono_script;
pub mod particle_system;
pub mod post_process;
pub mod rect_transform;
pub mod reflection_probe;
pub mod render_settings;
pub mod renderer;
pub mod ribbon;
pub mod shader;
pub mod sprite;
pub mod sprite_renderer;
pub mod terrain;
pub mod texture;
pub mod trail_renderer;
pub mod transform;
pub mod ugui;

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
    /// `Cubemap`.
    pub const CUBEMAP: i32 = 89;
    /// `Avatar`.
    pub const AVATAR: i32 = 90;
    /// `AnimatorController`.
    pub const ANIMATOR_CONTROLLER: i32 = 91;
    /// `Animator`.
    pub const ANIMATOR: i32 = 95;
    /// `RenderSettings`.
    pub const RENDER_SETTINGS: i32 = 104;
    /// `Light`.
    pub const LIGHT: i32 = 108;
    /// `TrailRenderer`.
    pub const TRAIL_RENDERER: i32 = 96;
    /// `LineRenderer`.
    pub const LINE_RENDERER: i32 = 120;
    /// `ParticleSystem`.
    pub const PARTICLE_SYSTEM: i32 = 198;
    /// `ParticleSystemRenderer`.
    pub const PARTICLE_SYSTEM_RENDERER: i32 = 199;
    /// `LODGroup`.
    pub const LOD_GROUP: i32 = 205;
    /// `SpriteRenderer`.
    pub const SPRITE_RENDERER: i32 = 212;
    /// `MonoBehaviour`.
    pub const MONO_BEHAVIOUR: i32 = 114;
    /// `MonoScript`.
    pub const MONO_SCRIPT: i32 = 115;
    /// `Font`.
    pub const FONT: i32 = 128;
    /// `TerrainData`.
    pub const TERRAIN_DATA: i32 = 156;
    /// `LightmapSettings`.
    pub const LIGHTMAP_SETTINGS: i32 = 157;
    /// `SkinnedMeshRenderer`.
    pub const SKINNED_MESH_RENDERER: i32 = 137;
    /// `Sprite`.
    pub const SPRITE: i32 = 213;
    /// `ReflectionProbe`.
    pub const REFLECTION_PROBE: i32 = 215;
    /// `Terrain`.
    pub const TERRAIN: i32 = 218;
    /// `LightProbeGroup`.
    pub const LIGHT_PROBE_GROUP: i32 = 220;
    /// `CanvasRenderer`.
    pub const CANVAS_RENDERER: i32 = 222;
    /// `Canvas`.
    pub const CANVAS: i32 = 223;
    /// `RectTransform`.
    pub const RECT_TRANSFORM: i32 = 224;
    /// `CanvasGroup`.
    pub const CANVAS_GROUP: i32 = 225;
    /// `LightProbes`.
    pub const LIGHT_PROBES: i32 = 258;
    /// `TerrainLayer` (a hashed id; 195 is `NavMeshAgent`).
    pub const TERRAIN_LAYER: i32 = 1953259897;
}
