//! `unity-toolkit asset yaml parse`: inspect a Unity text asset.

use crate::asset::output::print_json;
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use unity_asset::{Loss, TextAsset};
use unity_asset_yaml::Node;

fn node_json(n: &Node) -> Value {
    match n {
        Node::Null => Value::Null,
        Node::Bool(b) => json!(b),
        Node::Int(num) | Node::Float(num) => num
            .as_i64()
            .map(Value::from)
            .or_else(|| {
                num.as_f64()
                    .and_then(|f| serde_json::Number::from_f64(f).map(Value::Number))
            })
            .unwrap_or_else(|| json!(num.text())),
        Node::Str(t) => json!(t.value()),
        Node::Seq(s) | Node::FlowSeq(s) => Value::Array(s.iter().map(node_json).collect()),
        Node::Map(m) | Node::Flow(m) => {
            let mut o = Map::new();
            for (k, v) in m {
                o.insert(k.clone(), node_json(v));
            }
            Value::Object(o)
        }
    }
}

/// Documents as JSON; `path` and `asset` supply the file name and the round-trip report.
fn to_json(path: &Path, asset: &TextAsset) -> Value {
    let list: Vec<Value> = asset
        .documents()
        .iter()
        .map(|d| {
            let body = d.to_document().body;
            let mut v = json!({
                "classId": d.class_id(),
                "fileId": d.file_id(),
                "type": d.type_name(),
                "stripped": d.stripped(),
                "fields": body.as_map().map_or(0, |m| m.len()),
                "lossless": d.is_lossless(),
                "losses": Loss::of(d).map_or_else(Vec::new, |l| {
                    l.differences
                        .iter()
                        .map(|x| json!({ "line": x.line, "unity": x.unity, "ours": x.ours }))
                        .collect()
                }),
            });
            v["body"] = node_json(&body);
            v
        })
        .collect();
    let emitter = asset.emitter_fidelity();
    json!({
        "file": path.display().to_string(),
        "documents": list,
        "plain": asset.is_plain(),
        "byteIdentical": asset.fidelity().byte_identical,
        "emitterIdentical": emitter.byte_identical,
        "emitterDifferences": emitter
            .differences
            .iter()
            .map(|d| json!({ "line": d.line, "unity": d.unity, "ours": d.ours }))
            .collect::<Vec<Value>>(),
    })
}

/// Run `unity-toolkit asset yaml parse`.
pub async fn run(path: &Path, json: bool) -> Result<()> {
    let input = crate::asset::input::Input::open_async(path).await?;
    let asset = input.asset()?;
    if json {
        return print_json(&to_json(path, asset));
    }
    let fidelity = asset.fidelity();
    eprintln!(
        "{}: {} document(s), {}; byte-identical round trip: {}",
        path.display(),
        asset.documents().len(),
        if asset.is_plain() { "plain" } else { "objects" },
        fidelity.byte_identical
    );
    if !fidelity.byte_identical {
        for d in &fidelity.differences {
            eprintln!("  line {}: unity {:?} ours {:?}", d.line, d.unity, d.ours);
        }
    }
    for d in asset.documents() {
        let stripped = if d.stripped() { " stripped" } else { "" };
        let lossy = if d.is_lossless() { "" } else { " (lossy)" };
        eprintln!(
            "  !u!{:<5} &{:<22} {:<28} {} field(s){stripped}{lossy}",
            d.class_id(),
            d.file_id(),
            d.type_name(),
            d.to_document().body.as_map().map_or(0, |m| m.len())
        );
    }
    Ok(())
}
