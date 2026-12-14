//! Generic multi-view output (the `multi-view` feature).
//!
//! One scene, any number of viewpoints, any number of destinations. Nothing
//! here knows what a destination *is*: each [`ViewOutput`] pairs an arbitrary
//! [`View`] (a headset eye, a desktop window, a fixed camera in a corner of
//! the world, a spectator angle) with an arbitrary target texture and/or a
//! [`FrameSink`]. Desktop + HMD showing different images (the VRChat-style
//! mirror) is one arrangement of this; a fixed camera whose frames a host
//! records is another. Saving itself is deliberately not implemented: the
//! sink is the outlet, and the host decides what a frame becomes (a PNG, a
//! video stream, a network feed).
//!
//! Opt-in by construction: [`MultiViewConfig`] defaults to a single output.
//! Extra outputs are drawn only when the host explicitly enables them with
//! [`MultiViewConfig::multiple`]; otherwise they are skipped with a warning
//! on stderr, so adding an output can never silently change what a frame
//! costs or where it goes. With the feature off, none of this code is in the
//! binary and existing single-view paths are untouched.

use anyhow::{bail, Result};
use unity_render_core::camera::View;

use crate::renderer::{GpuScene, Renderer};
use crate::shaders::QualityTier;

/// Pixel format a [`FrameSink`] capture is delivered in.
///
/// The default is RGBA8, exactly as before. `Rgba16Float` is the HDR
/// outlet: the frame is rendered into a linear RGBA16F intermediate (the
/// same format the post-processing HDR buffer uses) and handed over as
/// tightly packed half floats, so values above 1.0 survive for a host
/// encoder/stream. No encoding happens here either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureFormat {
    #[default]
    Rgba8,
    Rgba16Float,
}

impl CaptureFormat {
    pub fn bytes_per_pixel(self) -> u32 {
        match self {
            CaptureFormat::Rgba8 => 4,
            CaptureFormat::Rgba16Float => 8,
        }
    }
}

/// One rendered frame handed to a [`FrameSink`]: tightly packed pixels,
/// top row first, `width * height * bytes_per_pixel` bytes (4 for RGBA8,
/// 8 for RGBA16F half floats).
#[derive(Debug, Clone, Copy)]
pub struct CapturedFrame<'a> {
    /// The label of the output this frame came from (e.g. `"fixed-camera"`).
    pub label: &'a str,
    pub width: u32,
    pub height: u32,
    /// The format the pixels are in: an RGBA8 format by default, or
    /// `Rgba16Float` when the output asked for HDR capture. Other target
    /// formats are drawn but not captured (with a warning).
    pub format: wgpu::TextureFormat,
    pub pixels: &'a [u8],
}

/// The outlet a host receives frames through, e.g. to save a fixed camera's
/// view. Implementations own encoding and storage; this crate only renders
/// and hands over pixels. Called once per captured output per
/// [`Renderer::draw_multi_view`] call, after that output has been drawn.
pub trait FrameSink {
    fn on_frame(&mut self, frame: &CapturedFrame<'_>);
}

impl<F: FnMut(&CapturedFrame<'_>)> FrameSink for F {
    fn on_frame(&mut self, frame: &CapturedFrame<'_>) {
        self(frame);
    }
}

/// Whether more than one output may be drawn. The default is a single
/// output: the basic shape is one viewpoint to one destination, and drawing
/// to several is always an explicit choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MultiViewConfig {
    /// Draw every enabled output. When false, only the first enabled output
    /// is drawn and the rest are skipped with a stderr warning.
    pub additional_outputs: bool,
}

impl MultiViewConfig {
    /// One output only (the default).
    pub fn single() -> Self {
        Self::default()
    }

    /// Explicitly opt in to drawing every enabled output (desktop + HMD, a
    /// fixed camera beside the main view, ...).
    pub fn multiple() -> Self {
        Self {
            additional_outputs: true,
        }
    }
}

