//! The wgpu renderer of `unity-render`.
//!
//! This crate draws a [`unity_render_core::model::RenderScene`] with textures, bone skinning,
//! animation and lighting, either to a window surface or to an offscreen PNG. It is the only crate
//! that touches a GPU; everything the scene means is decided in `unity-render-core`.
//!
//! # Adapters
//!
//! [`Renderer::new`] enumerates adapters across all backends and prefers a hardware one, falling
//! back to a CPU software adapter (Mesa's lavapipe, or SwiftShader) when no GPU is available, so the
//! renderer also works with the integrated graphics disabled or on a headless machine.
//!
//! # Modules
//!
//! - [`renderer`] — the wgpu device, the pipeline, the per-frame draw and the offscreen PNG path.
//! - [`shaders`] — the WGSL vertex and fragment shaders, embedded at compile time.

pub mod renderer;
pub mod shaders;

pub use renderer::Renderer;