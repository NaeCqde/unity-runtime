//! The `.unitypackage` container: a gzip-compressed tar whose top level holds one directory
//! per asset GUID with the files `asset`, `asset.meta`, `pathname` and optionally
//! `preview.png`. Folders have no `asset` file.

use crate::guid::Guid;
use crate::meta::Meta;
use crate::tar::TarWriter;
use crate::validate::validate_pathname;
use anyhow::{bail, Context, Result};
use flate2::{write::GzEncoder, Compression};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

/// The mtime stamped on every entry unless [`Package::set_mtime`] says otherwise
/// (2024-01-01T00:00:00Z); fixed so repeated runs give identical archives.
pub const DEFAULT_MTIME: u64 = 1_704_067_200;

/// Everything stored under one GUID directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetEntry {
    /// The `asset` file; `None` for folders.
    pub asset_bytes: Option<Vec<u8>>,
    /// The `asset.meta` file.
    pub meta: Meta,
    /// The `pathname` file: the project path, e.g. `Assets/Foo/bar.prefab`.
    pub pathname: String,
    /// The optional `preview.png`.
    pub preview: Option<Vec<u8>>,
}

/// A set of assets keyed by GUID. Iteration, and therefore the written archive, is ordered
/// by GUID.
#[derive(Clone, Debug)]
pub struct Package {
    /// The assets; insertion order is the GUID order, which is also the write order.
    pub(crate) entries: BTreeMap<Guid, AssetEntry>,
    /// `pathname` -> GUID, maintained on every change so a CLI can resolve `Assets/...`
    /// without a scan. When a damaged package gives two entries the same pathname, the
    /// smaller GUID wins, so the lookup does not depend on insertion order.
    pub(crate) by_path: BTreeMap<String, Guid>,
    /// Archive entries that were read but are not part of any GUID directory.
    pub(crate) skipped: Vec<String>,
    /// Irregularities found while reading, reported by [`Package::problems`].
    pub(crate) read_problems: Vec<String>,
    mtime: u64,
}

impl Default for Package {
    fn default() -> Self {
        Package::new()
    }
}

impl Package {
    /// An empty package.
    pub fn new() -> Package {
        Package {
            entries: BTreeMap::new(),
            by_path: BTreeMap::new(),
            skipped: Vec::new(),
            read_problems: Vec::new(),
            mtime: DEFAULT_MTIME,
        }
    }

    /// Set the mtime written to every tar entry (seconds since the epoch).
    pub fn set_mtime(&mut self, mtime: u64) {
        self.mtime = mtime;
    }

    /// Add an asset; fails when the GUID is already present or the meta names another GUID.
    pub fn add_asset(&mut self, guid: Guid, entry: AssetEntry) -> Result<()> {
        if self.entries.contains_key(&guid) {
            bail!("duplicate guid {guid}");
        }
        if let Some(g) = entry.meta.guid() {
            if g != guid {
                bail!("meta of {} names guid {g}, expected {guid}", entry.pathname);
            }
        }
        self.insert_entry(guid, entry);
        Ok(())
    }

    /// Add a folder (`folderAsset: yes` meta, no `asset` file).
    pub fn add_folder(&mut self, guid: Guid, pathname: &str) -> Result<()> {
        self.add_asset(
            guid,
            AssetEntry {
                asset_bytes: None,
                meta: Meta::folder(&guid),
                pathname: pathname.to_owned(),
                preview: None,
            },
        )
    }

    /// The entry of `guid`.
    pub fn get(&self, guid: &Guid) -> Option<&AssetEntry> {
        self.entries.get(guid)
    }

    /// All entries in GUID order.
    pub fn entries(&self) -> impl Iterator<Item = (&Guid, &AssetEntry)> {
        self.entries.iter()
    }

    /// `pathname` -> GUID for every entry, in pathname order. Use [`Package::get_by_path`]
    /// to resolve a path to its entry.
    pub fn by_path(&self) -> &BTreeMap<String, Guid> {
        &self.by_path
    }

    /// The entry whose `pathname` is exactly `pathname`, if any.
    pub fn get_by_path(&self, pathname: &str) -> Option<&AssetEntry> {
        self.by_path
            .get(pathname)
            .and_then(|guid| self.entries.get(guid))
    }

    /// The folder entries, i.e. those without an `asset` file (`asset_bytes: None`), in
    /// GUID order.
    pub fn folders(&self) -> impl Iterator<Item = (&Guid, &AssetEntry)> {
        self.entries.iter().filter(|(_, e)| e.asset_bytes.is_none())
    }

    /// Number of assets (folders included).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the package has no assets.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Archive entries that were read but are not part of any GUID directory
    /// (kept out of the package, listed here).
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// Remove the entry of `guid`, returning it; the path index is updated.
    pub fn remove(&mut self, guid: &Guid) -> Option<AssetEntry> {
        let entry = self.entries.remove(guid)?;
        self.index_drop(*guid, &entry.pathname);
        Some(entry)
    }

