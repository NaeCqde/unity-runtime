//! `unity-asset map`: build `shader-map.json` and `script-map.json` from what a project folder or an
//! archive holds.
//!
//! A shader is known by the `Shader "Name"` it declares, a script by `namespace N { class C }`
//! (`N.C`); the GUID comes from the `.meta` beside the file. The file ids are Unity's fixed ones
//! (a `.shader` is `4800000`, a MonoScript `11500000`).
//!
//! The inputs are the places an avatar's shaders and scripts arrive from in practice: a Unity
//! project's `Assets` folder (as opened in the editor), a `.unitypackage`, or a `.zip` from a
//! shop. A `.rar` has to be unpacked first.

use crate::error::CliError;
use crate::output::{human_size, print_json};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use unity_package::Package;

/// Fixed file id of a `.shader` main object.
const SHADER_FILE_ID: i64 = 4_800_000;
/// Fixed file id of a `.cs` (MonoScript) main object.
const SCRIPT_FILE_ID: i64 = 11_500_000;

/// One table row: the GUID and file id a name points at.
#[derive(Clone, PartialEq, Eq)]
struct Row {
    guid: String,
    file_id: i64,
}

/// What the inputs hold, before the maps are written.
#[derive(Default)]
struct Table {
    shaders: BTreeMap<String, Row>,
    scripts: BTreeMap<String, Row>,
    /// Files with no name to take (a `.shader` that declares none, a `.cs` with no class).
    unnamed: usize,
    /// Files picked up without a `.meta` beside them.
    without_meta: usize,
    /// Names seen again with a different GUID; the first one wins.
    conflicts: usize,
}

impl Table {
    /// Add one row unless the name is taken (a different GUID counts as a conflict).
    fn insert(&mut self, name: String, row: Row, shaders: bool) {
        let rows = if shaders {
            &mut self.shaders
        } else {
            &mut self.scripts
        };
        match rows.get(&name) {
            Some(old) if old.guid != row.guid => self.conflicts += 1,
            Some(_) => {}
            None => {
                rows.insert(name, row);
            }
        }
    }

    /// Read an existing map on top of what was scanned.
    fn merge(&mut self, path: &Path, shaders: bool) -> Result<()> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        self.merge_text(&text, &path.display().to_string(), shaders)
    }

    /// Read an existing map (as text) on top of what was scanned.
    fn merge_text(&mut self, text: &str, label: &str, shaders: bool) -> Result<()> {
        let doc: Value = serde_json::from_str(text)
            .with_context(|| format!("{label}: the map is not valid JSON"))?;
        let Value::Object(obj) = doc else {
            bail!("{label}: the map must be a JSON object");
        };
        let default_id = if shaders {
            SHADER_FILE_ID
        } else {
            SCRIPT_FILE_ID
        };
        for (name, value) in obj {
            let (guid, file_id) = match &value {
                Value::String(g) => (g.clone(), default_id),
                Value::Object(o) => (
                    o.get("guid")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| anyhow::anyhow!("{label}: `{name}` has no \"guid\""))?,
                    o.get("fileID")
                        .and_then(Value::as_i64)
                        .unwrap_or(default_id),
                ),
                _ => bail!("{label}: `{name}` is not a string or an object"),
            };
            self.insert(name, Row { guid, file_id }, shaders);
        }
        Ok(())
    }

    /// A table as the JSON object the restore reads, ordered by name.
    ///
    /// Written as one entry per line with `"guid"` first, the shape the shipped `data/` files
    /// have, so regenerating them diffs only on what changed.
    fn to_text(rows: &BTreeMap<String, Row>) -> String {
        let mut out = String::from("{");
        for (i, (name, row)) in rows.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            // Both the name and the GUID come from files the caller may not control (a
            // `.meta` inside a downloaded `.unitypackage` or `.zip`), so they are JSON-escaped
            // rather than pasted in: a GUID containing a quote must not be able to add keys.
            let key = serde_json::to_string(name).unwrap_or_default();
            let guid = serde_json::to_string(&row.guid).unwrap_or_default();
            out.push_str(&format!(
                "\n  {key}: {{\"guid\": {guid}, \"fileID\": {}}}",
                row.file_id
            ));
        }
        if !rows.is_empty() {
            out.push('\n');
        }
        out.push_str("}\n");
        out
    }
}

