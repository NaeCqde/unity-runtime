//! Build the shader and script tables ([`RefMap`]) from what a project or an archive holds.
//!
//! The inputs are the places an avatar's shaders and scripts arrive from in practice: a Unity
//! project's `Assets` folder (as the editor sees it), a `.unitypackage`, or a `.zip` from a
//! shop. A `.rar` has to be unpacked first.
//!
//! A shader is known by the `Shader "Name"` it declares, a script by `namespace N { class C }`
//! (`N.C`); the GUID is the one in the `.meta` beside the file. Unity's fixed file ids apply
//! ([`SHADER_FILE_ID`], [`SCRIPT_FILE_ID`]). A name seen twice with different GUIDs keeps the
//! first and counts the rest: a wrong GUID wires an asset to the wrong shader, which is worse
//! than leaving it unresolved.

use crate::maps::{AssetRef, RefMap, SCRIPT_FILE_ID, SHADER_FILE_ID};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::Path;
use unity_asset_package::{Guid, Package};

/// What one input contributed.
#[derive(Clone, Debug)]
pub struct Input {
    /// The input as it was given.
    pub path: String,
    /// `folder`, `package` or `zip`.
    pub kind: &'static str,
    /// Shader rows taken from it.
    pub shaders: usize,
    /// Script rows taken from it.
    pub scripts: usize,
}

/// The outcome of a build.
#[derive(Debug, Default)]
pub struct Built {
    /// Shader rows.
    pub shaders: RefMap,
    /// Script rows.
    pub scripts: RefMap,
    /// The inputs, in the order they were scanned.
    pub inputs: Vec<Input>,
    /// Files picked up with no `.meta` beside them.
    pub without_meta: usize,
    /// Files with no name to take (a `.shader` declaring none, a `.cs` with no class).
    pub unnamed: usize,
    /// Names seen again with a different GUID; the first one was kept.
    pub conflicts: usize,
    /// `.meta` files whose GUID is not 32 hex characters; skipped.
    pub bad_guid: usize,
}

/// Collects rows from a series of inputs.
#[derive(Debug, Default)]
pub struct Builder {
    shaders: RefMap,
    scripts: RefMap,
    base_shaders: RefMap,
    base_scripts: RefMap,
    inputs: Vec<Input>,
    without_meta: usize,
    unnamed: usize,
    conflicts: usize,
    bad_guid: usize,
}

impl Builder {
    /// A builder with no rows.
    pub fn new() -> Builder {
        Builder::default()
    }

    /// Start from tables that are already known; a row scanned later wins.
    pub fn with_base(mut self, shaders: Option<&RefMap>, scripts: Option<&RefMap>) -> Builder {
        if let Some(shaders) = shaders {
            self.base_shaders.extend(shaders.clone());
        }
        if let Some(scripts) = scripts {
            self.base_scripts.extend(scripts.clone());
        }
        self
    }

    /// Scan one input: a folder, a `.unitypackage` or a `.zip`.
    pub fn scan(&mut self, path: &Path) -> Result<Input> {
        let label = path.display().to_string();
        let lower = label.to_ascii_lowercase();
        if path.is_dir() {
            let mut input = Input {
                path: label,
                kind: "folder",
                shaders: 0,
                scripts: 0,
            };
            self.scan_dir(path, &mut input)?;
            self.inputs.push(input.clone());
            return Ok(input);
        }
        if lower.ends_with(".unitypackage") {
            let bytes =
                std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            self.scan_bytes(&bytes, &label)
        } else if lower.ends_with(".zip") {
            self.scan_zip(path)
        } else if lower.ends_with(".rar") {
            bail!(
                "{}: a .rar cannot be read; unpack it first (unrar x / 7z x) and pass the folder",
                path.display()
            )
        } else {
            bail!(
                "{}: expected a folder, a .unitypackage or a .zip",
                path.display()
            )
        }
    }

