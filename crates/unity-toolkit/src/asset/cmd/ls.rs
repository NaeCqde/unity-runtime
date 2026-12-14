//! `unity-toolkit asset ls`: list objects.

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_io::Val;

/// Run `unity-toolkit asset ls`.
pub async fn run(path: &Path, class: Option<&str>, limit: Option<usize>, json: bool) -> Result<()> {
    let input = Input::open_async(path).await?;
    let wanted = class.map(|c| classes::resolve(&input, c)).transpose()?;
    let mut rows: Vec<Value> = Vec::new();
    match &input {
        Input::Bundle { bundle, .. } => {
            for (f, o) in super::all_objects(bundle) {
                if wanted.is_some_and(|w| w != o.class_id) {
                    continue;
                }
                if limit.is_some_and(|l| rows.len() >= l) {
                    break;
                }
                rows.push(json!({
                    "file": f.node_name(),
                    "pathId": o.path_id,
                    "classId": o.class_id,
                    "class": f.class_name(o.class_id),
                    "size": o.byte_size,
                    "name": f.object_name(o),
                }));
            }
        }
        Input::Text { asset, .. } => {
            let file = input.file_name();
            for d in asset.documents() {
                if wanted.is_some_and(|w| w != d.class_id()) {
                    continue;
                }
                if limit.is_some_and(|l| rows.len() >= l) {
                    break;
                }
                rows.push(json!({
                    "file": file,
                    "pathId": d.file_id(),
                    "classId": d.class_id(),
                    "class": d.type_name(),
                    "size": d.to_text().len(),
                    "name": object_name(d.val()),
                }));
            }
        }
    }
    if json {
        return print_json(&json!({
            "bundle": path.display().to_string(),
            "count": rows.len(),
            "objects": rows,
        }));
    }
    for r in &rows {
        eprintln!(
            "{:>20} {:>5} {:<24} {:>9}  {}",
            r["pathId"],
            r["classId"],
            r["class"].as_str().unwrap_or(""),
            r["size"],
            r["name"].as_str().unwrap_or("")
        );
    }
    eprintln!("{} objects", rows.len());
    Ok(())
}

/// The object's `m_Name`, when it has one.
fn object_name(val: &Val) -> Option<&str> {
    val.get("m_Name").and_then(Val::as_str)
}
