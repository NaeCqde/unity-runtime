//! `unity-toolkit asset diff`: what changed between two assets, document by document.

use crate::asset::classes;
use crate::asset::cmd::all_objects;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::value;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset::diff::{Doc, Only, Report};
use unity_asset::TextAsset;
use unity_asset_io::Bundle;

/// Arguments of `unity-toolkit asset diff`.
pub struct Args<'a> {
    /// The old asset.
    pub a: &'a Path,
    /// The new asset.
    pub b: &'a Path,
    /// Print one JSON document.
    pub json: bool,
    /// Which kinds of difference to report.
    pub only: Only,
    /// Cap on the number of entries any one list holds.
    pub max_items: Option<usize>,
    /// Compare only documents with this path id.
    pub path_id: Option<i64>,
    /// Compare only documents of this class (id or name).
    pub class: Option<&'a str>,
}

/// Run `unity-toolkit asset diff`; the returned code is 0 when the two sides are equal, 1 when they differ.
pub async fn run(args: &Args<'_>) -> Result<i32> {
    // Two inputs, at most one of them standard input: `-` can only be read once.
    if args.a.as_os_str() == "-" && args.b.as_os_str() == "-" {
        return Err(anyhow::Error::new(
            crate::asset::error::CliError::usage("both sides are `-`; stdin can only be read once")
                .hint("give one side a file path (or /dev/fd/N)"),
        ));
    }
    let a = open_side(args.a).await?;
    let b = open_side(args.b).await?;
    let alike = matches!(
        (&a, &b),
        (Input::Text { .. }, Input::Text { .. }) | (Input::Bundle { .. }, Input::Bundle { .. })
    );
    if !alike {
        return Err(anyhow::Error::new(
            crate::asset::error::CliError::usage(format!(
                "cannot compare {} with {}: a UnityFS bundle holds objects decoded through the \
                 type trees it carries, a text asset holds YAML documents with field values \
                 inferred from the text, and the two sides would not share a single document",
                args.a.display(),
                args.b.display()
            ))
            .hint("pass two bundles or two text assets"),
        ));
    }
    let mut report = Report::compare(&documents(&a, args)?, &documents(&b, args)?);
    report.retain(args.only);
    let code = i32::from(!report.is_empty());
    if args.json {
        print_json(&as_json(&report, args.max_items))?;
    } else {
        show_text(&report, args);
    }
    Ok(code)
}

/// Open one side of the comparison.
///
/// A path that cannot be read keeps today's exit code 2 (tests assert it) and is therefore a
/// usage failure rather than an `input` one.
async fn open_side(path: &Path) -> Result<Input> {
    Input::open_async(path).await.map_err(|e| {
        anyhow::Error::new(
            crate::asset::error::CliError::usage(format!("reading {}: {e:#}", path.display()))
                .hint("check the path"),
        )
    })
}

/// Every document of `input` the selection keeps, as a comparable side.
fn documents(input: &Input, args: &Args<'_>) -> Result<Vec<Doc>> {
    let class = args
        .class
        .map(|name| classes::resolve(input, name))
        .transpose()?;
    match input {
        Input::Text { asset, .. } => Ok(text_documents(asset, args.path_id, class)),
        Input::Bundle { bundle, path, .. } => bundle_documents(bundle, path, args.path_id, class),
    }
}

/// The documents of a text asset, in file order.
fn text_documents(asset: &TextAsset, path_id: Option<i64>, class: Option<i32>) -> Vec<Doc> {
    asset
        .documents()
        .iter()
        .filter(|doc| {
            path_id.is_none_or(|wanted| wanted == doc.file_id())
                && class.is_none_or(|wanted| wanted == doc.class_id())
        })
        .map(|doc| {
            Doc::new(
                doc.file_id(),
                doc.class_id(),
                doc.type_name(),
                doc.val().clone(),
            )
        })
        .collect()
}

/// The objects of every SerializedFile of a bundle, in file order.
fn bundle_documents(
    bundle: &Bundle,
    path: &Path,
    path_id: Option<i64>,
    class: Option<i32>,
) -> Result<Vec<Doc>> {
    let mut out = Vec::new();
    for (file, object) in all_objects(bundle) {
        if path_id.is_some_and(|wanted| wanted != object.path_id)
            || class.is_some_and(|wanted| wanted != object.class_id)
        {
            continue;
        }
        let val = file.read_object(object).with_context(|| {
            format!(
                "{}: object {} of class {}",
                path.display(),
                object.path_id,
                object.class_id
            )
        })?;
        out.push(Doc::new(
            object.path_id,
            object.class_id,
            file.class_name(object.class_id),
            val,
        ));
    }
    Ok(out)
}

