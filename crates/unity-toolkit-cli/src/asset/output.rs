//! Shared output helpers.
//!
//! The contract every command follows: **stdout is data only** — exactly one JSON document
//! with `--json`, or the produced file bytes with `--out -`, and nothing else. Everything a
//! person reads (reports, tables, progress, warnings) goes to stderr, in both modes.
//!
//! On failure with `--json`, stdout carries `{"error":"please read stderr"}` and stderr one
//! object `{"error":{"message":…,"kind":…,"command":…,"hint":…}}`; see [`crate::asset::error`].

use crate::asset::error::{self, CliError};
use anyhow::Result;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

/// Print `v` as a single compact JSON line on stdout (keys sorted, no decoration).
pub fn print_json(v: &Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, v)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

/// The one line stdout carries when a `--json` run fails.
pub fn print_error_marker() -> Result<()> {
    print_json(&json!({ "error": "please read stderr" }))
}

/// The one object stderr carries when a `--json` run fails.
pub fn print_error_object(command: &str, err: &anyhow::Error) -> Result<()> {
    let mut body = json!({
        "message": error::message_of(err),
        "kind": error::kind_of(err).as_str(),
        "command": command,
    });
    if let Some(hint) = error::hint_of(err) {
        body["hint"] = Value::String(hint);
    }
    let doc = json!({ "error": body });
    let mut err_out = std::io::stderr().lock();
    serde_json::to_writer(&mut err_out, &doc)?;
    err_out.write_all(b"\n")?;
    err_out.flush()?;
    Ok(())
}

/// `path` names stdout (`-`).
pub fn is_stdout(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// Refuse `-` for a command whose output is a directory of files.
pub fn directory_out(path: &Path) -> Result<()> {
    if is_stdout(path) {
        return Err(anyhow::Error::new(
            CliError::usage("this command writes a directory of files, not one stream")
                .hint("pass a directory to --out"),
        ));
    }
    Ok(())
}

/// Format a byte count compactly (`1.5 MiB`).
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdout_is_the_dash_path() {
        assert!(is_stdout(Path::new("-")));
        assert!(!is_stdout(Path::new("./-")));
    }

    #[test]
    fn a_directory_out_refuses_stdout() {
        assert!(directory_out(Path::new("-")).is_err());
        assert!(directory_out(Path::new("/tmp")).is_ok());
    }
}
