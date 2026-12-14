//! External frame sources: video and browser-view entry points (feature
//! `external-sources`).
//!
//! This is the seam only. No decoder and no WebView live here: the host
//! prepares each frame (decoded video, an offscreen browser render, a
//! camera, …) and hands it over as a texture-sized frame; the renderer
//! side binds that frame to a scene texture slot so a surface in the
//! scene shows it. Input for a browser view is coordinate-based
//! ([`BrowserInputEvent`]), matching the uGUI pointer API, so a VR ray,
//! touch, or network input can drive the same view.
//!
//! The feature is off by default and nothing here runs unless a source
//! is registered, so existing output is unchanged. When a registered
//! source cannot supply a frame (not ready, wrong size, declined), the
//! surface keeps its previous texture and a warning goes to stderr —
//! never stdout, which stays reserved for normal output.

use std::collections::HashMap;

/// Pixel layout of a host-supplied frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalPixelFormat {
    /// 8-bit RGBA, sRGB.
    Rgba8Srgb,
    /// 8-bit BGRA, sRGB (common from OS capture / WebView surfaces).
    Bgra8Srgb,
    /// 8-bit RGBA, linear.
    Rgba8Linear,
}

/// One frame handed over by the host. `pixels` is tightly packed rows
/// (`width * 4` bytes per row) unless `row_stride` says otherwise.
#[derive(Clone, Debug)]
pub struct ExternalFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub format: ExternalPixelFormat,
    pub row_stride: usize,
    pub pixels: &'a [u8],
    /// Monotonic frame counter from the host; lets the renderer skip
    /// re-uploading an unchanged frame.
    pub sequence: u64,
}

impl ExternalFrame<'_> {
    /// Whether the buffer is large enough for the declared geometry.
    pub fn is_well_formed(&self) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let row = self.width as usize * 4;
        if self.row_stride < row {
            return false;
        }
        let needed = self.row_stride * (self.height as usize - 1) + row;
        self.pixels.len() >= needed
    }
}

/// What kind of external source this is; only affects reporting and the
/// input surface (browser views accept pointer/key input, video does
/// not need it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalSourceKind {
    Video,
    BrowserView,
    Other,
}

/// Configuration for registering one external source on a scene texture
/// slot (the index materials reference, see
/// `unity_render_core::model::RenderScene::textures`).
#[derive(Clone, Debug)]
pub struct ExternalSourceConfig {
    pub kind: ExternalSourceKind,
    /// Scene texture slot this source feeds.
    pub texture_slot: usize,
    /// Expected frame size; frames of a different size are declined
    /// with a warning unless `allow_resize` is set.
    pub width: u32,
    pub height: u32,
    pub allow_resize: bool,
}

/// A host-implemented frame supplier: a video decoder, an offscreen
/// browser, a capture device, …
pub trait ExternalFrameSource {
    /// Provider name, for outcome reporting and warnings.
    fn name(&self) -> &str;
    fn kind(&self) -> ExternalSourceKind;
    /// The newest frame, if one is ready. `None` means "keep showing
    /// the previous frame" and is not an error.
    fn poll_frame(&mut self) -> Option<ExternalFrame<'_>>;
    /// Coordinate-based input, for browser views. Coordinates are
    /// normalized to the view (0..=1). Video sources ignore this.
    fn handle_input(&mut self, _event: BrowserInputEvent) {}
}

/// Pointer/key input for a browser view, in view-normalized
/// coordinates so any pointing device can drive it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrowserInputEvent {
    PointerMove {
        x: f32,
        y: f32,
    },
    PointerDown {
        x: f32,
        y: f32,
        button: u8,
    },
    PointerUp {
        x: f32,
        y: f32,
        button: u8,
    },
    Scroll {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
    },
    Key {
        code: u32,
        pressed: bool,
    },
    Text {
        codepoint: char,
    },
}

/// Outcome of polling one registered source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalFrameOutcome {
    /// A new frame was accepted for upload to the texture slot.
    Accepted { sequence: u64 },
    /// No new frame; the previous texture stays.
    Unchanged,
    /// A frame was offered but declined (malformed / wrong size);
    /// a warning was printed to stderr and the previous texture stays.
    Declined,
}

struct Registered {
    config: ExternalSourceConfig,
    last_sequence: Option<u64>,
    warned_decline: bool,
}

/// Registry of external sources feeding scene texture slots. The
/// renderer polls it per frame; accepted frames are uploaded by the
/// renderer's texture path (the host frame replaces the slot's image).
#[derive(Default)]
pub struct ExternalSourceRegistry {
    sources: HashMap<usize, Registered>,
}