/// The report as the one JSON document `--json` prints.
fn as_json(report: &Report, max_items: Option<usize>) -> Value {
    let mut truncated = false;
    let added: Vec<Value> = shown(&report.added, max_items, &mut truncated)
        .iter()
        .map(|doc| json!({ "pathId": doc.path_id, "class": doc.class }))
        .collect();
    let removed: Vec<Value> = shown(&report.removed, max_items, &mut truncated)
        .iter()
        .map(|doc| json!({ "pathId": doc.path_id, "class": doc.class }))
        .collect();
    let mut documents = Vec::new();
    for diff in &report.documents {
        let changed: Vec<Value> = shown(&diff.changed, max_items, &mut truncated)
            .iter()
            .map(|change| {
                json!({
                    "field": change.field,
                    "old": value::to_json(&change.old),
                    "new": value::to_json(&change.new),
                })
            })
            .collect();
        let fields_added: Vec<Value> = shown(&diff.added, max_items, &mut truncated)
            .iter()
            .map(|field| json!({ "field": field.field, "value": value::to_json(&field.value) }))
            .collect();
        let fields_removed: Vec<Value> = shown(&diff.removed, max_items, &mut truncated)
            .iter()
            .map(|field| json!({ "field": field.field, "value": value::to_json(&field.value) }))
            .collect();
        documents.push(json!({
            "pathId": diff.path_id,
            "class": diff.class,
            "changes": changed,
            "added": fields_added,
            "removed": fields_removed,
        }));
    }
    let summary = report.summary();
    json!({
        "added": added,
        "removed": removed,
        "documents": documents,
        "summary": {
            "documentsAdded": summary.documents_added,
            "documentsRemoved": summary.documents_removed,
            "documentsChanged": summary.documents_changed,
            "fieldsChanged": summary.fields_changed,
            "fieldsAdded": summary.fields_added,
            "fieldsRemoved": summary.fields_removed,
            "truncated": truncated,
        },
    })
}

/// The human-readable form: a header per document, one indented line per change.
fn show_text(report: &Report, args: &Args<'_>) {
    let mut truncated = false;
    eprintln!("--- {}", args.a.display());
    eprintln!("+++ {}", args.b.display());
    for doc in shown(&report.removed, args.max_items, &mut truncated) {
        eprintln!("- {} &{}", doc.class, doc.path_id);
    }
    more(&truncated, report.removed.len(), args.max_items, "document");
    for doc in shown(&report.added, args.max_items, &mut truncated) {
        eprintln!("+ {} &{}", doc.class, doc.path_id);
    }
    more(&truncated, report.added.len(), args.max_items, "document");
    for diff in &report.documents {
        eprintln!("{} &{}", diff.class, diff.path_id);
        for change in shown(&diff.changed, args.max_items, &mut truncated) {
            eprintln!(
                "  {}: {} -> {}",
                change.field,
                value::show(&change.old),
                value::show(&change.new)
            );
        }
        more(&truncated, diff.changed.len(), args.max_items, "change");
        for field in shown(&diff.added, args.max_items, &mut truncated) {
            eprintln!("  + {}: {}", field.field, value::show(&field.value));
        }
        more(&truncated, diff.added.len(), args.max_items, "added field");
        for field in shown(&diff.removed, args.max_items, &mut truncated) {
            eprintln!("  - {}: {}", field.field, value::show(&field.value));
        }
        more(
            &truncated,
            diff.removed.len(),
            args.max_items,
            "removed field",
        );
    }
}

/// The entries of one list that are shown: all of them, or `max_items` of them.
fn shown<'a, T>(items: &'a [T], max_items: Option<usize>, truncated: &mut bool) -> &'a [T] {
    match max_items {
        Some(limit) if items.len() > limit => {
            *truncated = true;
            &items[..limit]
        }
        _ => items,
    }
}

/// Say how many entries `--max-items` kept out of a list.
fn more(truncated: &bool, total: usize, max_items: Option<usize>, what: &str) {
    if let (true, Some(limit)) = (*truncated, max_items) {
        let cut = total.saturating_sub(limit);
        if cut > 0 {
            eprintln!("  ... {cut} more {what}(s) (--max-items {limit})");
        }
    }
}
