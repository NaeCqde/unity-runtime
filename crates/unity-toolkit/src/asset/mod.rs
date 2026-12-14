//! `unity-toolkit asset`: inspect, dump and extract Unity project text assets and asset bundles from the
//! command line. This is the former `unity-asset` CLI, moved under the `asset`
//! subcommand with its subcommands, flags and output contract unchanged.
//!
//! The input of a subcommand is whatever its path points at: a Unity project text asset
//! (`.unity .prefab .asset .mat .anim .controller .mask ...`) or a UnityFS bundle
//! (`.unity3d .bundle .vrca .bytes .ab`); see `input.rs` for the decision table. Any path is
//! accepted, including `-` (stdin), a named pipe and `/dev/fd/N`; `--as bundle|text` settles
//! content whose name does not.
//!
//! Output follows one contract (`README.md`, "Output contract"): stdout is data only — one
//! JSON document with `--json` (a global flag), or the produced file bytes with `--out -` —
//! and every human-readable line goes to stderr. A failed `--json` run leaves
//! `{"error":"please read stderr"}` on stdout and one error object on stderr.

mod classes;
pub mod cli;
mod cmd;
mod error;
mod input;
mod output;
mod select;
mod texture_formats;
mod value;
mod write;

use anyhow::Result;
use cli::{Cli, Cmd};
use std::process::ExitCode;
use unity_asset::diff::Only;

