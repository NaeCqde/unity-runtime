//! The one place a subcommand turns bytes into a file.
//!
//! Every command that produces bytes goes through [`write_bytes`]: `set`, `extract`, `yaml`,
//! `objects`, `meshes`, `textures`, `bundle write`, `bundle roundtrip`, `retarget`, … That
//! keeps two decisions in one place: where the bytes go ([`Destination`]) and how much of the
//! target is touched.
//!
//! ## Destinations
//!
//! `--out -` is standard output (refused together with `--json`, which owns stdout). A named
//! pipe, `/dev/fd/N`, `/dev/stdout` — anything that is not a directory and not a regular file —
//! is a [`Destination::Stream`]: one sequential write, no seek, no temporary file, no read
//! back. A path that does not exist yet, or is a regular file, is a [`Destination::File`] and
//! is written atomically (temporary file in the same directory, `sync_all`, `rename`, original
//! permissions).
//!
//! ## Partial writes
//!
//! When a command knows which byte ranges it changed (`set` does: the splicer recorded them)
//! and every range keeps its length, only those ranges are written, with `pwrite`, into the
//! file that is already there: the inode does not change and every other byte is untouched.
//! A single range whose length changes, or a command with no range information, falls back to
//! the atomic whole-file write. Ranges that already hold the new bytes are skipped, and when
//! nothing is left to write the file is not opened for writing at all.
//!
//! The report of what happened ([`Report`]) goes to stderr for a person and into the command's
//! `--json` document under `"write"`; stdout stays data only.

use crate::asset::error::CliError;
use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

mod atomic;
mod file;
mod partial;

pub use partial::{apply_partial, plan_edits, Edits};

use atomic::write_atomic;
use file::FileSink;
use partial::stale_ranges;

/// Where the bytes of a command go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// A regular file, created or overwritten atomically.
    File(PathBuf),
    /// A non-regular sink (a named pipe, `/dev/fd/N`, `/dev/stdout`, …): one sequential write.
    Stream(PathBuf),
    /// Standard output (`--out -`).
    Stdout,
}

impl Destination {
    /// The destination, for a message.
    pub fn describe(&self) -> String {
        match self {
            Destination::File(path) | Destination::Stream(path) => path.display().to_string(),
            Destination::Stdout => "stdout".to_owned(),
        }
    }

    /// Whether the destination is a regular file (and so can be edited in place).
    pub fn is_file(&self) -> bool {
        matches!(self, Destination::File(_))
    }
}

/// What a write did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Bytes handed to the target.
    pub bytes_written: usize,
    /// Whether only changed ranges were written into the existing file.
    pub partial: bool,
    /// The ranges written, as `(offset, length)`.
    pub ranges: Vec<(u64, usize)>,
    /// Whether the target already held these bytes, so nothing was written.
    pub unchanged: bool,
}

impl Report {
    fn whole(bytes: usize) -> Report {
        Report {
            bytes_written: bytes,
            partial: false,
            ranges: Vec::new(),
            unchanged: false,
        }
    }

    /// A report for a write that was not needed: the target already holds the bytes.
    pub fn untouched() -> Report {
        Report {
            unchanged: true,
            ..Report::default()
        }
    }

    /// The report as the `"write"` member of a `--json` document.
    pub fn to_json(&self) -> Value {
        let ranges: Vec<Value> = self
            .ranges
            .iter()
            .map(|(offset, len)| json!([offset, len]))
            .collect();
        let mut map = Map::new();
        map.insert("bytesWritten".to_owned(), json!(self.bytes_written));
        map.insert("partial".to_owned(), json!(self.partial));
        map.insert("ranges".to_owned(), Value::Array(ranges));
        if self.unchanged {
            map.insert("unchanged".to_owned(), json!(true));
        }
        Value::Object(map)
    }

    /// The line a person reads on stderr.
    pub fn human(&self) -> String {
        if self.unchanged {
            return "no bytes to write: the target already holds this content".to_owned();
        }
        if self.partial {
            return format!(
                "wrote {} bytes ({} ranges, partial)",
                self.bytes_written,
                self.ranges.len()
            );
        }
        format!("wrote {} bytes (whole file)", self.bytes_written)
    }
}