/// One viewpoint and where it goes: a target texture, a frame sink, or both.
///
/// A target-only output is a display (desktop window, HMD eye). A sink-only
/// output is a camera that exists only to be recorded or streamed. Both
/// together draw to the display and hand the same frame to the sink.
pub struct ViewOutput<'a> {
    /// Name for warnings and captured frames; also how outcomes report it.
    pub label: &'a str,
    /// The viewpoint: any [`View`], from any camera the host maintains.
    pub view: View,
    /// Destination texture and its format. The texture needs
    /// `RENDER_ATTACHMENT` usage, plus `COPY_DST` when a sink is attached
    /// (the frame is rendered to an intermediate, copied here, and read
    /// back for the sink).
    pub target: Option<(&'a wgpu::Texture, wgpu::TextureFormat)>,
    pub width: u32,
    pub height: u32,
    /// Per-view quality tier, overriding the renderer's for this output
    /// only (restored afterwards). `None` inherits. This is what lets a
    /// desktop preview run Low at a small size while the HMD view runs
    /// High, or a fixed camera record at its own resolution and tier.
    pub quality: Option<QualityTier>,
    /// Disabled outputs are skipped (reported, not warned about: turning an
    /// output off is a normal state, not a fallback).
    pub enabled: bool,
    /// Optional frame outlet. Capture needs an RGBA8 target format (or no
    /// target, in which case frames render in
    /// [`crate::renderer::OFFSCREEN_FORMAT`]), unless
    /// [`Self::capture_format`] asks for HDR.
    pub sink: Option<&'a mut dyn FrameSink>,
    /// Format sink captures are delivered in. Default RGBA8 (unchanged
    /// behaviour); `Rgba16Float` renders the capture into a linear HDR
    /// intermediate instead.
    pub capture_format: CaptureFormat,
}

impl<'a> ViewOutput<'a> {
    /// An output drawn to a target texture (a display).
    pub fn to_target(
        label: &'a str,
        view: View,
        target: &'a wgpu::Texture,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            label,
            view,
            target: Some((target, format)),
            width,
            height,
            quality: None,
            enabled: true,
            sink: None,
            capture_format: CaptureFormat::default(),
        }
    }

    /// An output that exists only for its sink (a fixed camera to record).
    pub fn to_sink(
        label: &'a str,
        view: View,
        width: u32,
        height: u32,
        sink: &'a mut dyn FrameSink,
    ) -> Self {
        Self {
            label,
            view,
            target: None,
            width,
            height,
            quality: None,
            enabled: true,
            sink: Some(sink),
            capture_format: CaptureFormat::default(),
        }
    }

    /// Also hand each frame to `sink` (drawn to the target as usual).
    pub fn with_sink(mut self, sink: &'a mut dyn FrameSink) -> Self {
        self.sink = Some(sink);
        self
    }

    /// Choose this view's resolution (independent of every other output).
    pub fn with_resolution(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Choose this view's quality tier (independent of every other output).
    pub fn with_quality(mut self, quality: QualityTier) -> Self {
        self.quality = Some(quality);
        self
    }

    /// Choose the sink capture format (default RGBA8; `Rgba16Float` for
    /// HDR frames with values above 1.0 preserved).
    pub fn with_capture_format(mut self, format: CaptureFormat) -> Self {
        self.capture_format = format;
        self
    }

    /// Mark this output disabled; it stays in the list but is not drawn.
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// Why an output was not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiViewSkip {
    /// `enabled` was false.
    Disabled,
    /// Extra output while [`MultiViewConfig::additional_outputs`] was off.
    AdditionalOutputsNotEnabled,
    /// Zero width or height.
    InvalidSize,
    /// Neither a target nor a sink: nowhere for the frame to go.
    NoDestination,
}

/// What one [`Renderer::draw_multi_view`] call did, by output label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MultiViewOutcome {
    pub drawn: Vec<String>,
    pub captured: Vec<String>,
    pub skipped: Vec<(String, MultiViewSkip)>,
}

/// Decide which outputs draw, in order. Pure, so the opt-in rule is testable
/// without a GPU: the first enabled, valid output always draws; further ones
/// only with `additional_outputs`.
fn plan(outputs: &[ViewOutput<'_>], config: MultiViewConfig) -> Vec<Result<(), MultiViewSkip>> {
    let mut drawn = 0usize;
    outputs
        .iter()
        .map(|output| {
            if !output.enabled {
                return Err(MultiViewSkip::Disabled);
            }
            if output.width == 0 || output.height == 0 {
                return Err(MultiViewSkip::InvalidSize);
            }
            if output.target.is_none() && output.sink.is_none() {
                return Err(MultiViewSkip::NoDestination);
            }
            if drawn >= 1 && !config.additional_outputs {
                return Err(MultiViewSkip::AdditionalOutputsNotEnabled);
            }
            drawn += 1;
            Ok(())
        })
        .collect()
}

fn capturable_bytes_per_pixel(format: wgpu::TextureFormat) -> Option<u32> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => Some(4),
        wgpu::TextureFormat::Rgba16Float => Some(8),
        _ => None,
    }
}

