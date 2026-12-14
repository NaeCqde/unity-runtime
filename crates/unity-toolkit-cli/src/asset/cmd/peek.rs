//! `unity-toolkit asset peek`: the field tree of one object.

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_io::json::{to_json_depth, JsonOpts};
use unity_asset_io::Val;

/// Run `unity-toolkit asset peek`.
pub async fn run(
    path: &Path,
    class: &str,
    path_id: Option<i64>,
    depth: usize,
    json: bool,
    strict: bool,
) -> Result<()> {
    let input = Input::open_async(path).await?;
    let id = classes::resolve(&input, class)?;
    let opts = JsonOpts {
        max_array: 64,
        max_bytes: 64,
        keep_fields: Vec::new(),
        head: 8,
    };
    match &input {
        Input::Bundle { bundle, .. } => {
            let found = super::all_objects(bundle)
                .find(|(_, o)| o.class_id == id && path_id.is_none_or(|p| p == o.path_id));
            let Some((file, obj)) = found else {
                bail!("no object of class {id}{} in the bundle", want(path_id));
            };
            let read = file.read_object_checked(obj)?;
            if strict && read.trailing() > 0 {
                bail!(
                    "--strict: object {} left {} trailing bytes",
                    obj.path_id,
                    read.trailing()
                );
            }
            if json {
                return print_json(&json!({
                    "file": file.node_name(),
                    "pathId": obj.path_id,
                    "classId": obj.class_id,
                    "class": file.class_name(obj.class_id),
                    "size": read.size,
                    "consumed": read.consumed,
                    "depth": depth,
                    "fields": to_json_depth(&read.value, &opts, depth),
                }));
            }
            eprintln!(
                "== {} {} path id {} ({} bytes, {} consumed)",
                file.class_name(obj.class_id),
                file.node_name(),
                obj.path_id,
                read.size,
                read.consumed
            );
            print_val(&read.value, 1, depth + 1);
        }
        Input::Text { asset, .. } => {
            let found = asset
                .documents()
                .iter()
                .find(|d| d.class_id() == id && path_id.is_none_or(|p| p == d.file_id()));
            let Some(doc) = found else {
                bail!(
                    "no document of class {id}{} in {}",
                    want(path_id),
                    path.display()
                );
            };
            let file = input.file_name();
            let size = doc.to_text().len();
            let fields: Value = to_json_depth(doc.val(), &opts, depth);
            if json {
                return print_json(&json!({
                    "file": file,
                    "pathId": doc.file_id(),
                    "classId": doc.class_id(),
                    "class": doc.type_name(),
                    "size": size,
                    "consumed": size,
                    "depth": depth,
                    "fields": fields,
                }));
            }
            eprintln!(
                "== {} {} path id {} ({} bytes of text)",
                doc.type_name(),
                file,
                doc.file_id(),
                size
            );
            print_val(doc.val(), 1, depth + 1);
        }
    }
    Ok(())
}

fn want(path_id: Option<i64>) -> String {
    match path_id {
        Some(p) => format!(" with path id {p}"),
        None => String::new(),
    }
}

fn scalar(v: &Val) -> String {
    match v {
        Val::Bool(b) => b.to_string(),
        Val::Int(x) => x.to_string(),
        Val::UInt(x) => x.to_string(),
        Val::F32(x) => x.to_string(),
        Val::F64(x) => x.to_string(),
        Val::Str(s) => format!("{s:?}"),
        Val::Bytes(b) | Val::Typeless(b) => format!("<{} bytes>", b.len()),
        Val::Arr(a) => format!("[{} items]", a.len()),
        Val::Obj(f) => format!("{{{} fields}}", f.len()),
    }
}

fn print_val(v: &Val, indent: usize, levels: usize) {
    let pad = "  ".repeat(indent);
    match v {
        Val::Obj(fields) => {
            for (k, x) in fields {
                match x {
                    Val::Obj(_) | Val::Arr(_) if levels > 1 => {
                        eprintln!("{pad}{k}: {}", scalar(x));
                        print_val(x, indent + 1, levels - 1);
                    }
                    _ => eprintln!("{pad}{k}: {}", scalar(x)),
                }
            }
        }
        Val::Arr(items) => {
            for (i, x) in items.iter().take(8).enumerate() {
                eprintln!("{pad}[{i}]: {}", scalar(x));
                if levels > 1 {
                    print_val(x, indent + 1, levels - 1);
                }
            }
            if items.len() > 8 {
                eprintln!("{pad}... {} more", items.len() - 8);
            }
        }
        _ => {}
    }
}
