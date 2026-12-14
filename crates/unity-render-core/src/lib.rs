//! The GPU-free core of `unity-render`.
//!
//! This crate turns any Unity input — a UnityFS bundle (`.bundle` / `.assets` / `.vrca`), a
//! `.unitypackage` archive, a `.unity` scene, or a whole Unity project — into one [`RenderScene`]:
//! the drawable meshes with their vertices, submeshes and materials, the bone hierarchy, the
//! animation clips and the camera framing. Nothing here touches a GPU, so the loaders and the
//! camera all run and are tested without one. The per-frame evaluation (animation sampling,
//! skinning, uGUI layout/tessellation) lives in the `unity-scene` crate on top of this model.
//!
//! The [`unity-render-gpu`] crate consumes a [`RenderScene`] and draws it; the `unity-render`
//! binary loads an input and hands the scene to the renderer.
//!
//! # Memory
//!
//! The loaders extract only what is drawn and drop the `Bundle` / `SerializedFile` / archive bytes
//! behind them, so a loaded scene costs roughly the size of the meshes, textures and clips it
//! actually shows — not the size of the input file.
//!
//! # Modules
//!
//! - [`model`] — the [`RenderScene`] and its parts: [`RenderMesh`], [`SubMesh`], [`Material`],
//!   [`Texture`], [`Bone`], [`Animation`].
//! - [`math`] — column-major 4x4 matrix and quaternion helpers shared by the camera, skinning and
//!   the loaders.
//! - [`load`] — the input dispatch and the per-format loaders (bundle, unitypackage, scene, project).
//! - [`camera`] — the orbit camera, its view-projection matrix and the scene framing.

pub mod camera;
pub mod culling;
#[cfg(feature = "hidden-mesh-close")]
pub mod lightweight;
pub mod load;
pub mod math;
pub mod model;
pub mod precision;
pub mod primitives;
pub mod ugui;
pub mod ui;
#[cfg(feature = "world")]
pub mod world;

pub use camera::{CameraPreset, View};
pub use culling::{BoundingSphere, Frustum, LodSettings};
pub use math::Mat4;
pub use model::{
    Animation, BlendFactor, BlendOp, BlendShape, BlendShapeDelta, BlendShapeFrame, BlendShapeKey,
    BlendShapeTrack, BlendState, Bone, BoneTrack, CullMode, CurveKey, DepthCompare,
    LightmapAssignment, LodAssignment, Material, MaterialProperty, MaterialPropertyValue,
    MuscleTrack, PassRenderState, RealShaderPass, RenderLayer, RenderMesh, RenderScene,
    ShaderFamily, SubMesh, Texture,
};
pub use precision::{Precision, PrecisionSettings};
pub use primitives::Primitive;
// The canvas data model stays here (the loaded scene owns it); the per-frame evaluation over it —
// layout solving, tessellation, hit-testing, glyph atlases — lives in the `unity-scene` crate, which
// re-exports these names so callers can import the whole uGUI surface from one place.
pub use ugui::*;
pub use ui::{UiDrawCommand, UiDrawList, UiTexture, UiVertex};
