//! The `unity-toolkit` binary: one command line over the unity-asset and
//! unity-render crates.
//!
//! - `unity-toolkit render ...` — the former `unity-render` CLI: load any Unity
//!   input into a render scene and draw it, in a window or to PNG/GIF.
//! - `unity-toolkit asset ...` — the former `unity-asset` CLI: inspect, dump,
//!   extract and restore Unity asset bundles and project text assets
//!   (behind the default-on `asset` feature).
//!
//! Log and warning output goes to stderr; stdout is kept for normal output
//! (for `asset`, the data contract its commands already followed).

#[cfg(feature = "asset")]
mod asset;
mod render;

use std::io::Write as _;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "unity-toolkit",
    version,
    about = "Unity asset inspection and rendering in one binary"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Render any Unity input like Unity's play mode (the former unity-render CLI).
    Render(render::RenderArgs),
    /// Inspect, dump and extract Unity bundles and project text assets
    /// (the former unity-asset CLI).
    #[cfg(feature = "asset")]
    Asset(asset::cli::Cli),
}

fn main() -> ExitCode {
    // `unity-toolkit ... | head` closes stdout early; exit quietly instead of
    // printing a panic. (Carried over from the former unity-asset CLI, whose
    // stdout is data; it applies to both subcommands now.)
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.to_string();
        if msg.contains("Broken pipe") {
            // Leave through `exit` (the panic has to stop here) after flushing
            // what was already written, so a `| head` run loses nothing.
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(0);
        }
        default_hook(info);
    }));
    match Cli::parse().cmd {
        Cmd::Render(args) => match render::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Error: {e:?}");
                ExitCode::FAILURE
            }
        },
        #[cfg(feature = "asset")]
        Cmd::Asset(args) => asset::run(args),
    }
}
