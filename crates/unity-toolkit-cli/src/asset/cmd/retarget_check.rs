//! `unity-toolkit asset retarget check`: report everything that does not match a Unity version, read only.

use crate::asset::output::print_json;
use anyhow::Result;
use std::path::Path;
use unity_asset_retarget::check::CheckSummary;
use unity_asset_retarget::check_path_async;
use unity_asset_retarget::version::Version;

/// Run `unity-toolkit asset retarget check`.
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
    let status = if !summary.problems.is_empty() {
        "DOES NOT MATCH"
    } else if summary.unknown.is_empty() {
        "matches"
    } else {
        "matches where measured (unknown classes below)"
    };
    eprintln!(
        "{} against {}: {} ({} objects encoded, {} objects in {} unknown class(es))",
        path.display(),
        summary.at,
        status,
        summary.checked,
        summary.skipped,
        summary.unknown.len()
    );
    for problem in &summary.problems {
        eprintln!(
            "  {} (class {}, path id {}): {}",
            problem.class, problem.class_id, problem.path_id, problem.problem
        );
    }
    for unknown in &summary.unknown {
        eprintln!(
            "  unknown {} (class {}, {} object(s)): {}",
            unknown.class, unknown.class_id, unknown.objects, unknown.reason
        );
    }
}
