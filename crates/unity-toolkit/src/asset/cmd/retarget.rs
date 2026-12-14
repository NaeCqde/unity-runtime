//! `unity-toolkit asset retarget`: convert a bundle to the other Unity version and report what was lost.

use crate::asset::output::{human_size, print_json};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use unity_asset_retarget::retarget::{self, Options};
use unity_asset_retarget::version::Version;

/// A `unity-toolkit asset retarget` invocation.
pub struct Args<'a> {
    /// The source bundle (read only).
    pub input: &'a Path,
    /// Where the converted bundle goes.
    pub output: &'a Path,
    /// `2019.4`, `2022.3` or `6000.0` (one step along the chain).
    pub to: &'a str,
    /// Overwrite an existing output file.
    pub force: bool,
    /// Print one JSON document instead of the text summary.
    pub json: bool,
    /// Also write the drop report as Markdown here.
    pub report: Option<PathBuf>,
}

/// Run `unity-toolkit asset retarget`.
pub async fn run(args: Args<'_>) -> Result<()> {
    let to = Version::parse(args.to)?;
    // The converter writes a file itself (`unity-asset-retarget` owns the write), so there is no
    // byte stream to hand to stdout; say so instead of writing a file named `-`.
    if crate::asset::output::is_stdout(args.output) {
        return Err(anyhow::Error::new(
            crate::asset::error::CliError::usage(
                "retarget writes a file through unity-asset-retarget",
            )
            .hint("pass a file path to --output; `-` is not available for this command"),
        ));
    }
    if let Some(path) = &args.report {
        if retarget::same_file(args.input, path)? {
            bail!(
                "refusing to write the report onto the input {}: the input is read-only",
                args.input.display()
            );
        }
    }
    let report = unity_asset_retarget::retarget_async(
        args.input,
        args.output,
        &Options {
            to,
            force: args.force,
        },
    )
    .await?;
    if let Some(path) = &args.report {
        report
            .write_markdown_async(path)
            .await
            .with_context(|| format!("writing the report to {}", path.display()))?;
    }
    let size = std::fs::metadata(args.output).map(|m| m.len()).unwrap_or(0);
    if args.json {
        let mut doc = report.to_json();
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("bytes".to_owned(), size.into());
        }
        print_json(&doc)?;
    } else {
        print_text(&report, size);
    }
    Ok(())
}

fn print_text(report: &unity_asset_retarget::report::Report, size: u64) {
    eprintln!(
        "{} -> {}: {} ({} objects in {} file(s), {} converted, {} type trees replaced)",
        report.from,
        report.to,
        report.output,
        report.objects,
        report.files,
        report.converted,
        report.types_replaced
    );
    eprintln!(
        "container: UnityFS {} -> {}, flags 0x{:x} -> 0x{:x}, SerializedFile {} -> {}, unityVersion {} -> {}",
        report.container.before.unity_fs,
        report.container.after.unity_fs,
        report.container.before.flags,
        report.container.after.flags,
        report.container.before.serialized,
        report.container.after.serialized,
        report.container.before.unity_version,
        report.container.after.unity_version
    );
    eprintln!(
        "input {} is unchanged; wrote {}",
        report.input,
        human_size(size)
    );
    let dropped: Vec<&unity_asset_retarget::report::RuleRow> = report
        .rules
        .iter()
        .filter(|r| r.hits > 0 && matches!(r.kind, "drop" | "retype"))
        .collect();
    if dropped.is_empty() {
        eprintln!("dropped: nothing");
    } else {
        eprintln!("dropped ({}):", dropped.len());
        for row in dropped {
            eprintln!(
                "  {} {} `{}` — {}{}{}",
                row.class,
                row.kind,
                row.path,
                row.action,
                if row.lossy { " [lossy]" } else { "" },
                if row.verified { "" } else { " [unverified]" }
            );
        }
    }
    let mut meaning: Vec<&unity_asset_retarget::report::RuleRow> = report
        .rules
        .iter()
        .filter(|r| {
            (r.kind == "keep" || r.kind == "custom") && r.hits > 0 && (r.lossy || r.kind == "keep")
        })
        .collect();
    meaning.dedup_by(|a, b| a.class_id == b.class_id && a.path == b.path);
    if !meaning.is_empty() {
        eprintln!("changed meaning ({}):", meaning.len());
        for row in meaning {
            eprintln!(
                "  {} `{}` — {}{}",
                row.class,
                row.path,
                row.action,
                if row.lossy { " [lossy]" } else { "" }
            );
        }
    }
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(check) = &report.self_check {
        eprintln!(
            "self-check against {}: {} ({} objects encoded, {} skipped, {} problem(s), {} unknown class(es))",
            report.to,
            if !check.problems.is_empty() {
                "MISMATCH"
            } else if check.unknown.is_empty() {
                "clean"
            } else {
                "not fully proven"
            },
            check.checked,
            check.skipped,
            check.problems.len(),
            check.unknown.len()
        );
        for unknown in &check.unknown {
            eprintln!(
                "  unknown: {} (class {}, {} object(s)): {}",
                unknown.class, unknown.class_id, unknown.objects, unknown.reason
            );
        }
    }
    if report.lossy() {
        eprintln!("result: converted with losses (see the list above)");
    } else {
        eprintln!("result: converted without losses");
    }
}