async fn run_cmd(cmd: Cmd, json: bool) -> Result<ExitCode> {
    match cmd {
        Cmd::Info { bundles, strict } => cmd::info::run(&bundles, json, strict).await?,
        Cmd::Ls {
            bundle,
            class,
            limit,
        } => cmd::ls::run(&bundle, class.as_deref(), limit, json).await?,
        Cmd::Tree {
            bundle,
            class,
            index,
        } => cmd::tree::run(&bundle, &class, index, json).await?,
        Cmd::Peek {
            bundle,
            class,
            path_id,
            depth,
            strict,
        } => cmd::peek::run(&bundle, &class, path_id, depth, json, strict).await?,
        Cmd::Formats { bundle } => cmd::formats::run(&bundle).await?,
        Cmd::Objects {
            bundle,
            out,
            class,
            max_bytes,
            max_array,
            strict,
        } => {
            cmd::objects::run(&cmd::objects::Args {
                bundle,
                out,
                class,
                max_bytes,
                max_array,
                json,
                strict,
            })
            .await?
        }
        Cmd::Extract {
            bundle,
            out,
            strict,
        } => cmd::extract::run(&bundle, &out, json, strict).await?,
        Cmd::Map {
            inputs,
            out,
            shader_map,
            script_map,
        } => {
            let bases = cmd::map::bases(shader_map.as_deref(), script_map.as_deref())?;
            let mut paths = Vec::new();
            let mut stdin_package = None;
            for input in &inputs {
                if input.as_os_str() == "-" {
                    stdin_package = Some(input::bytes_async(input).await?);
                } else {
                    paths.push(input.clone());
                }
            }
            cmd::map::run(
                &paths,
                Some(out.as_path()),
                bases,
                stdin_package.as_deref(),
                json,
            )
            .await?
        }
        Cmd::Package {
            bundle,
            out,
            assets_dir,
            shader_map,
            script_map,
            keep_rejected,
        } => {
            cmd::package::run(
                &bundle,
                Some(out.as_path()),
                assets_dir.as_deref(),
                shader_map.as_deref(),
                script_map.as_deref(),
                keep_rejected,
                json,
            )
            .await?
        }
        Cmd::Bundle { cmd } => match cmd {
            cli::BundleCmd::Write(args) => run_bundle_write(&args, json).await?,
            cli::BundleCmd::Delete(args) => cmd::bundle_delete::run(&args, json).await?,
            cli::BundleCmd::Roundtrip(args) => {
                cmd::bundle_write::roundtrip(&args.input, &args.compression, json).await?
            }
        },
        Cmd::Strip(args) => cmd::strip::run(&args, json).await?,
        Cmd::Retarget { convert, action } => match action {
            Some(cli::RetargetAction::Check(args)) => {
                cmd::retarget_check::run(&args.bundle, &args.at, json).await?
            }
            None => {
                let (input, output, to) = convert.parts()?;
                cmd::retarget::run(cmd::retarget::Args {
                    input: &input,
                    output: &output,
                    to: &to,
                    force: convert.force,
                    json,
                    report: convert.report,
                })
                .await?
            }
        },
        Cmd::Scene { bundle } => cmd::scene::run(&bundle, json).await?,
        Cmd::Textures { bundle, out } => cmd::textures::run(&bundle, &out, json).await?,
        Cmd::Meshes { bundle, out, obj } => cmd::meshes::run(&bundle, &out, obj, json).await?,
        Cmd::Materials { bundle } => cmd::materials::run(&bundle, json).await?,
        Cmd::Anims { bundle } => cmd::anims::run(&bundle, json).await?,
        Cmd::Yaml { write, action } => match action {
            Some(cli::YamlAction::Parse(args)) => cmd::yaml_parse::run(&args.file, json).await?,
            None => {
                let (bundle, out) = write.parts()?;
                cmd::yaml::run(&cmd::yaml::Args {
                    bundle,
                    out,
                    check: write.check,
                    json,
                })
                .await?
            }
        },
        Cmd::Get {
            file,
            path_id,
            class,
            field,
        } => cmd::get::run(&file, path_id, class.as_deref(), &field, json).await?,
        Cmd::Paths {
            file,
            path_id,
            class,
            max_depth,
        } => cmd::paths::run(&file, path_id, class.as_deref(), max_depth, json).await?,
        Cmd::Set {
            file,
            path_id,
            class,
            field,
            value,
            kind,
            out,
            in_place,
            force,
        } => {
            cmd::set::run(cmd::set::Args {
                file: &file,
                path_id,
                class: class.as_deref(),
                field: &field,
                value: &value,
                kind: &kind,
                out: out.as_deref(),
                in_place,
                force,
                json,
            })
            .await?
        }
        Cmd::Diff {
            a,
            b,
            only_added,
            only_removed,
            only_changed,
            max_items,
            path_id,
            class,
        } => {
            let only = if only_added {
                Only::Added
            } else if only_removed {
                Only::Removed
            } else if only_changed {
                Only::Changed
            } else {
                Only::All
            };
            let args = cmd::diff::Args {
                a: &a,
                b: &b,
                json,
                only,
                max_items,
                path_id,
                class: class.as_deref(),
            };
            // A difference is a result, not a failure: 1 when the sides differ; a failure to
            // compare is an error with its own kind and code.
            return match cmd::diff::run(&args).await {
                Ok(code) => Ok(ExitCode::from(code as u8)),
                Err(e) => Ok(report_error(json, "diff", &e)),
            };
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Repack a bundle (`unity-toolkit asset bundle write`).
async fn run_bundle_write(args: &cli::BundleWriteArgs, json: bool) -> Result<()> {
    cmd::bundle_write::run(args, json).await
}

/// The subcommand name the error object carries: the space-separated form the user typed
/// (`bundle write`, `retarget check`, `yaml parse`), whatever spelling reached the parser.
fn command_name(cmd: &Cmd) -> String {
    match cmd {
        Cmd::Info { .. } => "info".to_owned(),
        Cmd::Ls { .. } => "ls".to_owned(),
        Cmd::Tree { .. } => "tree".to_owned(),
        Cmd::Peek { .. } => "peek".to_owned(),
        Cmd::Formats { .. } => "formats".to_owned(),
        Cmd::Objects { .. } => "objects".to_owned(),
        Cmd::Extract { .. } => "extract".to_owned(),
        Cmd::Package { .. } => "package".to_owned(),
        Cmd::Map { .. } => "map".to_owned(),
        Cmd::Bundle { cmd } => match cmd {
            cli::BundleCmd::Write(_) => "bundle write".to_owned(),
            cli::BundleCmd::Delete(_) => "bundle delete".to_owned(),
            cli::BundleCmd::Roundtrip(_) => "bundle roundtrip".to_owned(),
        },
        Cmd::Strip(_) => "strip".to_owned(),
        Cmd::Retarget { action, .. } => match action {
            Some(cli::RetargetAction::Check(_)) => "retarget check".to_owned(),
            None => "retarget".to_owned(),
        },
        Cmd::Scene { .. } => "scene".to_owned(),
        Cmd::Textures { .. } => "textures".to_owned(),
        Cmd::Meshes { .. } => "meshes".to_owned(),
        Cmd::Materials { .. } => "materials".to_owned(),
        Cmd::Anims { .. } => "anims".to_owned(),
        Cmd::Yaml { action, .. } => match action {
            Some(cli::YamlAction::Parse(_)) => "yaml parse".to_owned(),
            None => "yaml".to_owned(),
        },
        Cmd::Get { .. } => "get".to_owned(),
        Cmd::Paths { .. } => "paths".to_owned(),
        Cmd::Set { .. } => "set".to_owned(),
        Cmd::Diff { .. } => "diff".to_owned(),
    }
}

/// Report `err` on the streams the contract assigns and return its exit code.
fn report_error(json: bool, command: &str, err: &anyhow::Error) -> std::process::ExitCode {
    if json {
        if let Err(inner) = output::print_error_marker() {
            eprintln!("error: {inner:#}");
        }
        if let Err(inner) = output::print_error_object(command, err) {
            eprintln!("error: {inner:#}");
        }
    } else {
        eprintln!("error: {err:#}");
        if let Some(hint) = error::hint_of(err) {
            eprintln!("hint: {hint}");
        }
    }
    std::process::ExitCode::from(error::exit_code(err) as u8)
}

/// Entry point of the `asset` subcommand. The top-level binary is synchronous
/// (the render window loop needs the main thread), so the Tokio runtime the
/// former `unity-asset` binary got from `#[tokio::main]` is built here.
pub fn run(cli: Cli) -> std::process::ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("error: {e:#}");
            return std::process::ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        if let Some(name) = cli.as_kind.as_deref() {
            match input::parse_kind(name) {
                Ok(kind) => input::force(kind),
                Err(e) => return report_error(cli.json, "asset", &e),
            }
        }
        let json = cli.json;
        let command = command_name(&cli.cmd);
        match run_cmd(cli.cmd, json).await {
            Ok(code) => code,
            Err(e) => report_error(json, &command, &e),
        }
    })
}
