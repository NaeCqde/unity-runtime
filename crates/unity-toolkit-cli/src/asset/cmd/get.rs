//! `unity-toolkit asset get`: one field of one text document.

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::select;
use crate::asset::value;
use anyhow::{anyhow, Result};
use serde_json::json;
use std::path::Path;
use unity_asset::{lookup, FieldPath, Kind};

/// Run `unity-toolkit asset get`.
pub async fn run(
    file: &Path,
    path_id: Option<i64>,
    class: Option<&str>,
    field: &str,
    json: bool,
) -> Result<()> {
    let input = Input::open_async(file).await?;
    let asset = input.asset()?;
    let class = class
        .map(|name| classes::resolve(&input, name))
        .transpose()?;
    let path = FieldPath::parse(field)?;
    let at = select::document_with_field(asset, file, path_id, class, &path)?;
    let doc = &asset.documents()[at];
    let found = lookup(doc.val(), &path).map_err(|e| anyhow!("{}: {e}", select::label(doc)))?;
    let kind = Kind::of_val(found);
    if json {
        return print_json(&json!({
            "pathId": doc.file_id(),
            "class": doc.type_name(),
            "field": path.to_string(),
            "kind": kind.name(),
            "value": value::to_json(found),
        }));
    }
    eprintln!(
        "{} {} = {} ({})",
        select::label(doc),
        path,
        value::show(found),
        kind.name()
    );
    Ok(())
}