/// What one input contributed.
struct Scanned {
    path: String,
    kind: &'static str,
    shaders: usize,
    scripts: usize,
}

/// The name after `Shader "` in a `.shader`, or `None` when it declares none.
///
/// Only a line that starts with `Shader` counts, so a commented-out declaration is not taken.
fn shader_name(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("//") {
            continue;
        }
        let Some(rest) = line.strip_prefix("Shader") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('"') else {
            continue;
        };
        let end = rest.find('"')?;
        let name = rest.get(..end)?.trim();
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    None
}

/// The `namespace N` of a `.cs`, if it has one.
fn namespace_of(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("//") {
            continue;
        }
        let Some(rest) = line.strip_prefix("namespace") else {
            continue;
        };
        let rest = rest.trim_start();
        let end = rest
            .find(|c: char| c == '{' || c == ';' || c.is_whitespace())
            .unwrap_or(rest.len());
        let name = rest.get(..end).unwrap_or_default().trim();
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    None
}

/// The first `class X` (or `struct`, `interface`) a `.cs` declares.
fn class_of(text: &str) -> Option<String> {
    for line in text.lines() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        for keyword in ["class", "struct", "interface"] {
            let Some(pos) = line.find(keyword) else {
                continue;
            };
            let before = line.get(..pos).unwrap_or_default();
            // `abstract class` and the like are fine; `Someclass` is not a declaration.
            if before
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let rest = line
                .get(pos + keyword.len()..)
                .unwrap_or_default()
                .trim_start();
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let name = rest.get(..end).unwrap_or_default();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    None
}

/// The GUID named in a `.meta` text (its `guid:` line).
fn guid_of_meta(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("guid:") {
            let guid = rest.trim();
            if !guid.is_empty() {
                return Some(guid.to_owned());
            }
        }
    }
    None
}

/// Add one asset (a `.shader` or a `.cs`) with the `.meta` that belongs to it.
fn take_asset(
    path: &str,
    bytes: &[u8],
    meta: Option<&str>,
    table: &mut Table,
    scanned: &mut Scanned,
) {
    let lower = path.to_ascii_lowercase();
    let is_shader = lower.ends_with(".shader");
    if !is_shader && !lower.ends_with(".cs") {
        return;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let name = if is_shader {
        shader_name(text)
    } else {
        match (namespace_of(text), class_of(text)) {
            (Some(ns), Some(class)) => Some(format!("{ns}.{class}")),
            (None, Some(class)) => Some(class),
            _ => None,
        }
    };
    let Some(name) = name else {
        table.unnamed += 1;
        return;
    };
    let Some(guid) = meta.and_then(guid_of_meta) else {
        table.without_meta += 1;
        return;
    };
    let row = Row {
        guid,
        file_id: if is_shader {
            SHADER_FILE_ID
        } else {
            SCRIPT_FILE_ID
        },
    };
    table.insert(name, row, is_shader);
    if is_shader {
        scanned.shaders += 1;
    } else {
        scanned.scripts += 1;
    }
}

/// Walk `dir`, taking every `.shader` / `.cs` with the `.meta` beside it.
fn scan_dir(dir: &Path, table: &mut Table, scanned: &mut Scanned) -> Result<()> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?
        {
            let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .with_context(|| format!("reading {}", path.display()))?;
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let (suffix, meta_suffix) = if lower.ends_with(".shader") {
                (".shader", ".shader.meta")
            } else if lower.ends_with(".cs") {
                (".cs", ".cs.meta")
            } else {
                continue;
            };
            let stem = name.get(..name.len() - suffix.len()).unwrap_or(name);
            let meta_path = path.with_file_name(format!("{stem}{meta_suffix}"));
            let bytes =
                std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            let meta = std::fs::read_to_string(&meta_path).ok();
            take_asset(name, &bytes, meta.as_deref(), table, scanned);
        }
    }
    Ok(())
}

/// Read a `.unitypackage`: every entry with its pathname and `.meta`.
fn scan_package(bytes: &[u8], label: &str, table: &mut Table, scanned: &mut Scanned) -> Result<()> {
    let package = Package::from_bytes(bytes).with_context(|| format!("parsing {label}"))?;
    for (_, entry) in package.entries() {
        let Some(asset) = entry.asset_bytes.as_deref() else {
            continue;
        };
        take_asset(
            &entry.pathname,
            asset,
            Some(entry.meta.text()),
            table,
            scanned,
        );
    }
    Ok(())
}