    /// Scan a `.unitypackage` held in memory (an input read from stdin).
    pub fn scan_bytes(&mut self, bytes: &[u8], label: &str) -> Result<Input> {
        let mut input = Input {
            path: label.to_owned(),
            kind: "package",
            shaders: 0,
            scripts: 0,
        };
        let package = Package::from_bytes(bytes).with_context(|| format!("parsing {label}"))?;
        for (_, entry) in package.entries() {
            let Some(asset) = entry.asset_bytes.as_deref() else {
                continue;
            };
            self.take_asset(&entry.pathname, asset, Some(entry.meta.text()), &mut input);
        }
        self.inputs.push(input.clone());
        Ok(input)
    }

    /// Scan a `.zip`.
    #[cfg(feature = "zip")]
    pub fn scan_zip(&mut self, path: &Path) -> Result<Input> {
        use std::io::Read;
        /// The most a zip may expand to while being scanned. Shaders, scripts and their metas
        /// are small; a header claiming terabytes (a zip bomb) would otherwise be read into
        /// memory.
        const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;
        let label = path.display().to_string();
        let mut input = Input {
            path: label.clone(),
            kind: "zip",
            shaders: 0,
            scripts: 0,
        };
        let file =
            std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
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
            let wanted =
                lower.ends_with(".meta") || lower.ends_with(".shader") || lower.ends_with(".cs");
            if !wanted {
                continue;
            }
            let mut buf = Vec::new();
            // Read at most one byte past the budget, so an oversized entry is noticed rather
            // than silently truncated (which would hide a bomb).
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
            self.take_asset(&name, &bytes, meta.map(String::as_str), &mut input);
        }
        self.inputs.push(input.clone());
        Ok(input)
    }

    /// Scan a `.zip`; the build has no zip support.
    #[cfg(not(feature = "zip"))]
    pub fn scan_zip(&mut self, path: &Path) -> Result<Input> {
        bail!(
            "{}: this build cannot read a .zip; unpack it and pass the folder",
            path.display()
        )
    }

    /// Walk `dir`, taking every `.shader` / `.cs` with the `.meta` beside it.
    fn scan_dir(&mut self, dir: &Path, input: &mut Input) -> Result<()> {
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
                let meta_suffix = if lower.ends_with(".shader") {
                    ".shader.meta"
                } else if lower.ends_with(".cs") {
                    ".cs.meta"
                } else {
                    continue;
                };
                let stem = name
                    .get(..name.len() - (meta_suffix.len() - ".meta".len()))
                    .unwrap_or(name);
                let meta_path = path.with_file_name(format!("{stem}{meta_suffix}"));
                let bytes =
                    std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
                let meta = std::fs::read_to_string(&meta_path).ok();
                self.take_asset(name, &bytes, meta.as_deref(), input);
            }
        }
        Ok(())
    }

    /// Add one asset (a `.shader` or a `.cs`) with the `.meta` that belongs to it.
    fn take_asset(&mut self, path: &str, bytes: &[u8], meta: Option<&str>, input: &mut Input) {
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
            self.unnamed += 1;
            return;
        };
        let Some(guid) = meta.and_then(guid_of_meta) else {
            self.without_meta += 1;
            return;
        };
        let Ok(guid) = Guid::parse(&guid) else {
            self.bad_guid += 1;
            return;
        };
        let row = AssetRef {
            guid,
            file_id: if is_shader {
                SHADER_FILE_ID
            } else {
                SCRIPT_FILE_ID
            },
        };
        let map = if is_shader {
            &mut self.shaders
        } else {
            &mut self.scripts
        };
        if let Some(old) = map.get(&name) {
            if old.guid != row.guid {
                self.conflicts += 1;
            }
            return;
        }
        map.insert_if_absent(&name, row);
        if is_shader {
            input.shaders += 1;
        } else {
            input.scripts += 1;
        }
    }

    /// Finish: the tables and what was skipped.
    pub fn finish(self) -> Built {
        // The base tables only fill the names the scan did not find: a row read from the
        // input has to win, or `map` would keep the shipped GUID for a local shader.
        let mut shaders = self.shaders;
        for (name, row) in self.base_shaders.iter() {
            shaders.insert_if_absent(name, row.clone());
        }
        let mut scripts = self.scripts;
        for (name, row) in self.base_scripts.iter() {
            scripts.insert_if_absent(name, row.clone());
        }
        Built {
            shaders,
            scripts,
            inputs: self.inputs,
            without_meta: self.without_meta,
            unnamed: self.unnamed,
            conflicts: self.conflicts,
            bad_guid: self.bad_guid,
        }
    }
}

