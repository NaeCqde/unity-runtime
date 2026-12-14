//! `unity-toolkit asset map`: build `shader-map.json` and `script-map.json` from what a project folder
//! or an archive holds.
//!
//! The scanning itself is [`unity_asset_restore::map`]; this is the command around it.

use crate::asset::output::{human_size, print_json};
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use unity_asset_restore::map::{self, Builder};
use unity_asset_restore::RefMap;

/// What the maps came from before scanning: the shipped tables, or the ones given.
pub struct Bases {
    pub shaders: Option<RefMap>,
    pub scripts: Option<RefMap>,
}

/// The tables the command starts from.
pub fn bases(shader_map: Option<&Path>, script_map: Option<&Path>) -> Result<Bases> {
    let read = |path: &Path| {
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
    };
    let shaders = match shader_map {
        Some(path) => Some(RefMap::from_json(
            &read(path)?,
            unity_asset_restore::maps::SHADER_FILE_ID,
        )?),
        None => Some(RefMap::bundled_shaders()?),
    };
    let scripts = match script_map {
        Some(path) => Some(RefMap::from_json(
            &read(path)?,
            unity_asset_restore::maps::SCRIPT_FILE_ID,
        )?),
        None => Some(RefMap::bundled_scripts()?),
    };
    Ok(Bases { shaders, scripts })
}

/// Write one map, returning what was written.
fn write_map(dir: &Path, name: &str, value: &str) -> Result<(PathBuf, u64)> {
    let path = dir.join(name);
    std::fs::write(&path, value).with_context(|| format!("writing {}", path.display()))?;
    Ok((path, value.len() as u64))
}

/// Run `map` over `inputs` and write the two tables into `out`.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    inputs: &[PathBuf],
    out: Option<&Path>,
    bases: Bases,
    stdin_package: Option<&[u8]>,
    json_out: bool,
) -> Result<()> {
    if inputs.is_empty() && stdin_package.is_none() {
        bail!("map needs at least one input");
    }
    let dir = out.unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;

    let mut builder = Builder::new().with_base(bases.shaders.as_ref(), bases.scripts.as_ref());
    for input in inputs {
        builder.scan(input)?;
    }
    if let Some(bytes) = stdin_package {
        builder.scan_bytes(bytes, "-")?;
    }
    let built = builder.finish();

    let shaders = map::to_text(&built.shaders);
    let scripts = map::to_text(&built.scripts);
    let (shader_path, shader_bytes) = write_map(dir, "shader-map.json", &shaders)?;
    let (script_path, script_bytes) = write_map(dir, "script-map.json", &scripts)?;

    if json_out {
        print_json(&json!({
            "shaderMap": {
                "path": shader_path.display().to_string(),
                "bytes": shader_bytes,
                "count": built.shaders.len(),
            },
            "scriptMap": {
                "path": script_path.display().to_string(),
                "bytes": script_bytes,
                "count": built.scripts.len(),
            },
            "inputs": built
                .inputs
                .iter()
                .map(|i| json!({
                    "path": i.path,
                    "kind": i.kind,
                    "shaders": i.shaders,
                    "scripts": i.scripts,
                }))
                .collect::<Vec<_>>(),
            "withoutMeta": built.without_meta,
            "unnamed": built.unnamed,
            "conflicts": built.conflicts,
            "badGuid": built.bad_guid,
        }))?;
        return Ok(());
    }
    for input in &built.inputs {
        eprintln!(
            "{} ({}): {} shader, {} script",
            input.path, input.kind, input.shaders, input.scripts
        );
    }
    if built.without_meta > 0 {
        eprintln!("{} files with no .meta", built.without_meta);
    }
    if built.unnamed > 0 {
        eprintln!("{} files with no name to take", built.unnamed);
    }
    if built.bad_guid > 0 {
        eprintln!("{} .meta files with a GUID that is not one", built.bad_guid);
    }
    if built.conflicts > 0 {
        eprintln!(
            "{} names seen with a different GUID (the first kept)",
            built.conflicts
        );
    }
    eprintln!(
        "wrote {} ({}), {} entries",
        shader_path.display(),
        human_size(shader_bytes),
        built.shaders.len()
    );
    eprintln!(
        "wrote {} ({}), {} entries",
        script_path.display(),
        human_size(script_bytes),
        built.scripts.len()
    );
    Ok(())
}
