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
//! - [`real_shaders`] — the real-shader path: a Unity program's SPIR-V transpiled to WGSL
//!   (the `real-shaders` feature), the per-material route decision and its fallback.
//! - `real_draw` — the renderer wiring of that path: pipelines, bind groups and
//!   uniform filling for converted programs, inside [`Renderer`].

#[cfg(feature = "directml")]
pub mod directml;
#[cfg(feature = "external-sources")]
pub mod external_source;
pub mod gpu_devices;
#[cfg(feature = "hidden-mesh-close-gpu")]
pub mod hidden_mesh;
#[cfg(feature = "matmul-gpu")]
pub mod matmul;
#[cfg(any(feature = "tensor", feature = "radeon", feature = "directml"))]
pub mod matrix_engine;
#[cfg(feature = "multi-view")]
pub mod multi_view;
#[cfg(feature = "npu")]
pub mod npu;
#[cfg(feature = "radeon")]
pub mod radeon;
pub(crate) mod real_draw;
pub mod real_shaders;
pub mod renderer;
pub mod shaders;
#[cfg(feature = "tensor")]
pub mod tensor;
#[cfg(feature = "upscale")]
pub mod upscale;
#[cfg(feature = "vr")]
pub mod vr_display;

#[cfg(feature = "directml")]
pub use directml::DirectMLMatmulProvider;
#[cfg(feature = "external-sources")]
pub use external_source::{
    BrowserInputEvent, ExternalFrame, ExternalFrameOutcome, ExternalFrameSource,
    ExternalPixelFormat, ExternalSourceConfig, ExternalSourceKind, ExternalSourceRegistry,
};
pub use gpu_devices::{
    dual_adapter_indices, dual_preset_weight, list_gpu_adapters, resolve_adapter_index,
    select_adapter_index, split_ranges, GpuAdapterInfo, GpuDeviceKind, GpuDeviceSelector,
    DUAL_PRESET_DGPU_WEIGHT, DUAL_PRESET_IGPU_WEIGHT,
};
#[cfg(feature = "hidden-mesh-close-gpu")]
pub use hidden_mesh::{
    close_hidden_mesh_with_backend, close_hidden_mesh_with_devices,
    close_hidden_mesh_with_weighted_devices, HiddenMeshBackend, HiddenMeshBackendOutcome,
    CPU_BACKEND_COMPILED, GPU_BACKEND_COMPILED,
};
#[cfg(feature = "matmul-gpu")]
pub use matmul::GpuMatmulProvider;
#[cfg(any(feature = "tensor", feature = "radeon", feature = "directml"))]
pub use matrix_engine::{MatrixBackend, MatrixEngineProvider};
#[cfg(feature = "multi-view")]
pub use multi_view::{
    CaptureFormat, CapturedFrame, FrameSink, MultiViewConfig, MultiViewOutcome, MultiViewSkip,
    ViewOutput,
};
#[cfg(feature = "npu")]
pub use npu::NpuMatmulProvider;
#[cfg(feature = "radeon")]
pub use radeon::RadeonMatmulProvider;
pub use real_shaders::{
    classify_skinning, convert_spirv_to_wgsl, decide_route, merge_stage_conversions, BonePalette,
    ConvertedShader, RealShaderError, RouteDecision, ShaderRoute, SkinningCompat,
};
#[cfg(feature = "vr")]
pub use renderer::FoveationConfig;
pub use renderer::{FrameStats, Renderer, SkinningMode};
pub use shaders::{QualityTier, ShaderMode, REPRODUCTION_ENABLED};
#[cfg(feature = "tensor")]
pub use tensor::TensorMatmulProvider;
#[cfg(feature = "upscale")]
pub use upscale::{
    apply_upscale, PassthroughReason, UpscaleConfig, UpscaleInputs, UpscaleOutcome, UpscaleQuality,
    Upscaler,
};
#[cfg(feature = "vr")]
pub use vr_display::{
    select_vr_display_mode, side_by_side_viewports, DistortionCorrection, ExternalDisplayVrConfig,
    EyeViewport, VrDisplayMode, VrRuntimeProbe,
};
/// The wgpu version this renderer was built against, re-exported so an application can name the
/// surface types ([`wgpu::Surface`], [`wgpu::SurfaceConfiguration`]) and the frame format without
/// depending on a possibly different wgpu of its own.
pub use wgpu;
