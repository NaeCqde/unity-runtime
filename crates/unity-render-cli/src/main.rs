//! The `unity-render` binary: load any Unity input into a render scene and draw it.
//!
//! With a window it opens a play-mode-like view of the input and animates it. With `--png` it draws
//! one frame offscreen to a PNG, which is the headless path that also runs on a machine with no GPU.

use std::path::PathBuf;

use clap::Parser;
use unity_render_core::load;

/// Load a Unity input and render it, in a window or to a PNG.
#[derive(Parser)]
#[command(name = "unity-render", about = "Render any Unity input like Unity's play mode")]
struct Cli {
    /// The input to render: a .vrca, .bundle, .assets, .unitypackage, .unity scene or a project directory.
    input: PathBuf,

    /// Write one frame to this PNG instead of opening a window.
    #[arg(long)]
    png: Option<PathBuf>,

    /// The frame time, in seconds, to render with --png.
    #[arg(long, default_value_t = 0.0)]
    time: f32,

    /// The offscreen frame size, as WIDTHxHEIGHT, with --png.
    #[arg(long, default_value = "1280x720")]
    size: String,
}

fn main() -> anyhow::Result<()> {
    env_logger::init();
    let cli = Cli::parse();

    let scene = load::load_any(&cli.input)?;

    if let Some(path) = cli.png {
        let (width, height) = parse_size(&cli.size)?;
        let renderer = unity_render_gpu::Renderer::new()?;
        renderer.render_to_png(&scene, cli.time, width, height, &path)?;
        return Ok(());
    }

    // Window path: open a winit window and run the renderer's frame loop.
    run_window(&scene)?;
    Ok(())
}

fn parse_size(size: &str) -> anyhow::Result<(u32, u32)> {
    let mut parts = size.split('x');
    let width = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("bad size {size:?}"))?;
    let height = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("bad size {size:?}"))?;
    Ok((width, height))
}

fn run_window(scene: &unity_render_core::model::RenderScene) -> anyhow::Result<()> {
    let _ = scene;
    todo!("open a winit window and run the renderer's frame loop")
}