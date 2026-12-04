//! The async entry points of the container: the same results as the blocking ones, with the
//! file IO on the runtime and the parsing on the blocking pool.
//!
//! Only the file boundary is asynchronous: [`Bundle::from_vec`] and [`Bundle::to_bytes`]
//! work on memory (`crate::Reader` and `crate::Writer` are plain cursors), so the parser and
//! the writer stay synchronous and nothing async leaks into them.

use crate::bundle::Bundle;
use crate::bundle_edit::Edit;
use crate::bundle_write::WriteOptions;
use anyhow::{anyhow, Context, Result};
use std::path::Path;

impl Bundle {
    /// Read and parse the bundle at `path` without blocking the calling task.
    ///
    /// The bytes come from [`tokio::fs::read`]; [`Bundle::from_vec`] then parses them on the
    /// blocking pool, so a large bundle does not stall the runtime.
    pub async fn open_async(path: impl AsRef<Path>) -> Result<Bundle> {
        let path = path.as_ref().to_path_buf();
        let raw = tokio::fs::read(&path)
            .await
            .with_context(|| format!("reading bundle {}", path.display()))?;
        blocking(move || {
            Bundle::from_vec(raw).with_context(|| format!("parsing bundle {}", path.display()))
        })
        .await
    }

    /// Serialize the bundle and write it to `path` without blocking on the file.
    ///
    /// The serialization itself runs on the calling task: it borrows the bundle (its blocks,
    /// nodes and parsed files), which cannot be moved to the blocking pool without copying
    /// the whole container. See [`Bundle::write`] for the blocking form.
    pub async fn write_async(&self, path: impl AsRef<Path>, options: &WriteOptions) -> Result<()> {
        let path = path.as_ref();
        let bytes = self.to_bytes(options)?;
        tokio::fs::write(path, bytes)
            .await
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Open the bundle at `path`, apply `edits` and write it back to the same path without
    /// blocking the calling task (through a temporary file next to it, as
    /// [`Bundle::edit_path`] does).
    pub async fn edit_path_async(
        path: impl AsRef<Path>,
        edits: &[Edit],
        options: &WriteOptions,
    ) -> Result<()> {
        let path = path.as_ref();
        let mut bundle = Bundle::open_async(path).await?;
        bundle.edit(edits)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".unity-asset-tmp");
        let tmp = std::path::PathBuf::from(tmp);
        bundle.write_async(&tmp, options).await?;
        tokio::fs::rename(&tmp, path)
            .await
            .with_context(|| format!("replacing {}", path.display()))
    }
}

/// Run `f` on the blocking pool and hand its result back, re-raising a panic unchanged.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(anyhow!("the parsing task was cancelled: {e}")),
    }
}
