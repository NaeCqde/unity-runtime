//! `unity-toolkit asset extract`: write every node of the bundle plus a manifest.

use crate::asset::input::Input;
use crate::asset::output::{human_size, print_json};
use crate::asset::write::write_regular;
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use unity_asset_io::sha256::sha256_hex;

/// Turn a node path into a relative path that cannot escape the output directory.
fn safe_relative(node_path: &str) -> PathBuf {
    node_path
        .split('/')
        .filter(|c| !c.is_empty() && *c != "." && *c != "..")
        .collect()
}

/// Run `unity-toolkit asset extract`.
pub async fn run(path: &Path, out: &Path, json: bool, strict: bool) -> Result<()> {
    crate::asset::output::directory_out(out)?;
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let mut entries = Vec::new();
    for node in bundle.nodes() {
        let bytes = bundle
            .node_bytes(node)
            .with_context(|| format!("node {} lies outside the data stream", node.path))?;
        let rel = safe_relative(&node.path);
        if rel.as_os_str().is_empty() {
            bail!("node has an empty path");
        }
        let dest = out.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_regular(&dest, bytes)?;
        entries.push(json!({
            "path": node.path,
            "file": rel.display().to_string(),
            "kind": if node.is_serialized() { "serialized" } else { "resource" },
            "flags": node.flags,
            "size": bytes.len(),
            "sha256": sha256_hex(bytes),
        }));
    }
    let problems: Vec<String> = bundle
        .files()
        .iter()
        .flat_map(|f| f.layout_issues())
        .collect();
    let h = bundle.header();
    let manifest = json!({
        "bundle": path.display().to_string(),
        "unityFsVersion": h.version,
        "unityVersion": h.unity_version,
        "unityRevision": h.unity_revision,
        "nodes": entries,
        "problems": problems,
    });
    write_regular(
        &out.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    if json {
        print_json(&json!({
            "out": out.display().to_string(),
            "manifest": out.join("manifest.json").display().to_string(),
            "nodes": entries,
            "problems": problems,
        }))?;
    } else {
        for e in &entries {
            eprintln!(
                "{:<10} {:>10}  {}  {}",
                e["kind"].as_str().unwrap_or(""),
                human_size(e["size"].as_u64().unwrap_or(0)),
                e["sha256"].as_str().unwrap_or(""),
                e["file"].as_str().unwrap_or("")
            );
        }
        eprintln!(
            "wrote {} nodes + manifest.json to {}",
            entries.len(),
            out.display()
        );
        for p in &problems {
            eprintln!("problem: {p}");
        }
    }
    if strict && !problems.is_empty() {
        bail!("--strict: {} layout problem(s)", problems.len());
    }
    Ok(())
}
