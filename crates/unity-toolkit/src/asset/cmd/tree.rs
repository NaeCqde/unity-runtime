//! `unity-toolkit asset tree`: print the type tree of one class.

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_io::TypeTree;

/// Run `unity-toolkit asset tree`.
pub async fn run(path: &Path, class: &str, index: usize, json: bool) -> Result<()> {
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    let id = classes::resolve(&input, class)?;
    let variants: Vec<&TypeTree> = bundle
        .files()
        .iter()
        .flat_map(|f| f.types())
        .filter(|t| t.class_id == id)
        .filter_map(|t| t.tree.as_ref())
        .collect();
    let Some(tree) = variants.get(index) else {
        bail!(
            "class {id} has {} type tree(s) in this bundle; --index {index} is out of range",
            variants.len()
        );
    };
    if json {
        return print_json(&json!({
            "classId": id,
            "variants": variants.len(),
            "index": index,
            "tree": node_json(tree, 0),
        }));
    }
    eprintln!("# class {id}, tree {index} of {}", variants.len());
    print_node(tree, 0, 0);
    Ok(())
}

fn node_json(t: &TypeTree, i: usize) -> Value {
    let Some(n) = t.node(i) else {
        return Value::Null;
    };
    json!({
        "type": n.typ,
        "name": n.name,
        "byteSize": n.byte_size,
        "metaFlag": n.meta_flag,
        "align": n.aligns(),
        "children": n.children.iter().map(|&c| node_json(t, c)).collect::<Vec<_>>(),
    })
}

fn print_node(t: &TypeTree, i: usize, depth: usize) {
    let Some(n) = t.node(i) else { return };
    eprintln!(
        "{}{} {}  (size={}, flag={:#x})",
        "  ".repeat(depth),
        n.typ,
        n.name,
        n.byte_size,
        n.meta_flag
    );
    for &c in &n.children {
        print_node(t, c, depth + 1);
    }
}