/// A table as the JSON text the restore reads: one entry per line, `guid` first, so a
/// regenerated `data/*.json` diffs only on what changed.
///
/// The GUIDs are validated 32-hex strings, so they cannot break the document; names are
/// escaped.
pub fn to_text(map: &RefMap) -> String {
    let mut out = String::from("{");
    for (i, (name, row)) in map.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let key = serde_json::to_string(name).unwrap_or_default();
        out.push_str(&format!(
            "\n  {key}: {{\"guid\": \"{}\", \"fileID\": {}}}",
            row.guid.as_str(),
            row.file_id
        ));
    }
    if !map.is_empty() {
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// The name after `Shader "` in a `.shader`, or `None` when it declares none.
///
/// Only a line that starts with `Shader` counts, so a commented-out declaration is not taken.
pub fn shader_name(text: &str) -> Option<String> {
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
pub fn namespace_of(text: &str) -> Option<String> {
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
pub fn class_of(text: &str) -> Option<String> {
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
pub fn guid_of_meta(text: &str) -> Option<String> {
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
        assert_eq!(
            class_of("public class Plain { }\n").as_deref(),
            Some("Plain")
        );
    }

    #[test]
    fn keeps_the_first_guid_of_a_name() {
        let mut builder = Builder::new();
        let mut input = Input {
            path: "test".into(),
            kind: "folder",
            shaders: 0,
            scripts: 0,
        };
        let meta_a = "guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
        let meta_b = "guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n";
        builder.take_asset(
            "A.cs",
            b"namespace N { class C {} }",
            Some(meta_a),
            &mut input,
        );
        builder.take_asset(
            "B.cs",
            b"namespace N { class C {} }",
            Some(meta_b),
            &mut input,
        );
        let built = builder.finish();
        assert_eq!(built.scripts.len(), 1);
        assert_eq!(
            built.scripts.get("N.C").unwrap().guid.as_str(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(built.conflicts, 1);
    }

    #[test]
    fn a_scanned_row_wins_over_the_base() {
        let mut base = RefMap::default();
        base.insert_if_absent(
            "N.C",
            AssetRef {
                guid: Guid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
                file_id: SCRIPT_FILE_ID,
            },
        );
        base.insert_if_absent(
            "Base.Only",
            AssetRef {
                guid: Guid::parse("cccccccccccccccccccccccccccccccc").unwrap(),
                file_id: SCRIPT_FILE_ID,
            },
        );
        let mut builder = Builder::new().with_base(None, Some(&base));
        let mut input = Input {
            path: "test".into(),
            kind: "folder",
            shaders: 0,
            scripts: 0,
        };
        builder.take_asset(
            "A.cs",
            b"namespace N { class C {} }",
            Some("guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n"),
            &mut input,
        );
        let built = builder.finish();
        assert_eq!(
            built.scripts.get("N.C").unwrap().guid.as_str(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        );
        assert_eq!(
            built.scripts.get("Base.Only").unwrap().guid.as_str(),
            "cccccccccccccccccccccccccccccccc"
        );
    }

    #[test]
    fn skips_a_guid_that_is_not_one() {
        let mut builder = Builder::new();
        let mut input = Input {
            path: "test".into(),
            kind: "folder",
            shaders: 0,
            scripts: 0,
        };
        builder.take_asset(
            "A.shader",
            b"Shader \"X\" {}",
            Some("guid: not-a-guid\n"),
            &mut input,
        );
        let built = builder.finish();
        assert!(built.shaders.is_empty());
        assert_eq!(built.bad_guid, 1);
    }

    #[test]
    fn writes_one_entry_per_line() {
        let mut map = RefMap::default();
        map.insert_if_absent(
            "A\"B",
            AssetRef {
                guid: Guid::parse("0123456789abcdef0123456789abcdef").unwrap(),
                file_id: SHADER_FILE_ID,
            },
        );
        let text = to_text(&map);
        let doc: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(doc["A\"B"]["fileID"], SHADER_FILE_ID);
        assert!(text.starts_with("{\n  "));
    }
}
