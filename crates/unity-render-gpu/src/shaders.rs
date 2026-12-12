//! The WGSL vertex and fragment shaders, embedded at compile time.
//!
//! The vertex shader skins the mesh with the bone palette and transforms it by the view-projection
//! matrix; the fragment shader samples the material's textures and shades the surface according to
//! its [`unity_render_core::model::Surface`] mode.

/// The vertex shader source.
pub const VERTEX: &str = include_str!("vertex.wgsl");

/// The fragment shader source.
pub const FRAGMENT: &str = include_str!("fragment.wgsl");