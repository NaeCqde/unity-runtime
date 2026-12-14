//! VR display paths for headsets reached as an external display (the `vr` feature).
//!
//! A DP-input headset plugged into an Android phone (USB-C DisplayPort Alt Mode)
//! shows up, without root, as an ordinary external display: the host app owns a
//! surface on it and can draw into that surface. What rootless Android does *not*
//! give is a VR direct mode — lens distortion, reprojection and tracking come
//! from an OpenXR runtime for that headset, when one exists. This module is the
//! seam between the two:
//!
//! - [`VrDisplayMode::OpenXrRuntime`]: a runtime is available; the host submits
//!   per-eye views through it (swapchain textures are host-owned, drawn with
//!   [`Renderer::draw_into`]) and the runtime owns distortion/tracking.
//! - [`VrDisplayMode::ExternalDisplaySideBySide`]: no runtime; both eyes are
//!   drawn side by side straight into the external display's surface texture
//!   with [`Renderer::draw_stereo_side_by_side`]. Distortion correction is then
//!   the host's later stage ([`DistortionCorrection::HostProvided`]) or absent.
//!
//! Selecting the fallback always warns on stderr: silently degrading from a
//! runtime to a plain external display would hide missing tracking/distortion.

use anyhow::{bail, Result};
use unity_render_core::camera::View;

use crate::renderer::{GpuScene, Renderer};

/// How a headset frame reaches the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VrDisplayMode {
    /// An OpenXR runtime for the headset is available: host submits per-eye
    /// swapchain textures through it; distortion, reprojection and tracking
    /// are the runtime's job.
    OpenXrRuntime,
    /// No runtime: draw both eyes side by side into the external display's
    /// surface texture. Works rootless wherever the headset enumerates as an
    /// external display (e.g. Android + USB-C DP Alt Mode).
    ExternalDisplaySideBySide,
}

/// Who applies lens distortion correction on the external-display path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DistortionCorrection {
    /// No correction: the side-by-side image is presented as drawn.
    #[default]
    None,
    /// The host applies its own distortion pass after
    /// [`Renderer::draw_stereo_side_by_side`] (e.g. sampling the result with a
    /// headset-specific warp). This crate only leaves the seam.
    HostProvided,
}

/// Host probe for an OpenXR runtime. The host owns runtime discovery (loader,
/// broker, vendor SDK); this crate only asks whether one is usable.
pub trait VrRuntimeProbe {
    /// Whether an OpenXR runtime for the connected headset is available.
    fn openxr_runtime_available(&self) -> bool;
}

impl VrRuntimeProbe for bool {
    fn openxr_runtime_available(&self) -> bool {
        *self
    }
}

/// Pick the display mode for a headset. Falling back to the external-display
/// path (no OpenXR runtime: no direct mode, no tracking, distortion left to
/// the host) always warns on stderr.
pub fn select_vr_display_mode(probe: &dyn VrRuntimeProbe) -> VrDisplayMode {
    if probe.openxr_runtime_available() {
        VrDisplayMode::OpenXrRuntime
    } else {
        eprintln!(
            "warning: no OpenXR runtime for the headset; falling back to \
             external-display side-by-side rendering (no direct mode, no \
             tracking, distortion correction is the host's responsibility)"
        );
        VrDisplayMode::ExternalDisplaySideBySide
    }
}

/// One eye's rectangle inside a side-by-side frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EyeViewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Left/right eye viewports for a side-by-side frame of `width` x `height`.
/// The left eye takes the left half; an odd width gives the extra column to
/// the right eye so the whole surface is covered.
pub fn side_by_side_viewports(width: u32, height: u32) -> [EyeViewport; 2] {
    let left_width = width / 2;
    [
        EyeViewport {
            x: 0,
            y: 0,
            width: left_width,
            height,
        },
        EyeViewport {
            x: left_width,
            y: 0,
            width: width - left_width,
            height,
        },
    ]
}

/// Options for [`Renderer::draw_stereo_side_by_side`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExternalDisplayVrConfig {
    /// Distortion handling after the side-by-side draw. Recorded here so the
    /// host's choice travels with the frame setup; the draw itself is the
    /// same either way.
    pub distortion: DistortionCorrection,
}

impl Renderer {
    /// Draw a stereo pair side by side into `target`, the external display's
    /// surface texture (left eye in the left half, right eye in the right).
    ///
    /// `target` must have `COPY_DST` usage and `format` must be its format;
    /// each eye is rendered to a same-format intermediate and copied into its
    /// half, so foveation and the UI layers behave exactly as in
    /// [`Renderer::draw_into`]. The host presents the surface afterwards and
    /// applies distortion itself when
    /// [`ExternalDisplayVrConfig::distortion`] is
    /// [`DistortionCorrection::HostProvided`].
    #[allow(clippy::too_many_arguments)]
    pub fn draw_stereo_side_by_side(
        &self,
        scene: &GpuScene,
        views: &[View; 2],
        target: &wgpu::Texture,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        config: ExternalDisplayVrConfig,
    ) -> Result<()> {
        if width < 2 || height == 0 {
            bail!("the side-by-side frame size is too small");
        }
        let _ = config;
        for (view, viewport) in views.iter().zip(side_by_side_viewports(width, height)) {
            let eye = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("vr external-display eye"),
                size: wgpu::Extent3d {
                    width: viewport.width,
                    height: viewport.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let eye_view = eye.create_view(&wgpu::TextureViewDescriptor::default());
            let (_depth, depth_view) = self.depth_texture(viewport.width, viewport.height);
            self.draw_into(
                scene,
                view,
                &eye_view,
                format,
                &depth_view,
                viewport.width,
                viewport.height,
            )?;
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("vr external-display copy"),
                });
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &eye,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: target,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: viewport.x,
                        y: viewport.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: viewport.width,
                    height: viewport.height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit([encoder.finish()]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_available_selects_openxr() {
        assert_eq!(select_vr_display_mode(&true), VrDisplayMode::OpenXrRuntime);
    }

    #[test]
    fn no_runtime_falls_back_to_external_display() {
        assert_eq!(
            select_vr_display_mode(&false),
            VrDisplayMode::ExternalDisplaySideBySide
        );
    }

    #[test]
    fn viewports_split_even_width() {
        let [left, right] = side_by_side_viewports(4000, 2040);
        assert_eq!(
            left,
            EyeViewport {
                x: 0,
                y: 0,
                width: 2000,
                height: 2040
            }
        );
        assert_eq!(
            right,
            EyeViewport {
                x: 2000,
                y: 0,
                width: 2000,
                height: 2040
            }
        );
    }

    #[test]
    fn viewports_cover_odd_width() {
        let [left, right] = side_by_side_viewports(1921, 1080);
        assert_eq!(left.width + right.width, 1921);
        assert_eq!(right.x, left.width);
    }
}