    /// Change the project path of `guid`. The pathname must be non-empty, use forward
    /// slashes, start with `Assets/`, have no `.`/`..`/empty segment and no trailing slash,
    /// and must not be used by another entry. The path index is updated.
    pub fn set_pathname(&mut self, guid: &Guid, pathname: impl Into<String>) -> Result<()> {
        let pathname = pathname.into();
        validate_pathname(&pathname)?;
        let Some(old) = self.entries.get(guid).map(|e| e.pathname.clone()) else {
            bail!("no entry for guid {guid}");
        };
        if old == pathname {
            return Ok(());
        }
        if let Some((other, _)) = self
            .entries
            .iter()
            .find(|(g, e)| **g != *guid && e.pathname == pathname)
        {
            bail!("pathname {pathname:?} is already used by guid {other}");
        }
        // Move the entry first, so the index repair below scans the final state.
        if let Some(e) = self.entries.get_mut(guid) {
            e.pathname = pathname.clone();
        }
        self.index_drop(*guid, &old);
        self.index_add(*guid, &pathname);
        Ok(())
    }

    /// Serialize to a gzipped ustar archive. Per GUID: the directory entry, then `asset`,
    /// `asset.meta`, `pathname`, `preview.png`.
    ///
    /// The output is a pure function of the content: entries ordered by GUID, one fixed
    /// mtime, uid/gid 0, mode 0755/0644, and a gzip header without a timestamp. Tar names
    /// are `<guid>/<file>` (at most 38 bytes), so the ustar name field (100 bytes) is never
    /// the limiting factor; a longer name would go to the ustar `prefix` field (up to 155 +
    /// 100 bytes) and anything past that is an error rather than a truncated archive.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut tar = TarWriter::new(self.mtime);
        for (guid, e) in &self.entries {
            tar.dir(guid.as_str())?;
            if let Some(a) = &e.asset_bytes {
                tar.file(&format!("{guid}/asset"), a)?;
            }
            tar.file(&format!("{guid}/asset.meta"), e.meta.text().as_bytes())?;
            tar.file(&format!("{guid}/pathname"), e.pathname.as_bytes())?;
            if let Some(p) = &e.preview {
                tar.file(&format!("{guid}/preview.png"), p)?;
            }
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::new(6));
        gz.write_all(&tar.finish())?;
        Ok(gz.finish()?)
    }

    /// Write the archive to `path`.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        std::fs::write(path, self.to_bytes()?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Write the extracted layout `<dir>/<guid>/{asset,asset.meta,pathname,preview.png}`.
    pub fn unpack(&self, dir: impl AsRef<Path>) -> Result<()> {
        let dir = dir.as_ref();
        for (guid, e) in &self.entries {
            let d = dir.join(guid.as_str());
            std::fs::create_dir_all(&d)?;
            let put = |name: &str, data: &[u8]| {
                std::fs::write(d.join(name), data)
                    .with_context(|| format!("writing {}/{name}", d.display()))
            };
            if let Some(a) = &e.asset_bytes {
                put("asset", a)?;
            }
            put("asset.meta", e.meta.text().as_bytes())?;
            put("pathname", e.pathname.as_bytes())?;
            if let Some(pv) = &e.preview {
                put("preview.png", pv)?;
            }
        }
        Ok(())
    }

    /// Insert an entry and keep the path index in step (readers and [`Package::merge`]).
    pub(crate) fn insert_entry(&mut self, guid: Guid, entry: AssetEntry) {
        let path = entry.pathname.clone();
        if let Some(old) = self.entries.insert(guid, entry) {
            if old.pathname != path {
                self.index_drop(guid, &old.pathname);
            }
        }
        self.index_add(guid, &path);
    }

    /// Record an irregularity found while reading; reported by [`Package::problems`].
    pub(crate) fn push_problem(&mut self, problem: String) {
        self.read_problems.push(problem);
    }

    /// Point `pathname` at `guid` unless a smaller GUID already owns it.
    fn index_add(&mut self, guid: Guid, pathname: &str) {
        match self.by_path.get(pathname) {
            Some(&current) if current <= guid => {}
            _ => {
                self.by_path.insert(pathname.to_owned(), guid);
            }
        }
    }

    /// Drop `guid` from the index and let the smallest remaining GUID with `pathname` own it.
    fn index_drop(&mut self, guid: Guid, pathname: &str) {
        if self.by_path.get(pathname) != Some(&guid) {
            return;
        }
        let next = self
            .entries
            .iter()
            .filter(|(_, e)| e.pathname == pathname)
            .map(|(g, _)| *g)
            .min();
        match next {
            Some(g) => {
                self.by_path.insert(pathname.to_owned(), g);
            }
            None => {
                self.by_path.remove(pathname);
            }
        }
    }
}
