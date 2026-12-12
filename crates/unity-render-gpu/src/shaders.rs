//! The renderer's shaders: both the PBR shader and the lightweight Blinn-Phong shader.
//!
//! Both shaders expose the same entry points (`vs_static`, `vs_skinned`, `fs`) and bind-group
//! layout so switching between [`ShaderMode::Pbr`] and [`ShaderMode::Lite`] at runtime requires
//! no re-upload of scene buffers or bind groups.

/// Which fragment shading model the renderer uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShaderMode {
    /// Metallic-roughness PBR (GGX specular, normal map, mask map, HDR emission, shadows).
    #[default]
    Pbr,
    /// Lightweight Lambert + Blinn-Phong (base texture, tint, shadows — lowest GPU/CPU cost).
    Lite,
}

impl ShaderMode {
    /// Parse a shader mode name from CLI flags or configuration.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "pbr" | "standard" | "full" => Some(Self::Pbr),
            "lite" | "light" | "fast" | "simple" | "basic" => Some(Self::Lite),
            _ => None,
        }
    }

    /// Canonical short name for display and logging.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pbr => "pbr",
            Self::Lite => "lite",
        }
    }

    /// Flip between PBR and Lite.
    pub fn toggled(self) -> Self {
        match self {
            Self::Pbr => Self::Lite,
            Self::Lite => Self::Pbr,
        }
    }
}

/// The PBR shader source (`sample.wgsl`).
pub const PBR: &str = include_str!("sample.wgsl");

/// The lightweight Blinn-Phong shader source (`sample_lite.wgsl`).
pub const LITE: &str = include_str!("sample_lite.wgsl");

/// The foveated world composite shader (`foveate_composite.wgsl`).
pub const FOVEATE_COMPOSITE: &str = include_str!("foveate_composite.wgsl");

/// The native-resolution 2D UI overlay shader (`ui_2d.wgsl`).
pub const UI_2D: &str = include_str!("ui_2d.wgsl");

/// Legacy alias for the PBR shader source.
pub const SAMPLE: &str = PBR;

/// The vertex entry point for a mesh that is not skinned.
pub const STATIC_VERTEX: &str = "vs_static";

/// The vertex entry point for a mesh whose vertices carry bone indices and weights.
pub const SKINNED_VERTEX: &str = "vs_skinned";

/// The fragment entry point, shared by both vertex paths.
pub const FRAGMENT: &str = "fs";

/// Fullscreen triangle vertex entry point for foveated compositing.
pub const FOVEATE_VERTEX: &str = "vs_fullscreen";

/// Foveated colour+depth composite fragment entry point.
pub const FOVEATE_FRAGMENT: &str = "fs_composite";

/// 2D UI vertex entry point.
pub const UI_2D_VERTEX: &str = "vs_ui";

/// 2D UI fragment entry point.
pub const UI_2D_FRAGMENT: &str = "fs_ui";
