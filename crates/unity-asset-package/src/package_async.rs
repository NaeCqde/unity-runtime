//! The async entry points of the package: the same results as the blocking ones, with the
//! file IO on the runtime and the archive work on the blocking pool.
//!
//! The container code stays synchronous on purpose: [`Package::from_bytes`] and
//! [`Package::to_bytes`] work on memory, so only the file boundary is asynchronous.

use crate::package::Package;
use anyhow::{anyhow, Context, Result};
use std::path::Path;

impl Package {
    /// Read a `.unitypackage` file without blocking the calling task.
    ///
    /// The bytes come from [`tokio::fs::read`] and [`Package::from_bytes`] unpacks and parses
    /// them on the blocking pool, so a large archive does not stall the runtime.
    pub async fn read_async(path: impl AsRef<Path>) -> Result<Package> {
        let path = path.as_ref().to_path_buf();
        let bytes = tokio::fs::read(&path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let name = path.display().to_string();
        blocking(move || Package::from_bytes(&bytes).with_context(|| name)).await
    }

    /// Load an already extracted package directory without blocking the calling task.
    ///
    /// The walk over `<guid>/{asset,asset.meta,pathname,preview.png}` is handed to the
    /// blocking pool as a whole (see [`Package::from_dir`]), so the per-file reads do not go
    /// through the runtime one by one.
    pub async fn from_dir_async(dir: impl AsRef<Path>) -> Result<Package> {
        let dir = dir.as_ref().to_path_buf();
        blocking(move || Package::from_dir(&dir)).await
    }

    /// Write the archive to `path` without blocking on the file.
    ///
    /// The archive is built on the calling task: it borrows the package, which cannot be
    /// moved to the blocking pool without copying every asset. See [`Package::write`].
    pub async fn write_async(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let bytes = self.to_bytes()?;
        tokio::fs::write(path, bytes)
            .await
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Write the extracted layout `<dir>/<guid>/{asset,asset.meta,pathname,preview.png}`
    /// without blocking the calling task (the async form of [`Package::unpack`]).
    pub async fn unpack_async(&self, dir: impl AsRef<Path>) -> Result<()> {
        let dir = dir.as_ref();
        for (guid, e) in &self.entries {
            let d = dir.join(guid.as_str());
            tokio::fs::create_dir_all(&d).await?;
            if let Some(a) = &e.asset_bytes {
                put(&d, "asset", a).await?;
            }
            let meta = e.meta.text();
            put(&d, "asset.meta", meta.as_bytes()).await?;
            put(&d, "pathname", e.pathname.as_bytes()).await?;
            if let Some(pv) = &e.preview {
                put(&d, "preview.png", pv).await?;
            }
        }
        Ok(())
    }
}

/// Write one file of a GUID directory, naming it in the error like the blocking path does.
async fn put(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    tokio::fs::write(dir.join(name), data)
        .await
        .with_context(|| format!("writing {}/{name}", dir.display()))
}

/// Run `f` on the blocking pool and hand its result back, re-raising a panic unchanged.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(anyhow!("the package task was cancelled: {e}")),
    }
}
