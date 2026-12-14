//! The `orb-runner` binary: parse the CLI flags and run either the window or an offscreen PNG render.

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;

/// A third-person arena game on unity-render: collect every orb before the clock runs out while avoiding chasing enemies.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Args {
    /// Deterministic world seed; the same seed always builds the same arena.
    #[arg(long, default_value_t = 7)]
    seed: u64,

    /// A Unity bundle / .vrca whose animated body replaces the capsule player.
    #[arg(long)]
    avatar: Option<PathBuf>,

    /// Render one posed frame to this PNG instead of opening a window (headless-friendly).
    #[arg(long)]
    render_png: Option<PathBuf>,

    /// Window or PNG size as `WxH`, e.g. `1280x720`.
    #[arg(long, default_value = "1280x720")]
    size: String,

    /// Animation/simulation time used for the offscreen render.
    #[arg(long, default_value_t = 1.5)]
    time: f32,
}

fn parse_size(s: &str) -> (u32, u32) {
    let mut parts = s.split('x');
    let w = parts.next().and_then(|p| p.parse().ok()).unwrap_or(1280);
    let h = parts.next().and_then(|p| p.parse().ok()).unwrap_or(720);
    (w.max(1), h.max(1))
}

fn main() -> Result<()> {
    env_logger::init();
    let args = Args::parse();
    let (width, height) = parse_size(&args.size);
    match &args.render_png {
        Some(path) => orb_runner::run_offscreen(
            path,
            width,
            height,
            args.time,
            args.seed,
            args.avatar.as_deref(),
        ),
        None => orb_runner::run_window(args.seed, args.avatar.as_deref()),
    }
}
