//! Resolving `--class` arguments (an id or a class name) against the input.

use crate::asset::error::CliError;
use crate::asset::input::Input;
use anyhow::Result;
use unity_asset_io::class_ids;

/// Resolve `spec` (`28`, `Texture2D`, case-insensitive) to a class id.
///
/// Names are looked up in Unity's class table first, then in the names the input itself
/// carries (a bundle's type trees, a text asset's `Type:` keys), which also know names of
/// classes the table lacks.
pub fn resolve(input: &Input, spec: &str) -> Result<i32> {
    if let Ok(id) = spec.parse::<i32>() {
        return Ok(id);
    }
    let lower = spec.to_ascii_lowercase();
    if let Some(&(id, _)) = class_ids::CLASS_NAMES
        .iter()
        .find(|(_, n)| n.to_ascii_lowercase() == lower)
    {
        return Ok(id);
    }
    for (id, name) in input.class_names() {
        if name.to_ascii_lowercase() == lower {
            return Ok(id);
        }
    }
    Err(anyhow::Error::new(
        CliError::usage(format!("unknown class `{spec}`"))
            .hint("give a class id such as 28 or a name such as Texture2D"),
    ))
}
