//! The `unity-toolkit` binary: one command line over the unity-asset and
//! unity-render crates.
//!
//! - `unity-toolkit render ...` — the former `unity-render` CLI: load any Unity
//!   input into a render scene and draw it, in a window or to PNG/GIF.
//! - `unity-toolkit asset ...` — the former `unity-asset` CLI: inspect, dump,
//!   extract and restore Unity asset bundles and project text assets
//!   (behind the default-on `asset` feature).
//!
//! # Output contract
//!
//! * stdout is data only: with `--json` exactly one JSON document (keys in
//!   sorted order), or the produced file's bytes where a command asks for
//!   them on stdout (`--out -` under `asset`). Never anything else.
//! * stderr carries everything human-readable: progress, warnings, logs,
//!   help, version, and the human error (`error: ...`).
//! * `--json` may come before or after the subcommand:
//!   `unity-toolkit --json render ...` and `unity-toolkit render ... --json`
//!   are the same command.
//! * A failure with `--json` leaves exactly `{"error":"please read stderr"}`
//!   on stdout and one `{"error":{...}}` object on stderr. Without `--json`
//!   stdout stays empty.
//! * Exit codes: 0 success, 1 the operation itself failed, 2 usage,
//!   3 input, 4 io, 5 internal. See `README.md`, "Output contract".

#[cfg(feature = "asset")]
mod asset;
mod render;

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "unity-toolkit",
    version,
    about = "Unity asset inspection and rendering in one binary",
    long_about = "Unity asset inspection and rendering in one binary.\n\n\
        --json may come before or after the subcommand; with it, stdout carries \
        exactly one JSON document and everything human-readable goes to stderr. \
        Exit codes: 0 success, 1 the operation itself failed, 2 usage, 3 input, \
        4 io, 5 internal."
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

/// One JSON string literal, escaped.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The failure kinds of the output contract, with their exit codes.
#[derive(Clone, Copy)]
enum Kind {
    Operation,
    Usage,
    Input,
    Io,
    #[allow(dead_code)]
    Internal,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Operation => "operation",
            Kind::Usage => "usage",
            Kind::Input => "input",
            Kind::Io => "io",
            Kind::Internal => "internal",
        }
    }

    fn exit_code(self) -> u8 {
        match self {
            Kind::Operation => 1,
            Kind::Usage => 2,
            Kind::Input => 3,
            Kind::Io => 4,
            Kind::Internal => 5,
        }
    }
}

/// Report a failure the way the contract asks, and return its exit code.
fn fail(kind: Kind, command: &str, message: &str, hint: Option<&str>, json: bool) -> ExitCode {
    if json {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{{\"error\":\"please read stderr\"}}");
        let _ = out.flush();
        drop(out);
        let hint = hint
            .map(|h| format!(",\"hint\":{}", json_string(h)))
            .unwrap_or_default();
        eprintln!(
            "{{\"error\":{{\"command\":{},\"kind\":{}{},\"message\":{}}}}}",
            json_string(command),
            json_string(kind.name()),
            hint,
            json_string(message)
        );
    } else {
        eprintln!("error: {message}");
        if let Some(hint) = hint {
            eprintln!("  {hint}");
        }
    }
    ExitCode::from(kind.exit_code())
}

/// Classify a `render` failure: bad flag values are usage, an unreadable or
/// unparsable input is input, a failed read/write is io, and the rest is the
/// operation itself failing.
fn render_kind(err: &anyhow::Error) -> Kind {
    if err.downcast_ref::<render::InputError>().is_some() {
        // A missing input file is a failed read before it is a bad input.
        if err
            .chain()
            .any(|c| c.downcast_ref::<std::io::Error>().is_some())
        {
            return Kind::Io;
        }
        return Kind::Input;
    }
    let message = format!("{err:#}");
    if message.starts_with("unknown --")
        || message.starts_with("bad size")
        || message.starts_with("bad --backend")
        || message.starts_with("--foveation needs")
        || message.starts_with("--vr needs")
    {
        return Kind::Usage;
    }
    if err
        .chain()
        .any(|c| c.downcast_ref::<std::io::Error>().is_some())
    {
        return Kind::Io;
    }
    Kind::Operation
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

    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let json = raw.iter().any(|a| a == "--json");
    // `--json` before the subcommand is taken out here (each subcommand also
    // accepts it after its own name); it is remembered and handed over below.
    let mut args: Vec<OsString> = Vec::with_capacity(raw.len());
    let mut before_subcommand = true;
    for arg in &raw {
        if before_subcommand && arg == "--json" {
            continue;
        }
        if matches!(arg.to_str(), Some("render" | "asset" | "help")) {
            before_subcommand = false;
        }
        args.push(arg.clone());
    }
    let command_name = raw
        .iter()
        .filter_map(|a| a.to_str())
        .find(|a| matches!(*a, "render" | "asset"))
        .unwrap_or("")
        .to_string();

    let mut command = Cli::command();
    if json {
        command = command.color(clap::ColorChoice::Never);
    }
    let argv = std::iter::once(OsString::from("unity-toolkit")).chain(args);
    let cli = match command
        .try_get_matches_from(argv)
        .and_then(|m| Cli::from_arg_matches(&m))
    {
        Ok(cli) => cli,
        Err(e) => {
            use clap::error::ErrorKind;
            return match e.kind() {
                // Help and version are human text: stderr, exit 0, stdout empty.
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    let mut err = std::io::stderr().lock();
                    let _ = err.write_all(e.to_string().as_bytes());
                    let _ = err.flush();
                    ExitCode::SUCCESS
                }
                _ if json => {
                    let text = e.to_string();
                    let message = text
                        .strip_prefix("error: ")
                        .unwrap_or(text.as_str())
                        .trim_end()
                        .to_string();
                    fail(Kind::Usage, &command_name, &message, None, true)
                }
                _ => {
                    let _ = e.print();
                    ExitCode::from(Kind::Usage.exit_code())
                }
            };
        }
    };

    match cli.cmd {
        Cmd::Render(mut render_args) => {
            render_args.json = render_args.json || json;
            let json = render_args.json;
            // `--png -` / `--gif -` would put file bytes where `--json` needs
            // its document.
            let dash_out = [&render_args.png, &render_args.gif]
                .into_iter()
                .flatten()
                .any(|p| p.as_os_str() == "-");
            if json && dash_out {
                return fail(
                    Kind::Usage,
                    "render",
                    "`--png -` / `--gif -` and `--json` cannot be given together: stdout carries the one document with `--json`",
                    Some("name a file, or drop `--json`"),
                    true,
                );
            }
            let summary = render_args.summary_json();
            match render::run(render_args) {
                Ok(()) => {
                    if json {
                        let mut out = std::io::stdout().lock();
                        if writeln!(out, "{summary}")
                            .and_then(|()| out.flush())
                            .is_err()
                        {
                            return fail(Kind::Io, "render", "cannot write to stdout", None, false);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    let kind = render_kind(&e);
                    fail(kind, "render", &format!("{e:#}"), None, json)
                }
            }
        }
        #[cfg(feature = "asset")]
        Cmd::Asset(mut asset_args) => {
            asset_args.json = asset_args.json || json;
            asset::run(asset_args)
        }
    }
}
