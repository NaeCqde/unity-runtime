//! The async entry points of a text asset: the same results as the blocking ones, with the
//! file IO on the runtime and the parsing on the blocking pool.
//!
//! The splitter and the parser work on memory (`TextAsset::from_text`, `TextAsset::to_text`),
//! so nothing async leaks into them.

use crate::asset::TextAsset;
use anyhow::{anyhow, Context, Result};
use std::path::Path;

impl TextAsset {
    /// Read and parse a text asset without blocking the calling task.
    ///
    /// The file is read with [`tokio::fs::read_to_string`] and parsed by
    /// [`TextAsset::from_text`] on the blocking pool: a large scene is a lot of YAML.
    pub async fn read_async(path: &Path) -> Result<TextAsset> {
        let text = tokio::fs::read_to_string(path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let at = path.display().to_string();
        blocking(move || TextAsset::from_text(&text).with_context(|| format!("parsing {at}"))).await
    }

    /// Write the asset to `path` without blocking on the file.
    ///
    /// The text is built on the calling task ([`TextAsset::to_text`] borrows the asset); only
    /// the file write is asynchronous. See [`TextAsset::write`] for the blocking form.
    pub async fn write_async(&self, path: &Path) -> Result<()> {
        let text = self.to_text();
        tokio::fs::write(path, text)
            .await
            .with_context(|| format!("writing {}", path.display()))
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
