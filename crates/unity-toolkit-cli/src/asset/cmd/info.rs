//! `unity-toolkit asset info`: container facts and the class inventory.

use crate::asset::input::Input;
use crate::asset::output::{human_size, print_json};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Run `unity-toolkit asset info` over several bundles.
pub async fn run(paths: &[PathBuf], json: bool, strict: bool) -> Result<()> {
    let mut docs = Vec::new();
    for p in paths {
        let doc = describe(p, strict).await?;
        if !json {
            print_human(&doc);
        }
        docs.push(doc);
    }
    if json {
        print_json(&json!({ "bundles": docs }))?;
    }
    let failed: Vec<&Value> = docs
        .iter()
        .filter(|d| strict && d["problems"].as_array().is_some_and(|p| !p.is_empty()))
        .collect();
    if !failed.is_empty() {
        bail!("--strict: {} input(s) have problems", failed.len());
    }
    Ok(())
}

async fn describe(path: &Path, strict: bool) -> Result<Value> {
    let input = Input::open_async(path).await?;
    match &input {
        Input::Bundle { .. } => bundle_doc(path, &input, strict),
        Input::Text { asset, .. } => Ok(text_doc(path, asset, input.size(), strict)),
    }
}

/// Container facts of a bundle.
fn bundle_doc(path: &Path, input: &Input, strict: bool) -> Result<Value> {
    let bundle = input.bundle()?;
    let size = input.size();
    let h = bundle.header();
    let nodes: Vec<Value> = bundle
        .nodes()
        .iter()
        .map(|n| {
            json!({
                "path": n.path,
                "kind": if n.is_serialized() { "serialized" } else { "resource" },
                "flags": n.flags,
                "size": n.size,
            })
        })
        .collect();
    let mut inventory: BTreeMap<i32, (String, usize)> = BTreeMap::new();
    let mut problems: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for f in bundle.files() {
        for (id, n) in f.class_counts() {
            inventory
                .entry(id)
                .or_insert_with(|| (f.class_name(id), 0))
                .1 += n;
        }
        problems.extend(f.layout_issues());
        if strict {
            problems.extend(verify_objects(f));
        }
        files.push(json!({
            "node": f.node_name(),
            "version": f.version(),
            "unityVersion": f.unity_version(),
            "targetPlatform": f.target_platform(),
            "typeTrees": f.has_type_trees(),
            "objects": f.objects().len(),
            "types": f.types().len(),
            "externals": f.externals().iter().map(|e| e.path.clone()).collect::<Vec<_>>(),
        }));
    }
    let total: usize = inventory.values().map(|(_, n)| n).sum();
    let classes: Vec<Value> = inventory
        .iter()
        .map(|(id, (name, n))| json!({ "classId": id, "name": name, "count": n }))
        .collect();
    Ok(json!({
        "path": path.display().to_string(),
        "size": size,
        "textAsset": false,
        "unityFsVersion": h.version,
        "unityVersion": h.unity_version,
        "unityRevision": h.unity_revision,
        "flags": h.flags,
        "blocks": bundle.blocks().len(),
        "nodeCount": nodes.len(),
        "nodes": nodes,
        "serializedFiles": bundle.files().len(),
        "files": files,
        "totalObjects": total,
        "classes": classes,
        "problems": problems,
    }))
}

/// Facts of a text asset: the same shape, with no container and one "file" per asset.
///
/// `--strict` reports the documents whose field tree cannot spell the text back (a text asset
/// has no object bytes to check for trailing data).
fn text_doc(path: &Path, asset: &unity_asset::TextAsset, size: u64, strict: bool) -> Value {
    let mut inventory: BTreeMap<i32, (String, usize)> = BTreeMap::new();
    for d in asset.documents() {
        inventory
            .entry(d.class_id())
            .or_insert_with(|| (d.type_name().to_owned(), 0))
            .1 += 1;
    }
    let total: usize = inventory.values().map(|(_, n)| n).sum();
    let classes: Vec<Value> = inventory
        .iter()
        .map(|(id, (name, n))| json!({ "classId": id, "name": name, "count": n }))
        .collect();
    let problems: Vec<String> = if strict {
        asset
            .losses()
            .iter()
            .map(|l| {
                format!(
                    "class {} &{}: {} line(s) not reproducible from the field tree",
                    l.class_id,
                    l.file_id,
                    l.differences.len()
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let file_name = crate::asset::input::file_name(path);
    json!({
        "path": path.display().to_string(),
        "size": size,
        "textAsset": true,
        "unityFsVersion": 0,
        "unityVersion": "",
        "unityRevision": "",
        "flags": 0,
        "blocks": 0,
        "nodeCount": 1,
        "nodes": [{ "path": file_name, "kind": "text", "flags": 0, "size": asset.to_text().len() }],
        "serializedFiles": 0,
        "files": [],
        "totalObjects": total,
        "documentCount": asset.documents().len(),
        "classes": classes,
        "problems": problems,
    })
}

/// Parse every object and describe failures and trailing bytes.
fn verify_objects(f: &unity_asset_io::SerializedFile) -> Vec<String> {
    let mut out = Vec::new();
    for o in f.objects() {
        match f.read_object_checked(o) {
            Ok(r) if r.trailing() > 0 => out.push(format!(
                "{} object {} (class {}): {} trailing bytes",
                f.node_name(),
                o.path_id,
                o.class_id,
                r.trailing()
            )),
            Ok(_) => {}
            Err(e) => out.push(format!("{} object {}: {e:#}", f.node_name(), o.path_id)),
        }
    }
    out
}

fn print_human(d: &Value) {
    if d["textAsset"].as_bool() == Some(true) {
        eprintln!(
            "{}  {}  Unity text asset, {} document(s), {} object(s)",
            d["path"].as_str().unwrap_or(""),
            human_size(d["size"].as_u64().unwrap_or(0)),
            d["documentCount"],
            d["totalObjects"]
        );
        return print_inventory(d);
    }
    eprintln!(
        "{}  {}  UnityFS v{}  Unity {} ({})",
        d["path"].as_str().unwrap_or(""),
        human_size(d["size"].as_u64().unwrap_or(0)),
        d["unityFsVersion"],
        d["unityRevision"].as_str().unwrap_or(""),
        d["unityVersion"].as_str().unwrap_or("")
    );
    eprintln!(
        "  {} blocks, {} nodes, {} SerializedFile(s), {} objects",
        d["blocks"], d["nodeCount"], d["serializedFiles"], d["totalObjects"]
    );
    for n in d["nodes"].as_array().into_iter().flatten() {
        eprintln!(
            "  node {:<10} {:>10}  {}",
            n["kind"].as_str().unwrap_or(""),
            n["size"],
            n["path"].as_str().unwrap_or("")
        );
    }
    print_inventory(d);
}

/// The class inventory table and the problems of one described input.
fn print_inventory(d: &Value) {
    for c in d["classes"].as_array().into_iter().flatten() {
        eprintln!(
            "  {:>5} {:<28} {}",
            c["classId"],
            c["name"].as_str().unwrap_or(""),
            c["count"]
        );
    }
    for p in d["problems"].as_array().into_iter().flatten() {
        eprintln!("  problem: {}", p.as_str().unwrap_or(""));
    }
}
