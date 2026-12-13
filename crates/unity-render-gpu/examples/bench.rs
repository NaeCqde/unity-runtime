//! Time the offscreen frame path: upload once, then draw N frames of an animated model.
//!
//! `cargo run --release --example bench -- <input> [frames] [width] [height]` prints the device, the
//! upload time and the per-frame cost, split into the pass that rebuilds bone palettes and the
//! colour pass.

use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("usage: bench <input> [frames] [width] [height]"))?;
    let frames: usize = args.next().unwrap_or_else(|| "200".into()).parse()?;
    let width: u32 = args.next().unwrap_or_else(|| "1280".into()).parse()?;
    let height: u32 = args.next().unwrap_or_else(|| "720".into()).parse()?;

    let scene = unity_render_core::load::load_any(std::path::Path::new(&path))?;
    let camera = unity_render_core::camera::frame_scene(&scene);

    let start = Instant::now();
    let renderer = unity_render_gpu::Renderer::new()?;
    println!("device init: {:?}", start.elapsed());

    let start = Instant::now();
    let gpu = renderer.upload(&scene)?;
    println!("upload: {:?}", start.elapsed());

    let device = renderer.device();
    let texture = device.create_texture(&unity_render_gpu::wgpu::TextureDescriptor {
        label: Some("bench target"),
        size: unity_render_gpu::wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: unity_render_gpu::wgpu::TextureDimension::D2,
        format: unity_render_gpu::wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: unity_render_gpu::wgpu::TextureUsages::RENDER_ATTACHMENT
            | unity_render_gpu::wgpu::TextureUsages::COPY_SRC,
        texture_binding_view_dimension: Some(unity_render_gpu::wgpu::TextureViewDimension::D2),
        view_formats: &[],
    });
    let target = texture.create_view(&unity_render_gpu::wgpu::TextureViewDescriptor::default());
    let depth = renderer.depth_texture(width, height).1;
    let view = unity_render_core::camera::View::mono(&camera, width as f32 / height as f32);

    // One warm-up frame, so pipeline creation and the first uploads are not in the average.
    renderer.prepare(&gpu, 0.0);
    renderer.draw_into(
        &gpu,
        &view,
        &target,
        unity_render_gpu::wgpu::TextureFormat::Rgba8UnormSrgb,
        &depth,
        width,
        height,
    )?;

    let mut prepare = std::time::Duration::ZERO;
    let mut draw = std::time::Duration::ZERO;
    let start = Instant::now();
    for frame in 0..frames {
        let time = frame as f32 / 60.0;
        let t = Instant::now();
        renderer.prepare(&gpu, time);
        prepare += t.elapsed();
        let t = Instant::now();
        renderer.draw_into(
            &gpu,
            &view,
            &target,
            unity_render_gpu::wgpu::TextureFormat::Rgba8UnormSrgb,
            &depth,
            width,
            height,
        )?;
        // Wait for the GPU, so the timing is the frame's cost and not just its submission.
        let _ = device.poll(unity_render_gpu::wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        draw += t.elapsed();
    }
    let total = start.elapsed();
    println!(
        "{} frames {}x{}: {:.2} ms/frame ({:.0} fps); prepare {:.2} ms, draw {:.2} ms",
        frames,
        width,
        height,
        total.as_secs_f64() * 1000.0 / frames as f64,
        frames as f64 / total.as_secs_f64(),
        prepare.as_secs_f64() * 1000.0 / frames as f64,
        draw.as_secs_f64() * 1000.0 / frames as f64,
    );
    Ok(())
}
