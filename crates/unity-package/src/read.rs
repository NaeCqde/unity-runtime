//! Reading packages, from a `.unitypackage` file, its bytes, or an extracted directory.
//!
//! Reading is lenient on purpose: a package made by another tool (or damaged by a copy)
//! must load when the damage is recoverable, and every irregularity is recorded in
//! [`Package::problems`] instead of aborting the read. The archive is accepted both
//! gzipped (what Unity writes) and as a plain ustar tar.

use crate::guid::Guid;
use crate::meta::Meta;
use crate::package::{AssetEntry, Package};
use crate::tar::{read_all, Kind};
use anyhow::{ensure, Context, Result};
use flate2::read::GzDecoder;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

/// Upper bound for the decompressed size of an archive that is read.
const MAX_UNPACKED: u64 = 8 << 30;

/// ustar block size; a tar archive is a whole number of blocks.
const TAR_BLOCK: usize = 512;

impl Package {
    /// Parse an archive: gzip-compressed (magic `1f 8b`) or a plain ustar tar.
    ///
    /// Recoverable damage does not fail the read; it is recorded so [`Package::problems`]
    /// can report it. Unreadable input (bad gzip, bad tar header, data past the end) is an
    /// error. An empty input is an empty package. In detail:
    ///
    /// - Files that are not inside a `<guid>/` directory, and files in a GUID directory
    ///   that are none of `asset`, `asset.meta`, `pathname`, `preview.png`, are skipped and
    ///   recorded (the skipped names are also in [`Package::skipped`]).
    /// - A missing `pathname` becomes `""` and a missing `asset.meta` becomes empty text;
    ///   both are recorded. A missing `asset` is a folder and is not a problem.
    /// - A file name that occurs twice in one GUID directory is recorded and the last one
    ///   wins; a GUID directory that appears twice is recorded.
    /// - `pathname` is taken from its first line (a trailing CR/LF is normal in older
    ///   packages and is not recorded; extra lines are), and non-UTF-8 text is replaced
    ///   byte-wise and recorded.
    pub fn from_bytes(bytes: &[u8]) -> Result<Package> {
        let raw = unpack(bytes)?;
        ensure!(
            raw.len() % TAR_BLOCK == 0,
            "not a tar archive: {} bytes is not a multiple of {TAR_BLOCK}",
            raw.len()
        );
        let mut p = Package::new();
        let mut parts: BTreeMap<Guid, Parts> = BTreeMap::new();
        let mut dirs: BTreeSet<Guid> = BTreeSet::new();
        for e in read_all(&raw)? {
            if e.kind == Kind::Dir {
                collect_dir(&mut p, &mut dirs, &e.name);
                continue;
            }
            let Some((dir, file)) = e.name.split_once('/') else {
                skip_entry(&mut p, &e.name, "not inside a <guid>/ directory");
                continue;
            };
            let Ok(guid) = Guid::parse(dir) else {
                skip_entry(&mut p, &e.name, "not inside a <guid>/ directory");
                continue;
            };
            let name = format!("{guid}/{file}");
            match parts.entry(guid).or_default().store(file, e.data) {
                Stored::Ok => {}
                Stored::Duplicate => {
                    p.push_problem(format!("{name}: appears more than once, the last one wins"));
                }
                Stored::Unknown => skip_entry(&mut p, &name, "unknown file in the GUID directory"),
            }
        }
        for guid in &dirs {
            if !parts.contains_key(guid) {
                p.push_problem(format!("{guid}: GUID directory has no files"));
            }
        }
        for (guid, part) in parts {
            let entry = part.finish(&guid, &mut p.read_problems);
            p.insert_entry(guid, entry);
        }
        Ok(p)
    }

    /// Read a `.unitypackage` file.
    pub fn read(path: impl AsRef<Path>) -> Result<Package> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Package::from_bytes(&bytes).with_context(|| path.display().to_string())
    }

    /// Load an already extracted package directory (`<guid>/{asset,asset.meta,pathname,preview.png}`).
    /// Entries that are not GUID directories are skipped (no problem is recorded: an
    /// extracted directory may hold extra files next to the GUIDs).
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Package> {
        let dir = dir.as_ref();
        let mut p = Package::new();
        for item in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            let item = item?;
            let name = item.file_name().to_string_lossy().into_owned();
            let Ok(guid) = Guid::parse(&name) else {
                p.skipped.push(name);
                continue;
            };
            if !item.file_type()?.is_dir() {
                p.skipped.push(name);
                continue;
            }
            let load = |file: &str| -> Result<Option<Vec<u8>>> {
                let path = item.path().join(file);
                match std::fs::read(&path) {
                    Ok(b) => Ok(Some(b)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(anyhow::anyhow!("{}: {e}", path.display())),
                }
            };
            let part = Parts {
                asset: load("asset")?,
                meta: load("asset.meta")?,
                pathname: load("pathname")?,
                preview: load("preview.png")?,
            };
            let entry = part.finish(&guid, &mut p.read_problems);
            p.insert_entry(guid, entry);
        }
        Ok(p)
    }
}

