//! `unity-asset retarget check`: report everything that does not match a Unity version, read only.

use crate::output::print_json;
use anyhow::Result;
use std::path::Path;
use unity_asset_retarget::check::CheckSummary;
use unity_asset_retarget::check_path_async;
use unity_asset_retarget::version::Version;

/// Run `unity-asset retarget check`.
pub async fn run(bundle: &Path, at: &str, json: bool) -> Result<()> {
    let at = Version::parse(at)?;
    let summary = check_path_async(bundle, at).await?;
    if json {
        print_json(&summary.to_json())?;
    } else {
        print_text(bundle, &summary);
    }
    Ok(())
}

fn print_text(path: &Path, summary: &CheckSummary) {
    eprintln!(
        "{} against {}: {} ({} objects encoded, {} classes skipped)",
        path.display(),
        summary.at,
        if summary.ok {
            "matches"
        } else {
            "DOES NOT MATCH"
        },
        summary.checked,
        summary.skipped
    );
    for problem in &summary.problems {
        eprintln!(
            "  {} (class {}, path id {}): {}",
            problem.class, problem.class_id, problem.path_id, problem.problem
        );
    }
}
