//! `unity-toolkit asset bundle delete`: drop objects from a bundle, nulling the references to them.

use crate::asset::cli;
use crate::asset::cmd::bundle_write::{compression_name, parse_compression};
use crate::asset::output::print_json;
use crate::asset::write;
use anyhow::{bail, Result};
use serde_json::json;
use unity_asset_io::bundle_delete::Replacement;
use unity_asset_io::{Bundle, WriteOptions};

/// Parse `FILE_ID,PATH_ID` for `--replace`.
fn parse_replacement(text: &str) -> Result<Replacement> {
    let (file_id, path_id) = text
        .split_once(',')
        .ok_or_else(|| anyhow::anyhow!("--replace wants FILE_ID,PATH_ID (for example 0,0)"))?;
    let file_id = file_id
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("--replace: {file_id:?} is not a file id"))?;
    let path_id = path_id
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("--replace: {path_id:?} is not a path id"))?;
    Ok(Replacement { file_id, path_id })
}

pub async fn run(args: &cli::BundleDeleteArgs, json: bool) -> Result<()> {
    let input = &args.input;
    let compression = parse_compression(&args.compression)?;
    let out = args.out.clone().unwrap_or_else(|| "output.unity3d".into());
    let destination = write::destination(&out, json)?;
    let raw = crate::asset::input::bytes_async(input).await?;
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
    let replacement = args.replace.as_deref().map(parse_replacement).transpose()?;
    let removed = bundle.delete_objects_with(&targets, replacement)?;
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
            "replacement": replacement.map(|r| json!({"fileId": r.file_id, "pathId": r.path_id})),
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

#[cfg(test)]
mod tests {
    use super::parse_replacement;

    #[test]
    fn a_replacement_is_two_integers() {
        let replacement = parse_replacement("-1, 42").expect("parse");
        assert_eq!(replacement.file_id, -1);
        assert_eq!(replacement.path_id, 42);
        assert!(parse_replacement("0").is_err());
        assert!(parse_replacement("0,1,2").is_err());
        assert!(parse_replacement("x,1").is_err());
        assert!(parse_replacement("0,y").is_err());
    }
}
