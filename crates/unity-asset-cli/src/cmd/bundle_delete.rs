//! `unity-asset bundle delete`: drop objects from a bundle, nulling the references to them.

use crate::cli;
use crate::cmd::bundle_write::{compression_name, parse_compression};
use crate::output::print_json;
use crate::write;
use anyhow::{bail, Result};
use serde_json::json;
use unity_asset_io::{Bundle, WriteOptions};

pub async fn run(args: &cli::BundleDeleteArgs, json: bool) -> Result<()> {
    let input = &args.input;
    let compression = parse_compression(&args.compression)?;
    let out = args.out.clone().unwrap_or_else(|| "output.unity3d".into());
    let destination = write::destination(&out, json)?;
    let raw = crate::input::bytes_async(input).await?;
    let mut bundle = Bundle::from_vec(raw)?;
    let before: Vec<usize> = bundle.files().iter().map(|f| f.objects().len()).collect();
    let targets: Vec<(usize, i64)> = args
        .path_id
        .iter()
        .map(|id| (args.file.unwrap_or(0), *id))
        .collect();
    if let Some(file) = args.file {
        if file >= bundle.files().len() {
            bail!(
                "--file {file} is out of range: the bundle has {} SerializedFile(s)",
                bundle.files().len()
            );
        }
    }
    let removed = bundle.delete_objects(&targets)?;
    let after: Vec<usize> = bundle.files().iter().map(|f| f.objects().len()).collect();
    let options = WriteOptions {
        compression,
        reuse_blocks: false,
        ..WriteOptions::default()
    };
    let bytes = tokio::task::block_in_place(|| bundle.to_bytes(&options))?;
    let report = write::write_bytes(&destination, &bytes, None)?;
    if json {
        return print_json(&json!({
            "input": input.display().to_string(),
            "output": out.display().to_string(),
            "removed": removed,
            "objectsBefore": before,
            "objectsAfter": after,
            "compression": compression_name(compression),
            "write": report.to_json(),
        }));
    }
    eprintln!(
        "removed {removed} object(s) ({} -> {} in file {})",
        before.iter().sum::<usize>(),
        after.iter().sum::<usize>(),
        args.file.unwrap_or(0)
    );
    eprintln!("{}", report.human());
    Ok(())
}