/// Read a `.zip`: every `.shader` / `.cs` entry, with `X.meta` beside it.
fn scan_zip(path: &Path, table: &mut Table, scanned: &mut Scanned) -> Result<()> {
    /// The most a zip may expand to while being scanned. Shaders, scripts and their metas are
    /// small; a header claiming terabytes (a zip bomb) would otherwise be read into memory.
    const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).with_context(|| format!("reading {}", path.display()))?;
    let mut assets: Vec<(String, Vec<u8>)> = Vec::new();
    let mut metas: BTreeMap<String, String> = BTreeMap::new();
    let mut read_total: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .with_context(|| format!("reading {}", path.display()))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_owned();
        let lower = name.to_ascii_lowercase();
        let wanted = lower.ends_with(".meta")
            || lower.ends_with(".shader")
            || lower.ends_with(".cs")
            || lower.ends_with(".shader.meta")
            || lower.ends_with(".cs.meta");
        if !wanted {
            continue;
        }
        let mut buf = Vec::new();
        // Read at most one byte past the budget, so an oversized entry is noticed rather than
        // silently truncated (which would hide a bomb).
        let limit = MAX_SCAN_BYTES.saturating_sub(read_total) + 1;
        if entry.by_ref().take(limit).read_to_end(&mut buf).is_err() {
            continue;
        }
        read_total += buf.len() as u64;
        if read_total > MAX_SCAN_BYTES {
            bail!(
                "{}: the entries to read expand past {} MiB; refusing to unpack that much",
                path.display(),
                MAX_SCAN_BYTES / (1024 * 1024)
            );
        }
        if lower.ends_with(".meta") {
            if let Ok(text) = String::from_utf8(buf) {
                metas.insert(name, text);
            }
        } else {
            assets.push((name, buf));
        }
    }
    for (name, bytes) in assets {
        let meta = metas.get(&format!("{name}.meta"));
        take_asset(&name, &bytes, meta.map(String::as_str), table, scanned);
    }
    Ok(())
}

/// Scan one input, whatever its kind.
fn scan(input: &Path, table: &mut Table) -> Result<Scanned> {
    let lower = input.display().to_string().to_ascii_lowercase();
    let mut scanned = Scanned {
        path: input.display().to_string(),
        kind: "",
        shaders: 0,
        scripts: 0,
    };
    if input.is_dir() {
        scan_dir(input, table, &mut scanned)?;
        scanned.kind = "folder";
        return Ok(scanned);
    }
    if lower.ends_with(".unitypackage") {
        let bytes = std::fs::read(input).with_context(|| format!("reading {}", input.display()))?;
        scan_package(&bytes, &input.display().to_string(), table, &mut scanned)?;
        scanned.kind = "package";
        return Ok(scanned);
    }
    if lower.ends_with(".zip") {
        scan_zip(input, table, &mut scanned)?;
        scanned.kind = "zip";
        return Ok(scanned);
    }
    if lower.ends_with(".rar") {
        bail!(
            "{}: a .rar cannot be read; unpack it first (unrar x / 7z x) and pass the folder",
            input.display()
        );
    }
    Err(anyhow::Error::new(CliError::usage(format!(
        "{}: expected a folder, a .unitypackage or a .zip",
        input.display()
    ))))
}

/// Write one map, returning what was written.
fn write_map(dir: &Path, name: &str, value: &str) -> Result<(PathBuf, u64)> {
    let path = dir.join(name);
    std::fs::write(&path, value).with_context(|| format!("writing {}", path.display()))?;
    Ok((path, value.len() as u64))
}

