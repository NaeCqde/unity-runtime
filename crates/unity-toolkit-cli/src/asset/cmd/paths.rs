//! `unity-toolkit asset paths`: every field path of a text document (what may be set, and where).

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::select;
use anyhow::{bail, Result};
use serde_json::json;
use std::path::Path;
use unity_asset::paths_of;

/// Run `unity-toolkit asset paths`.
pub async fn run(
    file: &Path,
    path_id: Option<i64>,
    class: Option<&str>,
    max_depth: Option<usize>,
    json: bool,
) -> Result<()> {
    let input = Input::open_async(file).await?;
    let asset = input.asset()?;
    let class = class
        .map(|name| classes::resolve(&input, name))
        .transpose()?;
    if let Some(depth) = max_depth {
        if depth == 0 {
            bail!("--max-depth counts path steps: the smallest useful depth is 1");
        }
    }
    let found = select::matching(asset, path_id, class);
    if found.is_empty() {
        return Err(select::none(asset, file, path_id, class));
    }
    let listed: Vec<(i64, &str, Vec<String>)> = found
        .iter()
        .filter_map(|at| asset.documents().get(*at))
        .map(|doc| {
            (
                doc.file_id(),
                doc.type_name(),
                paths_of(doc.val(), max_depth),
            )
        })
        .collect();
    if json {
        return print_json(&json!({
            "documents": listed
                .iter()
                .map(|(path_id, class, paths)| json!({
                    "pathId": path_id,
                    "class": class,
                    "paths": paths,
                }))
                .collect::<Vec<_>>(),
        }));
    }
    let many = listed.len() > 1;
    for (path_id, class, paths) in &listed {
        if many {
            eprintln!("# {class} &{path_id}");
        }
        for path in paths {
            eprintln!("{path}");
        }
    }
    Ok(())
}
