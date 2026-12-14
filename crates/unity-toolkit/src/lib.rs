//! The embeddable desktop front end of `unity-toolkit render` (formerly `unity-render`): a window that draws a loaded scene.
//!
//! The binary is a thin layer over this library. A host program — a game, an editor, a tool with its
//! own UI — links this crate, loads a scene with `unity-render-core`, and either
//!
//! - calls [`run`] with [`Options`] to get the ready-made interactive window (WASD, orbit, pan,
//!   zoom and the three fullscreen modes), or
//! - drives `unity-render-gpu` itself and gets no bindings at all: the GPU crate never reads a key
//!   or a mouse event, so a host that builds its own frame loop has zero input handling to disable.
//!
//! When the window is used as a component rather than as an app, set [`Options::controls`] to
//! `false`: the window then opens, resizes, switches modes and draws, and leaves every key and
//! button to the host.

pub mod backend;

#[cfg(feature = "window")]
pub mod window;

pub use backend::{Backend, BackendConfig, BackendFeature, ResolvedBackend};
pub use unity_render_core::ugui::UguiScene;
pub use unity_render_core::ui::{UiDrawCommand, UiDrawList, UiTexture, UiVertex};
pub use unity_render_core::{CameraPreset, LodSettings, Precision, RenderLayer, RenderScene};
#[cfg(feature = "vr")]
pub use unity_render_gpu::FoveationConfig;
pub use unity_render_gpu::{FrameStats, QualityTier, ShaderMode, SkinningMode};
pub use unity_scene::ugui::{UguiEvent, UguiInteractionState};
#[cfg(feature = "window")]
pub use window::{
    run, run_with_custom_ui, run_with_ui, CustomUiHandler, Options, ScreenMode, UiContext,
    UiEventContext,
};
#[cfg(feature = "window")]
pub use winit::event::WindowEvent;
