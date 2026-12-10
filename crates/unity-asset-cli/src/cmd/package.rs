//! `unity-asset package`: restore a bundle as a `.unitypackage`, and optionally as a project tree.

use crate::input::Input;
use crate::output::{human_size, print_json};
use crate::write::write_regular;
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use unity_asset_io::sha256::sha256_hex;
use unity_asset_package::Package;
use unity_asset_restore::{Options, RefMap};

/// Fixed file id of a `.shader` main object.
const SHADER_FILE_ID: i64 = 4_800_000;
/// Fixed file id of a `.cs` (MonoScript) main object.
const SCRIPT_FILE_ID: i64 = 11_500_000;

/// File and byte count of a written project tree.
struct ProjectStats {
    files: usize,
    bytes: u64,
}

/// Read a reference map given on the command line.
fn ref_map(path: &Path, file_id: i64) -> Result<RefMap> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    RefMap::from_json(&text, file_id).with_context(|| path.display().to_string())
}

/// Write the project tree (`<dir>/Assets/...` with `.meta` files) of a package.
fn write_assets_dir(pkg: &Package, dir: &Path) -> Result<ProjectStats> {
    let mut stats = ProjectStats { files: 0, bytes: 0 };
    for (_, e) in pkg.entries() {
        let target = dir.join(&e.pathname);
        let meta = dir.join(format!("{}.meta", e.pathname));
        match &e.asset_bytes {
            Some(b) => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("creating {}", parent.display()))?;
                }
                std::fs::write(&target, b)
                    .with_context(|| format!("writing {}", target.display()))?;
                stats.files += 1;
                stats.bytes += b.len() as u64;
            }
            None => std::fs::create_dir_all(&target)
                .with_context(|| format!("creating {}", target.display()))?,
        }
        let text = e.meta.text();
        std::fs::write(&meta, text).with_context(|| format!("writing {}", meta.display()))?;
        stats.files += 1;
        stats.bytes += text.len() as u64;
    }
    Ok(stats)
}

/// Run `unity-asset package`.
pub async fn run(
    bundle: &Path,
    out: Option<&Path>,
    assets_dir: Option<&Path>,
    shader_map: Option<&Path>,
    script_map: Option<&Path>,
    keep_rejected: bool,
    json: bool,
) -> Result<()> {
    if out.is_some_and(|p| p.as_os_str() == "-") {
        bail!("`--out -` is not supported: a .unitypackage is binary, and standard output carries the report");
    }
    let input = Input::open_async(bundle).await?;
    let b = input.bundle()?;
    let name = bundle
        .file_stem()
        .map_or_else(|| "bundle".to_owned(), |s| s.to_string_lossy().into_owned());

    // The tables shipped with the crate: a bundle names its shaders and scripts, and these are
    // the GUIDs those names have in a Unity project. Maps on the command line layer over them.
    let mut shaders = RefMap::bundled_shaders()?;
    let mut scripts = RefMap::bundled_scripts()?;
    if let Some(p) = shader_map {
        shaders.extend(ref_map(p, SHADER_FILE_ID)?);
    }
    if let Some(p) = script_map {
        scripts.extend(ref_map(p, SCRIPT_FILE_ID)?);
    }
    let exported = unity_asset_restore::export(
        b,
        &name,
        &Options {
            shaders,
            scripts,
            keep_rejected,
        },
    )?;

    let bytes = exported.package.to_bytes()?;
    let default = PathBuf::from(format!("{name}.unitypackage"));
    let dest = out.unwrap_or(&default);
    write_regular(dest, &bytes)?;

    let project = match assets_dir {
        Some(dir) => Some((dir, write_assets_dir(&exported.package, dir)?)),
        None => None,
    };
    let report = &exported.report;
    let (total, in_prefab, as_asset, rejected) = report.totals();

    if json {
        let mut doc = report.to_json();
        doc["archive"] = json!({
            "path": dest.display().to_string(),
            "bytes": bytes.len(),
            "entries": exported.package.len(),
            "sha256": sha256_hex(&bytes),
        });
        if let Some((dir, stats)) = &project {
            doc["projectDir"] = json!({
                "path": dir.display().to_string(),
                "files": stats.files,
                "bytes": stats.bytes,
            });
        }
        print_json(&doc)?;
    } else {
        eprintln!(
            "wrote {} ({}), {} entries",
            dest.display(),
            human_size(bytes.len() as u64),
            exported.package.len()
        );
        eprintln!(
            "objects {total}: {in_prefab} in prefabs, {as_asset} as assets, {rejected} rejected"
        );
        for (class, c) in &report.classes {
            eprintln!(
                "  {class:<22} total {:>5}  prefab {:>5}  asset {:>5}  rejected {:>5}",
                c.total, c.in_prefab, c.as_asset, c.rejected
            );
        }
        eprintln!(
            "unresolved: {} missing shaders, {} unresolved scripts, {} dropped reference kinds",
            report.missing_shaders.len(),
            report.unresolved_scripts.len(),
            report.dropped_refs.len()
        );
        if let Some((dir, stats)) = &project {
            eprintln!(
                "wrote {} files ({}) to {}",
                stats.files,
                human_size(stats.bytes),
                dir.display()
            );
        }
    }
    Ok(())
}