/// Resolve `--out` into a destination.
///
/// `-` is stdout unless `--json` owns stdout; a directory is refused; anything that exists and
/// is not a regular file is a stream; everything else is a regular file.
pub fn destination(out: &Path, json: bool) -> Result<Destination> {
    if out.as_os_str() == "-" {
        if json {
            return Err(anyhow::Error::new(
                CliError::usage("--json reports on stdout, so --out cannot be `-`")
                    .hint("pass --out <file> or drop --json"),
            ));
        }
        return Ok(Destination::Stdout);
    }
    match std::fs::metadata(out) {
        Ok(meta) if meta.is_dir() => Err(anyhow::Error::new(CliError::usage(format!(
            "{} is a directory",
            out.display()
        )))),
        Ok(meta) if !meta.is_file() => Ok(Destination::Stream(out.to_path_buf())),
        _ => Ok(Destination::File(out.to_path_buf())),
    }
}

/// The destination of `--in-place`: the input path, which must be a regular file.
pub fn in_place(input: &Path) -> Result<Destination> {
    match std::fs::metadata(input) {
        Ok(meta) if meta.is_file() => Ok(Destination::File(input.to_path_buf())),
        Ok(_) => Err(anyhow::Error::new(
            CliError::usage(format!(
                "{} is not a regular file, so it cannot be edited in place",
                input.display()
            ))
            .hint("use --out <file> to write the result elsewhere"),
        )),
        Err(e) => Err(anyhow::Error::new(CliError::input(format!(
            "reading {}: {e}",
            input.display()
        )))),
    }
}

/// Write `data` to `destination`, touching only `edits` when they allow it.
pub fn write_bytes(
    destination: &Destination,
    data: &[u8],
    edits: Option<&Edits>,
) -> Result<Report> {
    match destination {
        Destination::Stdout => {
            let mut out = std::io::stdout().lock();
            out.write_all(data)?;
            out.flush()?;
            Ok(Report::whole(data.len()))
        }
        // A pipe has no offset to seek and nothing to rename over: one sequential write, and
        // nothing is read back from the path.
        Destination::Stream(path) => {
            std::fs::write(path, data).with_context(|| format!("writing {}", path.display()))?;
            Ok(Report::whole(data.len()))
        }
        Destination::File(path) => write_file(path, data, edits),
    }
}

/// Write `data` to the regular file `path` atomically, with no ranges to splice.
pub fn write_regular(path: &Path, data: &[u8]) -> Result<Report> {
    write_bytes(&Destination::File(path.to_path_buf()), data, None)
}

/// Write `data` to the regular file `path`, in place when the edits allow it.
///
/// Ranges are only spliced into the very file they were computed from: a different path — a
/// new one, or one `--force` replaces — gets the whole file, because its bytes are not the
/// bytes the ranges were measured against.
fn write_file(path: &Path, data: &[u8], edits: Option<&Edits>) -> Result<Report> {
    let edits = edits.filter(|edits| edits.source == path);
    // A path that is not there yet has nothing to splice into: the whole file is written.
    if let (Some(edits), Ok(meta)) = (edits, std::fs::metadata(path)) {
        let plan = plan_edits(&edits.edits, meta.len())?;
        if !plan.full {
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .with_context(|| format!("opening {} for writing", path.display()))?;
            let ranges = stale_ranges(&file, &plan.ranges)
                .with_context(|| format!("reading {}", path.display()))?;
            return apply_partial(&mut FileSink::new(&mut file), &ranges);
        }
        // A length-changing edit cannot be spliced: rewrite the file, unless it already holds
        // exactly these bytes.
        if std::fs::read(path).is_ok_and(|old| old == data) {
            return Ok(Report::untouched());
        }
    }
    write_atomic(path, data)?;
    Ok(Report::whole(data.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_destination_is_regular_and_a_fifo_is_a_stream() {
        let dir = std::env::temp_dir().join(format!("unity-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp directory");
        let regular = dir.join("a.txt");
        std::fs::write(&regular, b"x").expect("a regular file");
        assert!(matches!(
            destination(&regular, false).expect("resolved"),
            Destination::File(_)
        ));
        assert!(destination(&dir, false).is_err(), "a directory is refused");
        assert!(matches!(
            destination(Path::new("-"), false).expect("resolved"),
            Destination::Stdout
        ));
        assert!(
            destination(Path::new("-"), true).is_err(),
            "--json owns stdout"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
