//! Upscaling interface (the `upscale` feature): the seam only, no model.
//!
//! Learned upscaling (DLSS-class) needs a trained model and, usually, a
//! vendor runtime; interpolation without learning was removed as not worth
//! its cost. This module therefore ships no inference and no interpolation.
//! It defines what a host — or a future in-tree model — plugs in:
//!
//! - [`UpscaleConfig`] / [`UpscaleQuality`]: how much smaller than the output
//!   the scene is rendered. The default is native resolution, so existing
//!   output is unchanged.
//! - [`Upscaler`]: the host-provided implementation. It receives the
//!   low-resolution colour (plus optional depth and motion vectors, jitter
//!   and exposure, the inputs temporal models expect) and writes the output
//!   texture.
//! - [`apply_upscale`]: dispatch with fallback. When upscaling is requested
//!   but no provider is present, the provider does not support the sizes, or
//!   it declines, the frame passes through at render resolution and a
//!   warning goes to stderr — silently dropping to native (or to a smaller
//!   image presented as-is) would hide the missing model.
//!
//! The renderer does not call this yet: wiring a provider into the frame
//! loop is the host's choice until a real model exists to ship.

use anyhow::Result;

/// Render-resolution fraction for one quality step. `Native` renders at the
/// output size (upscaling off); the others follow the usual DLSS/FSR-style
/// steps, as fractions of the output dimension per axis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum UpscaleQuality {
    /// Render at output resolution; no upscaling.
    #[default]
    Native,
    /// ~0.667x per axis.
    Quality,
    /// ~0.588x per axis.
    Balanced,
    /// 0.5x per axis.
    Performance,
    /// ~0.333x per axis.
    UltraPerformance,
    /// A host-chosen fraction in `(0.0, 1.0]`; values outside are clamped
    /// by [`UpscaleQuality::render_fraction`].
    Custom(f32),
}

impl UpscaleQuality {
    /// Fraction of the output dimension to render at, per axis.
    pub fn render_fraction(&self) -> f32 {
        match *self {
            UpscaleQuality::Native => 1.0,
            UpscaleQuality::Quality => 2.0 / 3.0,
            UpscaleQuality::Balanced => 0.588,
            UpscaleQuality::Performance => 0.5,
            UpscaleQuality::UltraPerformance => 1.0 / 3.0,
            UpscaleQuality::Custom(fraction) => fraction.clamp(0.05, 1.0),
        }
    }

    /// Whether this quality actually asks for upscaling.
    pub fn is_enabled(&self) -> bool {
        self.render_fraction() < 1.0
    }
}

/// Upscaling settings. The default is native resolution (off), so a build
/// or a host that never touches this renders exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UpscaleConfig {
    pub quality: UpscaleQuality,
}

impl UpscaleConfig {
    /// Whether upscaling is requested.
    pub fn is_enabled(&self) -> bool {
        self.quality.is_enabled()
    }

    /// Size to render the scene at for an `output_width` x `output_height`
    /// frame. Never zero, never larger than the output.
    pub fn render_size(&self, output_width: u32, output_height: u32) -> (u32, u32) {
        let fraction = self.quality.render_fraction();
        let scale = |dimension: u32| {
            ((dimension as f32 * fraction).ceil() as u32).clamp(1, dimension.max(1))
        };
        (scale(output_width), scale(output_height))
    }
}

/// One frame handed to an [`Upscaler`]. Textures are host/renderer-owned;
/// the provider reads `color` (and `depth` / `motion_vectors` when present)
/// and writes `output`. Sizes are the render size and the output size, so a
/// provider can validate them against the textures it was given.
pub struct UpscaleInputs<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    /// Low-resolution HDR colour, rendered at `input_size`.
    pub color: &'a wgpu::Texture,
    /// Low-resolution depth, when the renderer produced one.
    pub depth: Option<&'a wgpu::Texture>,
    /// Low-resolution motion vectors, when the renderer produced them.
    pub motion_vectors: Option<&'a wgpu::Texture>,
    /// Output texture at `output_size`; the provider writes it.
    pub output: &'a wgpu::Texture,
    pub input_size: (u32, u32),
    pub output_size: (u32, u32),
    /// Sub-pixel jitter applied to this frame's projection, in pixels.
    pub jitter: [f32; 2],
    /// Exposure scale applied before tone mapping.
    pub exposure: f32,
    /// Monotonic frame counter, for temporal history bookkeeping.
    pub frame_index: u64,
    /// Drop temporal history (camera cut, resize, scene change).
    pub reset_history: bool,
}

/// A host- or model-provided upscaler. Implementations own their model and
/// runtime; this crate only defines the seam.
pub trait Upscaler {
    /// Provider name, for outcome reporting and warnings.
    fn name(&self) -> &str;

    /// Whether this provider can handle the given sizes. Checked before
    /// [`Upscaler::upscale`]; `false` falls back with a warning.
    fn supports(&self, _input_size: (u32, u32), _output_size: (u32, u32)) -> bool {
        true
    }

    /// Upscale one frame into `inputs.output`. Returning `Ok(false)`
    /// declines the frame (missing runtime, unsupported format, ...); the
    /// caller falls back to passthrough with a warning. Errors propagate.
    fn upscale(&mut self, inputs: &UpscaleInputs<'_>) -> Result<bool>;
}

/// Why a frame was not upscaled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassthroughReason {
    /// Upscaling was not requested (native quality). Not a fallback; no
    /// warning is printed.
    Disabled,
    /// Upscaling was requested but no provider was supplied.
    NoProvider,
    /// The provider does not support the requested sizes.
    Unsupported,
    /// The provider declined this frame.
    Declined,
}