impl ExternalSourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, config: ExternalSourceConfig) {
        self.sources.insert(
            config.texture_slot,
            Registered {
                config,
                last_sequence: None,
                warned_decline: false,
            },
        );
    }

    pub fn unregister(&mut self, texture_slot: usize) {
        self.sources.remove(&texture_slot);
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Poll one source and decide whether its frame is accepted.
    /// Declines warn on stderr (once per registration, to avoid
    /// flooding) and keep the previous texture.
    pub fn poll(
        &mut self,
        source: &mut dyn ExternalFrameSource,
        texture_slot: usize,
    ) -> ExternalFrameOutcome {
        let Some(reg) = self.sources.get_mut(&texture_slot) else {
            eprintln!(
                "warning: external source '{}' polled for unregistered texture slot {}; \
                 keeping previous texture",
                source.name(),
                texture_slot
            );
            return ExternalFrameOutcome::Declined;
        };
        let name = source.name().to_owned();
        let Some(frame) = source.poll_frame() else {
            return ExternalFrameOutcome::Unchanged;
        };
        if reg.last_sequence == Some(frame.sequence) {
            return ExternalFrameOutcome::Unchanged;
        }
        let size_ok = reg.config.allow_resize
            || (frame.width == reg.config.width && frame.height == reg.config.height);
        if !frame.is_well_formed() || !size_ok {
            if !reg.warned_decline {
                reg.warned_decline = true;
                eprintln!(
                    "warning: external source '{}' frame {}x{} declined for texture slot {} \
                     (expected {}x{}); keeping previous texture",
                    name,
                    frame.width,
                    frame.height,
                    texture_slot,
                    reg.config.width,
                    reg.config.height
                );
            }
            return ExternalFrameOutcome::Declined;
        }
        reg.last_sequence = Some(frame.sequence);
        ExternalFrameOutcome::Accepted {
            sequence: frame.sequence,
        }
    }

    /// Forward coordinate-based input to a browser-view source.
    pub fn dispatch_input(
        &self,
        source: &mut dyn ExternalFrameSource,
        texture_slot: usize,
        event: BrowserInputEvent,
    ) {
        match self.sources.get(&texture_slot) {
            Some(reg) if reg.config.kind == ExternalSourceKind::BrowserView => {
                source.handle_input(event);
            }
            Some(_) => {}
            None => {
                eprintln!(
                    "warning: browser input for unregistered texture slot {}; dropped",
                    texture_slot
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        frame: Option<(u32, u32, u64)>,
        pixels: Vec<u8>,
        inputs: usize,
    }

    impl ExternalFrameSource for FakeSource {
        fn name(&self) -> &str {
            "fake"
        }
        fn kind(&self) -> ExternalSourceKind {
            ExternalSourceKind::BrowserView
        }
        fn poll_frame(&mut self) -> Option<ExternalFrame<'_>> {
            let (width, height, sequence) = self.frame?;
            Some(ExternalFrame {
                width,
                height,
                format: ExternalPixelFormat::Rgba8Srgb,
                row_stride: width as usize * 4,
                pixels: &self.pixels,
                sequence,
            })
        }
        fn handle_input(&mut self, _event: BrowserInputEvent) {
            self.inputs += 1;
        }
    }

    fn registry() -> ExternalSourceRegistry {
        let mut r = ExternalSourceRegistry::new();
        r.register(ExternalSourceConfig {
            kind: ExternalSourceKind::BrowserView,
            texture_slot: 3,
            width: 2,
            height: 2,
            allow_resize: false,
        });
        r
    }

    #[test]
    fn accepts_new_frame_and_skips_same_sequence() {
        let mut r = registry();
        let mut src = FakeSource {
            frame: Some((2, 2, 1)),
            pixels: vec![0; 16],
            inputs: 0,
        };
        assert_eq!(
            r.poll(&mut src, 3),
            ExternalFrameOutcome::Accepted { sequence: 1 }
        );
        assert_eq!(r.poll(&mut src, 3), ExternalFrameOutcome::Unchanged);
        src.frame = None;
        assert_eq!(r.poll(&mut src, 3), ExternalFrameOutcome::Unchanged);
    }

    #[test]
    fn declines_wrong_size_and_malformed() {
        let mut r = registry();
        let mut src = FakeSource {
            frame: Some((4, 4, 1)),
            pixels: vec![0; 64],
            inputs: 0,
        };
        assert_eq!(r.poll(&mut src, 3), ExternalFrameOutcome::Declined);
        src.frame = Some((2, 2, 2));
        src.pixels = vec![0; 4];
        assert_eq!(r.poll(&mut src, 3), ExternalFrameOutcome::Declined);
    }

    #[test]
    fn input_reaches_browser_view_only() {
        let r = registry();
        let mut src = FakeSource {
            frame: None,
            pixels: vec![],
            inputs: 0,
        };
        r.dispatch_input(
            &mut src,
            3,
            BrowserInputEvent::PointerDown {
                x: 0.5,
                y: 0.5,
                button: 0,
            },
        );
        assert_eq!(src.inputs, 1);
        r.dispatch_input(
            &mut src,
            9,
            BrowserInputEvent::PointerMove { x: 0.0, y: 0.0 },
        );
        assert_eq!(src.inputs, 1);
    }
}
