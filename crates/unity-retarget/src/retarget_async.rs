//! The async entry points of the retarget: the conversion is CPU-bound and only touches the
//! file system through the blocking API, so it goes to the blocking pool as a whole; the
//! result file is created by the async twin of [`crate::retarget::write_output`].

use crate::check::CheckSummary;
use crate::report::Report;
use crate::retarget::{self, Options};
use crate::version::Version;
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt as _;

/// Convert `input` into a new bundle at `output` and return the report, without blocking the
/// calling task.
///
/// The whole conversion runs on the blocking pool: it reads and writes with
/// [`std::fs`] and compresses blocks on its own threads ([`crate::retarget::retarget`]), so
/// the runtime must see none of it.
pub async fn retarget_async(input: &Path, output: &Path, options: &Options) -> Result<Report> {
    let (input, output, options) = (input.to_path_buf(), output.to_path_buf(), *options);
    blocking(move || retarget::retarget(&input, &output, &options)).await
}

/// The async twin of [`crate::retarget::check_path`]: the check reads the bundle's nodes and
/// decodes its SerializedFiles, so it runs on the blocking pool as a whole.
pub async fn check_path_async(path: &Path, at: Version) -> Result<CheckSummary> {
    let path = path.to_path_buf();
    blocking(move || retarget::check_path(&path, at)).await
}

/// The async twin of [`crate::retarget::write_output`]: the same fresh temporary file next
/// to `output`, moved onto `output` with [`tokio::fs::rename`], and the same refusals.
///
/// `guard` runs inline (it only canonicalizes and stats the two paths); the created file is
/// written, synced and renamed with the runtime's file operations.
pub async fn write_output_async(
    input: &Path,
    output: &Path,
    bytes: &[u8],
    force: bool,
) -> Result<()> {
    retarget::guard(input, output, force)?;
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let name = output
        .file_name()
        .context("the output has no file name")?
        .to_string_lossy()
        .into_owned();
    let mut chosen: Option<PathBuf> = None;
    for attempt in 0..64u32 {
        let candidate = parent.join(format!(
            ".{name}.retarget-{}-{attempt}.tmp",
            std::process::id()
        ));
        let opened = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
            .await;
        match opened {
            Ok(mut file) => {
                let written = async {
                    file.write_all(bytes).await?;
                    file.sync_all().await
                }
                .await;
                if let Err(e) = written {
                    drop(file);
                    let _ = tokio::fs::remove_file(&candidate).await;
                    return Err(e).with_context(|| {
                        format!("writing the temporary file {}", candidate.display())
                    });
                }
                chosen = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("creating a temporary file in {}", parent.display()))
            }
        }
    }
    let temp = chosen.context("could not create a temporary file next to the output")?;
    if let Err(e) = tokio::fs::rename(&temp, output).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(e).with_context(|| format!("moving the result to {}", output.display()));
    }
    Ok(())
}

impl Report {
    /// Write the report as Markdown without blocking on the file (the async twin of
    /// [`Report::write_markdown`]).
    pub async fn write_markdown_async(&self, path: &Path) -> Result<()> {
        tokio::fs::write(path, self.to_markdown())
            .await
            .map_err(|e| anyhow!("writing {}: {e}", path.display()))
    }
}

/// Run `f` on the blocking pool and hand its result back, re-raising a panic unchanged.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(anyhow!("the conversion task was cancelled: {e}")),
    }
}