/// Result of [`apply_upscale`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpscaleOutcome {
    /// The provider wrote the output texture.
    Applied { provider: String },
    /// Nothing was written; the caller presents the render-resolution
    /// frame as-is.
    Passthrough { reason: PassthroughReason },
}

/// Run `provider` for one frame when `config` requests upscaling.
///
/// Fallback always warns on stderr (except when upscaling is simply off):
/// a requested upscale that silently does not happen would otherwise look
/// like a quality or performance bug elsewhere.
pub fn apply_upscale(
    config: UpscaleConfig,
    provider: Option<&mut dyn Upscaler>,
    inputs: &UpscaleInputs<'_>,
) -> Result<UpscaleOutcome> {
    if !config.is_enabled() {
        return Ok(UpscaleOutcome::Passthrough {
            reason: PassthroughReason::Disabled,
        });
    }
    let Some(provider) = provider else {
        eprintln!(
            "warning: upscaling requested ({:?}) but no upscaler provider is \
             available; falling back to passthrough at render resolution",
            config.quality
        );
        return Ok(UpscaleOutcome::Passthrough {
            reason: PassthroughReason::NoProvider,
        });
    };
    if !provider.supports(inputs.input_size, inputs.output_size) {
        eprintln!(
            "warning: upscaler '{}' does not support {:?} -> {:?}; falling \
             back to passthrough at render resolution",
            provider.name(),
            inputs.input_size,
            inputs.output_size
        );
        return Ok(UpscaleOutcome::Passthrough {
            reason: PassthroughReason::Unsupported,
        });
    }
    if provider.upscale(inputs)? {
        Ok(UpscaleOutcome::Applied {
            provider: provider.name().to_string(),
        })
    } else {
        eprintln!(
            "warning: upscaler '{}' declined the frame; falling back to \
             passthrough at render resolution",
            provider.name()
        );
        Ok(UpscaleOutcome::Passthrough {
            reason: PassthroughReason::Declined,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_native_and_keeps_output_size() {
        let config = UpscaleConfig::default();
        assert!(!config.is_enabled());
        assert_eq!(config.render_size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn quality_steps_scale_the_render_size() {
        let quality = UpscaleConfig {
            quality: UpscaleQuality::Quality,
        };
        assert_eq!(quality.render_size(1920, 1080), (1280, 720));
        let performance = UpscaleConfig {
            quality: UpscaleQuality::Performance,
        };
        assert_eq!(performance.render_size(1920, 1080), (960, 540));
        // Never zero, never above the output.
        let tiny = UpscaleConfig {
            quality: UpscaleQuality::Custom(0.01),
        };
        assert_eq!(tiny.render_size(3, 3), (1, 1));
        let over = UpscaleConfig {
            quality: UpscaleQuality::Custom(2.0),
        };
        assert!(!over.is_enabled());
        assert_eq!(over.render_size(100, 50), (100, 50));
    }

    struct FakeUpscaler {
        supports: bool,
        applies: bool,
    }

    impl Upscaler for FakeUpscaler {
        fn name(&self) -> &str {
            "fake"
        }
        fn supports(&self, _input_size: (u32, u32), _output_size: (u32, u32)) -> bool {
            self.supports
        }
        fn upscale(&mut self, _inputs: &UpscaleInputs<'_>) -> Result<bool> {
            Ok(self.applies)
        }
    }

    /// Inputs need real wgpu objects; the dispatch logic under test never
    /// touches them (the fake provider ignores them), so build the smallest
    /// headless device the renderer itself would fall back to.
    fn inputs<'a>(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        texture: &'a wgpu::Texture,
    ) -> UpscaleInputs<'a> {
        UpscaleInputs {
            device,
            queue,
            color: texture,
            depth: None,
            motion_vectors: None,
            output: texture,
            input_size: (960, 540),
            output_size: (1920, 1080),
            jitter: [0.0, 0.0],
            exposure: 1.0,
            frame_index: 0,
            reset_history: true,
        }
    }

    fn headless() -> Option<(wgpu::Device, wgpu::Queue, wgpu::Texture)> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: true,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("upscale test"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Some((device, queue, texture))
    }

    #[test]
    fn dispatch_falls_back_without_a_provider() {
        let Some((device, queue, texture)) = headless() else {
            return;
        };
        let inputs = inputs(&device, &queue, &texture);
        // Disabled: passthrough, no provider needed.
        assert_eq!(
            apply_upscale(UpscaleConfig::default(), None, &inputs).unwrap(),
            UpscaleOutcome::Passthrough {
                reason: PassthroughReason::Disabled
            }
        );
        // Requested but no provider: passthrough fallback.
        let config = UpscaleConfig {
            quality: UpscaleQuality::Performance,
        };
        assert_eq!(
            apply_upscale(config, None, &inputs).unwrap(),
            UpscaleOutcome::Passthrough {
                reason: PassthroughReason::NoProvider
            }
        );
        // Provider applies.
        let mut fake = FakeUpscaler {
            supports: true,
            applies: true,
        };
        assert_eq!(
            apply_upscale(config, Some(&mut fake), &inputs).unwrap(),
            UpscaleOutcome::Applied {
                provider: "fake".to_string()
            }
        );
        // Provider declines / does not support: passthrough fallback.
        let mut declining = FakeUpscaler {
            supports: true,
            applies: false,
        };
        assert_eq!(
            apply_upscale(config, Some(&mut declining), &inputs).unwrap(),
            UpscaleOutcome::Passthrough {
                reason: PassthroughReason::Declined
            }
        );
        let mut unsupported = FakeUpscaler {
            supports: false,
            applies: true,
        };
        assert_eq!(
            apply_upscale(config, Some(&mut unsupported), &inputs).unwrap(),
            UpscaleOutcome::Passthrough {
                reason: PassthroughReason::Unsupported
            }
        );
    }
}
