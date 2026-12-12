//! The wgpu device, the pipeline, the per-frame draw and the offscreen PNG path.

use unity_render_core::model::RenderScene;

/// A configured renderer that draws a [`RenderScene`] to a surface or to a PNG.
pub struct Renderer {
    _private: (),
}

impl Renderer {
    /// Create a renderer on the best available adapter, falling back to a CPU software adapter.
    pub fn new() -> anyhow::Result<Self> {
        todo!("enumerate adapters, prefer hardware, fall back to CPU; create device and pipeline")
    }

    /// Draw `scene` to an offscreen surface and return the pixels as 8-bit RGBA.
    pub fn render_to_pixels(&self, scene: &RenderScene, t: f32, width: u32, height: u32) -> Vec<u8> {
        let _ = (scene, t, width, height);
        todo!("draw the scene offscreen and read the pixels back")
    }

    /// Draw `scene` to an offscreen surface and write a PNG to `path`.
    pub fn render_to_png(&self, scene: &RenderScene, t: f32, width: u32, height: u32, path: &std::path::Path) -> anyhow::Result<()> {
        let _ = (scene, t, width, height, path);
        todo!("render_to_pixels then encode a PNG")
    }
}