impl Renderer {
    /// Draw each output's viewpoint to its destination, in list order.
    ///
    /// The scene must already be prepared for this frame (as with
    /// [`Renderer::draw_into`]). Every output is independent: its own view,
    /// resolution and target, so a desktop window and an HMD eye can show
    /// different images at different sizes, and a fixed camera can sit in
    /// the same list feeding only a sink.
    ///
    /// Fallbacks always warn on stderr (stdout stays for normal output):
    /// extra outputs without [`MultiViewConfig::multiple`], invalid sizes,
    /// outputs with nowhere to go, and sinks whose target format cannot be
    /// captured as RGBA8 (drawn, just not captured).
    pub fn draw_multi_view(
        &self,
        scene: &GpuScene,
        outputs: &mut [ViewOutput<'_>],
        config: MultiViewConfig,
    ) -> Result<MultiViewOutcome> {
        if outputs.is_empty() {
            bail!("no view outputs to draw");
        }
        let planned = plan(outputs, config);
        let mut outcome = MultiViewOutcome::default();
        for (output, decision) in outputs.iter_mut().zip(planned) {
            if let Err(reason) = decision {
                match reason {
                    MultiViewSkip::Disabled => {}
                    MultiViewSkip::AdditionalOutputsNotEnabled => eprintln!(
                        "warning: multi-view output {:?} skipped: additional outputs \
                         are not enabled (MultiViewConfig::multiple opts in)",
                        output.label
                    ),
                    MultiViewSkip::InvalidSize => eprintln!(
                        "warning: multi-view output {:?} skipped: empty frame size {}x{}",
                        output.label, output.width, output.height
                    ),
                    MultiViewSkip::NoDestination => eprintln!(
                        "warning: multi-view output {:?} skipped: no target and no sink",
                        output.label
                    ),
                }
                outcome.skipped.push((output.label.to_string(), reason));
                continue;
            }
            self.draw_one_output(scene, output, &mut outcome)?;
            outcome.drawn.push(output.label.to_string());
        }
        Ok(outcome)
    }

    fn draw_one_output(
        &self,
        scene: &GpuScene,
        output: &mut ViewOutput<'_>,
        outcome: &mut MultiViewOutcome,
    ) -> Result<()> {
        let previous_quality = self.quality();
        if let Some(quality) = output.quality {
            self.set_quality(quality);
        }
        let result = self.draw_one_output_inner(scene, output, outcome);
        self.set_quality(previous_quality);
        result
    }

    fn draw_one_output_inner(
        &self,
        scene: &GpuScene,
        output: &mut ViewOutput<'_>,
        outcome: &mut MultiViewOutcome,
    ) -> Result<()> {
        let (width, height) = (output.width, output.height);
        let (_depth, depth_view) = self.depth_texture(width, height);
        match (output.target, output.sink.as_deref_mut()) {
            (Some((target, format)), None) => {
                let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
                self.draw_into(
                    scene,
                    &output.view,
                    &target_view,
                    format,
                    &depth_view,
                    width,
                    height,
                )
            }
            (target, Some(sink)) => {
                // Render to an intermediate so the same frame can be copied
                // to the target (when there is one) and read back for the
                // sink, without requiring COPY_SRC on the display texture.
                // HDR capture renders into a linear RGBA16F intermediate
                // (the post-processing HDR buffer format), whatever the
                // display target is; the display then gets its own draw
                // below when the formats differ. RGBA8 capture keeps the
                // historical behaviour exactly.
                let format = match output.capture_format {
                    CaptureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
                    CaptureFormat::Rgba8 => target
                        .map(|(_, format)| format)
                        .unwrap_or(crate::renderer::OFFSCREEN_FORMAT),
                };
                let intermediate = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("multi-view capture"),
                    size: wgpu::Extent3d {
                        width,
                        height,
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
                let intermediate_view =
                    intermediate.create_view(&wgpu::TextureViewDescriptor::default());
                self.draw_into(
                    scene,
                    &output.view,
                    &intermediate_view,
                    format,
                    &depth_view,
                    width,
                    height,
                )?;
                if let Some((target, _)) = target.filter(|_| target.map(|(_, f)| f) == Some(format))
                {
                    let mut encoder =
                        self.device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                label: Some("multi-view copy"),
                            });
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &intermediate,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: target,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                    );
                    self.queue.submit([encoder.finish()]);
                }
                if let Some((target, target_format)) = target.filter(|(_, f)| *f != format) {
                    // Capture format differs from the display (HDR capture
                    // beside an RGBA8 window, say): draw the display in
                    // its own format rather than copying across formats.
                    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
                    self.draw_into(
                        scene,
                        &output.view,
                        &target_view,
                        target_format,
                        &depth_view,
                        width,
                        height,
                    )?;
                }
                if let Some(bytes_per_pixel) = capturable_bytes_per_pixel(format) {
                    let pixels =
                        self.read_back_bytes(&intermediate, width, height, bytes_per_pixel)?;
                    sink.on_frame(&CapturedFrame {
                        label: output.label,
                        width,
                        height,
                        format,
                        pixels: &pixels,
                    });
                    outcome.captured.push(output.label.to_string());
                } else {
                    eprintln!(
                        "warning: multi-view output {:?} drawn but not captured: \
                         target format {format:?} is not capturable (RGBA8/RGBA16F)",
                        output.label
                    );
                }
                Ok(())
            }
            (None, None) => unreachable!("plan rejects outputs with no destination"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoopSink;
    impl FrameSink for NoopSink {
        fn on_frame(&mut self, _frame: &CapturedFrame<'_>) {}
    }

    fn view() -> View {
        View::from_view_projection([0.0, 0.0, 0.0], [0.0; 16])
    }

    fn sink_output<'a>(label: &'a str, sink: &'a mut dyn FrameSink) -> ViewOutput<'a> {
        ViewOutput::to_sink(label, view(), 64, 64, sink)
    }

    #[test]
    fn single_is_the_default_and_extras_are_skipped() {
        let (mut a, mut b) = (NoopSink, NoopSink);
        let outputs = vec![sink_output("desktop", &mut a), sink_output("hmd", &mut b)];
        let planned = plan(&outputs, MultiViewConfig::default());
        assert_eq!(planned[0], Ok(()));
        assert_eq!(planned[1], Err(MultiViewSkip::AdditionalOutputsNotEnabled));
    }

    #[test]
    fn multiple_opts_in_to_every_enabled_output() {
        let (mut a, mut b) = (NoopSink, NoopSink);
        let outputs = vec![
            sink_output("desktop", &mut a),
            sink_output("fixed-camera", &mut b),
        ];
        let planned = plan(&outputs, MultiViewConfig::multiple());
        assert_eq!(planned, vec![Ok(()), Ok(())]);
    }

    #[test]
    fn disabled_invalid_and_destinationless_outputs_skip() {
        let (mut a, mut b, mut c, mut d) = (NoopSink, NoopSink, NoopSink, NoopSink);
        let mut invalid = sink_output("invalid", &mut b);
        invalid.width = 0;
        let mut nowhere = sink_output("nowhere", &mut c);
        nowhere.sink = None;
        let outputs = vec![
            sink_output("off", &mut a).disabled(),
            invalid,
            nowhere,
            sink_output("main", &mut d),
        ];
        let planned = plan(&outputs, MultiViewConfig::multiple());
        assert_eq!(
            planned,
            vec![
                Err(MultiViewSkip::Disabled),
                Err(MultiViewSkip::InvalidSize),
                Err(MultiViewSkip::NoDestination),
                Ok(()),
            ]
        );
    }

    #[test]
    fn per_view_resolution_and_quality_are_independent() {
        let (mut a, mut b) = (NoopSink, NoopSink);
        let preview = sink_output("desktop-preview", &mut a)
            .with_resolution(640, 360)
            .with_quality(QualityTier::Low);
        let camera = sink_output("fixed-camera", &mut b)
            .with_resolution(1920, 1080)
            .with_quality(QualityTier::High);
        assert_eq!((preview.width, preview.height), (640, 360));
        assert_eq!(preview.quality, Some(QualityTier::Low));
        assert_eq!((camera.width, camera.height), (1920, 1080));
        assert_eq!(camera.quality, Some(QualityTier::High));
    }

    #[test]
    fn capture_format_defaults_to_rgba8_and_hdr_is_opt_in() {
        let (mut a, mut b) = (NoopSink, NoopSink);
        let plain = sink_output("plain", &mut a);
        assert_eq!(plain.capture_format, CaptureFormat::Rgba8);
        assert_eq!(plain.capture_format.bytes_per_pixel(), 4);
        let hdr = sink_output("hdr-camera", &mut b).with_capture_format(CaptureFormat::Rgba16Float);
        assert_eq!(hdr.capture_format, CaptureFormat::Rgba16Float);
        assert_eq!(hdr.capture_format.bytes_per_pixel(), 8);
        assert_eq!(
            capturable_bytes_per_pixel(wgpu::TextureFormat::Rgba16Float),
            Some(8)
        );
        assert_eq!(
            capturable_bytes_per_pixel(wgpu::TextureFormat::Bgra8Unorm),
            None
        );
    }

    #[test]
    fn closure_sink_receives_frames() {
        let mut seen = Vec::new();
        {
            let mut sink = |frame: &CapturedFrame<'_>| {
                seen.push((frame.label.to_string(), frame.pixels.len()));
            };
            sink.on_frame(&CapturedFrame {
                label: "fixed-camera",
                width: 2,
                height: 1,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                pixels: &[0; 8],
            });
        }
        assert_eq!(seen, vec![("fixed-camera".to_string(), 8)]);
    }
}