/// Keep the archive entry in `skipped` and record why it was not used.
fn skip_entry(p: &mut Package, name: &str, why: &str) {
    p.push_problem(format!("{name}: {why} (skipped)"));
    p.skipped.push(name.to_owned());
}

/// A directory entry at the top level: a GUID directory appearing twice is worth a problem.
fn collect_dir(p: &mut Package, dirs: &mut BTreeSet<Guid>, name: &str) {
    match Guid::parse(name) {
        Ok(guid) => {
            if !dirs.insert(guid) {
                p.push_problem(format!("{guid}: GUID directory appears more than once"));
            }
        }
        Err(_) if name.is_empty() => {}
        Err(_) => p.push_problem(format!(
            "{name}: directory is not named by a guid (ignored)"
        )),
    }
}

fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut raw = Vec::new();
        GzDecoder::new(bytes)
            .take(MAX_UNPACKED + 1)
            .read_to_end(&mut raw)
            .context("decompressing the package")?;
        ensure!(
            raw.len() as u64 <= MAX_UNPACKED,
            "the decompressed package is larger than {MAX_UNPACKED} bytes"
        );
        Ok(raw)
    } else {
        ensure!(
            bytes.len() as u64 <= MAX_UNPACKED,
            "the package is larger than {MAX_UNPACKED} bytes"
        );
        Ok(bytes.to_vec())
    }
}

/// What happened to one file of a GUID directory.
enum Stored {
    /// Accepted.
    Ok,
    /// Accepted, replacing an earlier file of the same name.
    Duplicate,
    /// Not one of the four known names; not stored.
    Unknown,
}

/// The files of one GUID directory, still in the order they arrived.
#[derive(Default)]
struct Parts {
    asset: Option<Vec<u8>>,
    meta: Option<Vec<u8>>,
    pathname: Option<Vec<u8>>,
    preview: Option<Vec<u8>>,
}

impl Parts {
    fn store(&mut self, file: &str, data: Vec<u8>) -> Stored {
        let slot = match file {
            "asset" => &mut self.asset,
            "asset.meta" => &mut self.meta,
            "pathname" => &mut self.pathname,
            "preview.png" => &mut self.preview,
            _ => return Stored::Unknown,
        };
        let duplicate = slot.is_some();
        *slot = Some(data);
        if duplicate {
            Stored::Duplicate
        } else {
            Stored::Ok
        }
    }

    fn finish(self, guid: &Guid, problems: &mut Vec<String>) -> AssetEntry {
        let pathname = match self.pathname {
            Some(raw) => pathname_text(guid, &raw, problems),
            None => {
                problems.push(format!("{guid}/pathname: missing"));
                String::new()
            }
        };
        let meta = match self.meta {
            Some(raw) => Meta::from_text(text_lossy(guid, "asset.meta", &raw, problems)),
            None => {
                problems.push(format!("{guid}/asset.meta: missing"));
                Meta::from_text(String::new())
            }
        };
        if self.asset.as_ref().is_some_and(|a| a.is_empty()) {
            problems.push(format!("{guid}/asset: empty file"));
        }
        AssetEntry {
            asset_bytes: self.asset,
            meta,
            pathname,
            preview: self.preview,
        }
    }
}

/// The `pathname` file: first line only (older Unity versions end it with a newline, and a
/// CRLF is treated the same), lossy when it is not UTF-8.
fn pathname_text(guid: &Guid, raw: &[u8], problems: &mut Vec<String>) -> String {
    let text = text_lossy(guid, "pathname", raw, problems);
    let extra = text.lines().skip(1).filter(|l| !l.is_empty()).count();
    if extra > 0 {
        problems.push(format!(
            "{guid}/pathname: {extra} extra line(s), kept the first"
        ));
    }
    text.lines().next().unwrap_or("").to_owned()
}

/// Decode a text file, replacing invalid bytes and recording that instead of failing.
fn text_lossy(guid: &Guid, file: &str, raw: &[u8], problems: &mut Vec<String>) -> String {
    match std::str::from_utf8(raw) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            problems.push(format!("{guid}/{file}: not UTF-8, invalid bytes replaced"));
            String::from_utf8_lossy(raw).into_owned()
        }
    }
}
