//! Headless probe: run the exact window draw sequence into offscreen targets that use each
//! candidate colour format, then read the pixels back and report whether anything was drawn.
//!
//! This answers "is the black window a rendering bug or a present/compositing bug?" without needing
//! a display: if every format produces non-background pixels here, the renderer is fine for the
//! formats the window uses and the blackness must come from the swapchain/present side (or from the
//! camera framing once the real window size differs from the framed aspect).
//!
//! `cargo run --release -p unity-render-gpu --example surface_probe -- <input.vrca>`

use std::path::Path;

use unity_render_core::camera::{Camera, View};
use unity_render_core::load::load_any;
use unity_render_gpu::{wgpu, Renderer};
use unity_scene::framing::frame_scene_at;
use unity_scene::ugui::UguiInteractionState;

/// Build an offscreen colour target in `format` that can also be copied back to the host.
fn color_target(
    renderer: &Renderer,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("probe color"),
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
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Copy the target into a mapped buffer and return raw RGBA8 bytes (rows unpadded).
fn read_back(renderer: &Renderer, color: &wgpu::Texture, width: u32, height: u32) -> Vec<u8> {
    let row = width * 4;
    let padded = row.div_ceil(256) * 256;
    let readback = renderer.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe readback"),
        size: (padded * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: color,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue().submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    renderer
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .expect("poll failed");
    let mapped = slice.get_mapped_range().expect("mapped range");
    let mut out = Vec::with_capacity((row * height) as usize);
    for y in 0..height as usize {
        let start = y * padded as usize;
        out.extend_from_slice(&mapped[start..start + row as usize]);
    }
    drop(mapped);
    readback.unmap();
    out
}

/// Luminance statistics plus how many pixels differ from the world clear colour.
fn analyse(format: wgpu::TextureFormat, pixels: &[u8], width: u32, height: u32) {
    // The world pass clears to this linear-ish colour before any sRGB encoding.
    let clear = [0.05f32, 0.05, 0.06];
    let mut min = f32::MAX;
    let mut max = f32::MIN;
    let mut sum = 0f64;
    let mut differing = 0usize;
    for px in pixels.as_chunks::<4>().0 {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        min = min.min(lum);
        max = max.max(lum);
        sum += lum as f64;
        if (r - clear[0]).abs() > 0.04 || (g - clear[1]).abs() > 0.04 || (b - clear[2]).abs() > 0.04
        {
            differing += 1;
        }
    }
    let total = (width * height) as usize;
    println!(
        "fmt={format:?} lum[min={min:.3} max={max:.3} mean={:.3}] drawn_pixels={differing}/{total} ({:.1}%)",
        sum / total.max(1) as f64,
        100.0 * differing as f64 / total.max(1) as f64,
    );
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: surface_probe <input>"))?;
    let scene = load_any(Path::new(&path))?;
    let width = 640u32;
    let height = 480u32;
    let aspect = width as f32 / height as f32;
    let camera: Camera = frame_scene_at(&scene, 0.0, aspect);

    let renderer = Renderer::new()?;
    let gpu = renderer.upload(&scene)?;
    renderer.prepare(&gpu, 0.0);

    let view = View::mono(&camera, aspect);
    let ugui_state = UguiInteractionState::new();

    // The four 8-bit colour formats a real surface offers on Metal/GLES. Bgra8UnormSrgb is what the
    // interactive window actually picks on this machine; Rgba8UnormSrgb is the offscreen (--png)
    // path; the two Unorm variants test a non-sRGB colour target.
    let formats = [
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    ];

    for format in formats {
        let (color, color_view) = color_target(&renderer, format, width, height);
        let (_depth, depth_view) = renderer.depth_texture(width, height);
        renderer.draw_into_with_ugui(
            &gpu,
            &view,
            &ugui_state,
            None,
            &color_view,
            format,
            &depth_view,
            width,
            height,
        )?;
        let pixels = read_back(&renderer, &color, width, height);
        analyse(format, &pixels, width, height);
    }

    Ok(())
}
