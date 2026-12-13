//! The GPU-free core of `unity-render`.
//!
//! This crate turns any Unity input — a UnityFS bundle (`.bundle` / `.assets` / `.vrca`), a
//! `.unitypackage` archive, a `.unity` scene, or a whole Unity project — into one [`RenderScene`]:
//! the drawable meshes with their vertices, submeshes and materials, the bone hierarchy, the
//! animation clips and the camera framing. Nothing here touches a GPU, so the loaders, the
//! animation evaluation, the skinning maths and the camera all run and are tested without one.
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
//! - [`anim`] — evaluating animation-clip curves into bone transforms at a time `t`.
//! - [`skin`] — the bone palette (`inverse bind pose × bone matrix`) and the skinned vertex output.
//! - [`camera`] — the orbit camera, its view-projection matrix and the scene framing.

pub mod anim;
pub mod camera;
pub mod culling;
pub mod load;
pub mod math;
pub mod model;
pub mod primitives;
pub mod skin;
pub mod ugui;
pub mod ui;

pub use camera::{CameraPreset, View};
pub use culling::{BoundingSphere, Frustum, LodSettings};
pub use math::Mat4;
pub use model::{
    Animation, Bone, Material, RenderLayer, RenderMesh, RenderScene, SubMesh, Texture,
};
pub use primitives::Primitive;
pub use ugui::{
    CanvasGroupData, CanvasRenderMode, CanvasScalerConfig, GlyphAtlas, RectTransformData,
    ResolvedNode, ScreenMatchMode, UguiCanvas, UguiEvent, UguiFillMethod, UguiFont, UguiGraphic,
    UguiGridLayout, UguiImage, UguiImageType, UguiInteractionState, UguiLayout, UguiLayoutElement,
    UguiLayoutGroup, UguiLinearLayout, UguiMask, UguiNode, UguiRawImage, UguiScene, UguiSelectable,
    UguiSelectableKind, UguiSprite, UguiText, UguiTextAlignment, UiScaleMode,
};
pub use ui::{UiDrawCommand, UiDrawList, UiTexture, UiVertex};
