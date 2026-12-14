//! `unity-toolkit asset yaml`: write every object of the input as a Unity YAML document.

use super::par_map;
use crate::asset::input::Input;
use crate::asset::output::{human_size, print_json};
use crate::asset::write::write_regular;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use unity_asset::TextDocument;
use unity_asset_io::{Bundle, ObjectEntry, SerializedFile, Val};
use unity_asset_yaml_bridge::{identical, object_document, read_asset_like, write_asset};

/// Arguments of `unity-toolkit asset yaml`.
pub struct Args {
    /// The bundle or text asset.
    pub bundle: PathBuf,
    /// Output directory.
    pub out: PathBuf,
    /// Re-parse every written file and compare.
    pub check: bool,
    /// JSON summary instead of text.
    pub json: bool,
}

/// What happened to one object.
struct Record {
    entry: Value,
    failed: bool,
}

/// One object to write: its identity, its field tree and the text it was written from.
struct Job<'a> {
    class: &'a str,
    class_id: i32,
    path_id: i64,
    val: &'a Val,
    /// The asset the object came from (its own text when it is a text document).
    source: Option<&'a TextDocument>,
}

fn export(job: &Job<'_>, name: &str, out: &Path, check: bool) -> Record {
    let mut entry = json!({
        "class": job.class,
        "classId": job.class_id,
        "fileId": job.path_id,
        "file": name,
    });
    let result = (|| -> Result<(usize, Option<(bool, bool)>)> {
        let text = match job.source {
            // A text document that was not edited keeps Unity's own spelling.
            Some(doc) if doc.is_pristine() => doc.to_text(),
            _ => write_asset(&object_document(job.class_id, job.path_id, job.val)),
        };
        let dest = out.join(name);
        write_regular(&dest, text.as_bytes())?;
        if !check {
            return Ok((text.len(), None));
        }
        let back = std::fs::read_to_string(&dest)?;
        let docs = unity_asset_yaml::parse(&back)?;
        let bytes_same = unity_asset_yaml::to_string(&docs) == back && back == text;
        let vals_same = identical(job.val, &read_asset_like(&back, job.val)?);
        Ok((text.len(), Some((bytes_same, vals_same))))
    })();
    let mut failed = false;
    match result {
        Ok((size, checked)) => {
            entry["size"] = json!(size);
            if let Some((bytes_same, vals_same)) = checked {
                entry["byteIdentical"] = json!(bytes_same);
                entry["valIdentical"] = json!(vals_same);
                failed = !(bytes_same && vals_same);
            }
        }
        Err(e) => {
            entry["error"] = json!(format!("{e:#}"));
            failed = true;
        }
    }
    Record { entry, failed }
}

/// `{class_id}_{path_id}.asset`, with a suffix when a path id repeats (two SerializedFiles
/// may reuse one).
fn names(ids: impl Iterator<Item = (i32, i64)>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.map(|(class_id, path_id)| {
        let mut name = format!("{class_id}_{path_id}.asset");
        if !seen.insert(name.clone()) {
            name = format!("{class_id}_{path_id}_{}.asset", seen.len());
            seen.insert(name.clone());
        }
        name
    })
    .collect()
}

fn bundle_jobs(bundle: &Bundle) -> (Vec<(&SerializedFile, &ObjectEntry)>, Vec<String>) {
    let objects: Vec<(&SerializedFile, &ObjectEntry)> = bundle
        .files()
        .iter()
        .flat_map(|f| f.objects().iter().map(move |o| (f, o)))
        .collect();
    let names = names(objects.iter().map(|(_, o)| (o.class_id, o.path_id)));
    (objects, names)
}

/// Run `unity-toolkit asset yaml`.
pub async fn run(args: &Args) -> Result<()> {
    crate::asset::output::directory_out(&args.out)?;
    let input = Input::open_async(&args.bundle).await?;
    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("creating {}", args.out.display()))?;
    let records = match &input {
        Input::Bundle { bundle, .. } => {
            let (jobs, names) = bundle_jobs(bundle);
            let pairs: Vec<_> = jobs.into_iter().zip(names).collect();
            par_map(&pairs, |((f, o), name)| {
                let class = f.class_name(o.class_id);
                match f.read_object(o) {
                    Ok(val) => export(
                        &Job {
                            class: &class,
                            class_id: o.class_id,
                            path_id: o.path_id,
                            val: &val,
                            source: None,
                        },
                        name,
                        &args.out,
                        args.check,
                    ),
                    Err(e) => Record {
                        entry: json!({
                            "class": class,
                            "classId": o.class_id,
                            "fileId": o.path_id,
                            "file": f.node_name(),
                            "error": format!("{e:#}"),
                        }),
                        failed: true,
                    },
                }
            })
            .await
        }
        Input::Text { asset, .. } => {
            let names = names(
                asset
                    .documents()
                    .iter()
                    .map(|d| (d.class_id(), d.file_id())),
            );
            let pairs: Vec<_> = asset.documents().iter().zip(names).collect();
            par_map(&pairs, |(doc, name)| {
                export(
                    &Job {
                        class: doc.type_name(),
                        class_id: doc.class_id(),
                        path_id: doc.file_id(),
                        val: doc.val(),
                        source: Some(doc),
                    },
                    name,
                    &args.out,
                    args.check,
                )
            })
            .await
        }
    };
    let failures = records.iter().filter(|r| r.failed).count();
    let entries: Vec<Value> = records.into_iter().map(|r| r.entry).collect();
    let total: u64 = entries.iter().filter_map(|e| e["size"].as_u64()).sum();
    let summary = json!({
        "bundle": args.bundle.display().to_string(),
        "out": args.out.display().to_string(),
        "objects": entries.len(),
        "bytes": total,
        "checked": args.check,
        "failures": failures,
        "assets": entries,
    });
    write_regular(
        &args.out.join("manifest.json"),
        &serde_json::to_vec_pretty(&summary)?,
    )?;
    if args.json {
        print_json(&summary)?;
    } else {
        eprintln!(
            "wrote {} objects ({}) + manifest.json to {}",
            summary["objects"],
            human_size(total),
            args.out.display()
        );
        if args.check {
            let identical = summary["assets"].as_array().map_or(0, |a| {
                a.iter().filter(|e| e["byteIdentical"] == true).count()
            });
            eprintln!("check: {identical}/{} byte-identical", summary["objects"]);
        }
        for e in summary["assets"].as_array().into_iter().flatten() {
            if let Some(err) = e["error"].as_str() {
                eprintln!("error: {}: {err}", e["file"].as_str().unwrap_or(""));
            }
        }
    }
    if failures > 0 {
        bail!("{failures} object(s) failed to write or to round-trip");
    }
    Ok(())
}
