//! `unity`: inspect, dump and extract Unity project text assets and asset bundles from the
//! command line.
//!
//! The input of a subcommand is whatever its path points at: a Unity project text asset
//! (`.unity .prefab .asset .mat .anim .controller .mask ...`) or a UnityFS bundle
//! (`.unity3d .bundle .vrca .bytes .ab`); see `input.rs` for the decision table.
//!
//! Every subcommand takes `--json` and then prints exactly one JSON document on stdout
//! (nothing else); without it a compact human-readable form is printed. Diagnostics go
//! to stderr and any failure exits non-zero.

mod classes;
mod cli;
mod cmd;
mod input;
mod output;
mod select;
mod texture_formats;
mod value;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Cmd};
use unity_asset::diff::Only;

fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Cmd::Info {
            bundles,
            json,
            strict,
        } => cmd::info::run(&bundles, json, strict),
        Cmd::Ls {
            bundle,
            class,
            limit,
            json,
        } => cmd::ls::run(&bundle, class.as_deref(), limit, json),
        Cmd::Tree {
            bundle,
            class,
            index,
            json,
        } => cmd::tree::run(&bundle, &class, index, json),
        Cmd::Peek {
            bundle,
            class,
            path_id,
            depth,
            json,
            strict,
        } => cmd::peek::run(&bundle, &class, path_id, depth, json, strict),
        Cmd::Formats { bundle, json: _ } => cmd::formats::run(&bundle),
        Cmd::Objects {
            bundle,
            out,
            class,
            max_bytes,
            max_array,
            json,
            strict,
        } => cmd::objects::run(&cmd::objects::Args {
            bundle,
            out,
            class,
            max_bytes,
            max_array,
            json,
            strict,
        }),
        Cmd::Extract {
            bundle,
            out,
            json,
            strict,
        } => cmd::extract::run(&bundle, &out, json, strict),
        Cmd::BundleWrite {
            input,
            output,
            compression,
            json,
        } => cmd::bundle_write::run(&input, &output, &compression, json),
        Cmd::BundleRoundtrip {
            input,
            compression,
            json,
        } => cmd::bundle_write::roundtrip(&input, &compression, json),
        Cmd::Retarget {
            input,
            output,
            to,
            force,
            json,
            report,
        } => cmd::retarget::run(cmd::retarget::Args {
            input: &input,
            output: &output,
            to: &to,
            force,
            json,
            report,
        }),
        Cmd::RetargetCheck { bundle, at, json } => cmd::retarget_check::run(&bundle, &at, json),
        Cmd::Scene { bundle, json } => cmd::scene::run(&bundle, json),
        Cmd::Textures { bundle, out, json } => cmd::textures::run(&bundle, &out, json),
        Cmd::Meshes {
            bundle,
            out,
            obj,
            json,
        } => cmd::meshes::run(&bundle, &out, obj, json),
        Cmd::Materials { bundle, json } => cmd::materials::run(&bundle, json),
        Cmd::Anims { bundle, json } => cmd::anims::run(&bundle, json),
        Cmd::Yaml {
            bundle,
            out,
            check,
            json,
        } => cmd::yaml::run(&cmd::yaml::Args {
            bundle,
            out,
            check,
            json,
        }),
        Cmd::Get {
            file,
            path_id,
            class,
            field,
            json,
        } => cmd::get::run(&file, path_id, class.as_deref(), &field, json),
        Cmd::Paths {
            file,
            path_id,
            class,
            max_depth,
            json,
        } => cmd::paths::run(&file, path_id, class.as_deref(), max_depth, json),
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
            json,
        } => cmd::set::run(cmd::set::Args {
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
        }),
        Cmd::Diff {
            a,
            b,
            json,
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
            // A difference is a result, not a failure: 1 when the sides differ (`diff`), 2
            // when the comparison itself fails.
            match cmd::diff::run(&args) {
                Ok(code) => std::process::exit(code),
                Err(e) => {
                    eprintln!("error: {e:#}");
                    std::process::exit(2);
                }
            }
        }
        Cmd::YamlParse { file, json } => cmd::yaml_parse::run(&file, json),
    }
}

fn main() {
    // `unity ... | head` closes stdout early; exit quietly instead of printing a panic.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.to_string();
        if msg.contains("Broken pipe") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