/// Run `unity-asset map`.
pub async fn run(
    inputs: &[PathBuf],
    out: Option<&Path>,
    shader_map: Option<&Path>,
    script_map: Option<&Path>,
    json: bool,
) -> Result<()> {
    if inputs.is_empty() {
        bail!("map needs at least one input");
    }
    let dir = out.unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;

    let mut table = Table::default();
    let mut scanned = Vec::new();
    for input in inputs {
        scanned.push(scan(input, &mut table)?);
    }
    if let Some(p) = shader_map {
        table.merge(p, true)?;
    }
    if let Some(p) = script_map {
        table.merge(p, false)?;
    }

    let (shader_path, shader_bytes) =
        write_map(dir, "shader-map.json", &Table::to_text(&table.shaders))?;
    let (script_path, script_bytes) =
        write_map(dir, "script-map.json", &Table::to_text(&table.scripts))?;

    if json {
        print_json(&json!({
            "shaderMap": {
                "path": shader_path.display().to_string(),
                "bytes": shader_bytes,
                "count": table.shaders.len(),
            },
            "scriptMap": {
                "path": script_path.display().to_string(),
                "bytes": script_bytes,
                "count": table.scripts.len(),
            },
            "inputs": scanned
                .iter()
                .map(|s| json!({
                    "path": s.path,
                    "kind": s.kind,
                    "shaders": s.shaders,
                    "scripts": s.scripts,
                }))
                .collect::<Vec<_>>(),
            "withoutMeta": table.without_meta,
            "unnamed": table.unnamed,
            "conflicts": table.conflicts,
        }))?;
        return Ok(());
    }
    for s in &scanned {
        eprintln!(
            "{} ({}): {} shader, {} script",
            s.path, s.kind, s.shaders, s.scripts
        );
    }
    if table.without_meta > 0 {
        eprintln!("{} files with no .meta", table.without_meta);
    }
    if table.unnamed > 0 {
        eprintln!("{} files with no name to take", table.unnamed);
    }
    if table.conflicts > 0 {
        eprintln!(
            "{} names seen with a different GUID (the first kept)",
            table.conflicts
        );
    }
    eprintln!(
        "wrote {} ({}), {} entries",
        shader_path.display(),
        human_size(shader_bytes),
        table.shaders.len()
    );
    eprintln!(
        "wrote {} ({}), {} entries",
        script_path.display(),
        human_size(script_bytes),
        table.scripts.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_name_a_shader_declares() {
        assert_eq!(
            shader_name("Shader \"Poiyomi Toon\" {\n}\n").as_deref(),
            Some("Poiyomi Toon")
        );
        assert_eq!(
            shader_name("// Shader \"Old\"\nShader   \".poiyomi/x\" {}\n").as_deref(),
            Some(".poiyomi/x")
        );
        assert_eq!(shader_name("{\n}\n"), None);
    }

    #[test]
    fn takes_namespace_and_class() {
        let text = "namespace Poiyomi {\n  public class Extras {\n  }\n}\n";
        assert_eq!(namespace_of(text).as_deref(), Some("Poiyomi"));
        assert_eq!(class_of(text).as_deref(), Some("Extras"));
        assert_eq!(namespace_of("using System;\n").as_deref(), None);
        assert_eq!(class_of("// class Gone\n").as_deref(), None);
    }

    #[test]
    fn keeps_the_first_guid_of_a_name() {
        let mut table = Table::default();
        let a = Row {
            guid: "a".into(),
            file_id: SCRIPT_FILE_ID,
        };
        let b = Row {
            guid: "b".into(),
            file_id: SCRIPT_FILE_ID,
        };
        table.insert("N.C".into(), a.clone(), false);
        table.insert("N.C".into(), b, false);
        assert_eq!(table.scripts.len(), 1);
        assert_eq!(table.scripts["N.C"].guid, "a");
        assert_eq!(table.conflicts, 1);
    }

    /// A GUID or name taken from an untrusted `.meta` must not be able to break the map's JSON
    /// (or add rows of its own); it has to come back as the same string.
    #[test]
    fn escapes_names_and_guids_from_untrusted_metas() {
        let mut table = Table::default();
        let guid = "x\", \"Injected\": {\"guid\": \"y".to_owned();
        table.insert(
            "Bad\"Name".into(),
            Row {
                guid: guid.clone(),
                file_id: SHADER_FILE_ID,
            },
            true,
        );
        let text = Table::to_text(&table.shaders);
        let doc: Value = serde_json::from_str(&text).expect("the map must stay valid JSON");
        let obj = doc.as_object().unwrap();
        assert_eq!(obj.len(), 1);
        let row = obj["Bad\"Name"].as_object().unwrap();
        assert_eq!(row["guid"].as_str(), Some(guid.as_str()));
    }
}
