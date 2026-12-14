//! `unity-toolkit asset set`: change one field of one text document and write the file back.
//!
//! The edit goes into the document's parsed nodes, not into its field tree, and the document
//! is written by splicing: the parser recorded where the edited value's own text sits, so that
//! range is replaced and every other byte of the file stays as Unity wrote it — including the
//! wrapping, quoting and indentation choices our emitter would make differently. Every other
//! document of the file is echoed from the chunk it came from, so it cannot change at all.
//!
//! When the new value cannot be written inside the old range (a block collection where a
//! scalar was, or a flow collection long enough for the emitter to wrap), the emitter
//! re-renders the enclosing entry, and `--json` reports it (`bytesReRendered`, `reRendered`).
//!
//! The result goes through the shared writer (`crate::asset::write`): a regular file (`--out`,
//! `--in-place`) gets a whole-file atomic replace, or — when the change keeps its length and the
//! range the splicer produced is known — only that range is written with `pwrite`, leaving the
//! inode and every other byte alone; stdout (`--out -`) and a non-regular sink such as a named
//! pipe get one sequential write.
//!
//! The kinds the command line can write are the ones the text dialect spells without guessing:
//! `int`, `float`, `string`, `bool`, a whole struct or array from a flow literal, and a
//! reference (`{fileID: 1, guid: …, type: 2}`), which is written as the one-line flow map Unity
//! spells. Everything else fails with a reason instead of being coerced: a byte blob has no
//! scalar form, and an integral float literal would read back as an int.

use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::select;
use crate::asset::value;
mod literal;
use crate::asset::write::{self, Destination};
use anyhow::{anyhow, bail, Result};
use literal::{one_line, plan};
use serde_json::json;
use std::path::Path;
use unity_asset::{lookup, node_get, node_set, FieldPath, TextDocument};
use unity_asset_yaml::Node;

/// The arguments of `unity-toolkit asset set`.
pub struct Args<'a> {
    /// The text asset to read.
    pub file: &'a Path,
    /// The document's path id, when the file holds more than one.
    pub path_id: Option<i64>,
    /// The document's class (id or name).
    pub class: Option<&'a str>,
    /// The field path to replace.
    pub field: &'a str,
    /// The value, as text.
    pub value: &'a str,
    /// `auto` (keep the field's kind) or one of `int`, `float`, `string`, `bool`.
    pub kind: &'a str,
    /// The file to write, `-` for stdout, or a pipe to write down.
    pub out: Option<&'a Path>,
    /// Write over the input file.
    pub in_place: bool,
    /// Overwrite an existing `--out` file.
    pub force: bool,
    /// Print one JSON document.
    pub json: bool,
}

/// Run `unity-toolkit asset set`.
pub async fn run(args: Args<'_>) -> Result<()> {
    let target = target(&args)?;
    let input = Input::open_async(args.file).await?;
    let class = args
        .class
        .map(|name| classes::resolve(&input, name))
        .transpose()?;
    let (_, mut asset) = input.into_asset()?;
    // The text as the file holds it now: the write is one range of it, when the edit keeps the
    // length, so the bytes around it never leave the disk.
    let original = asset.to_text();
    let path = FieldPath::parse(args.field)?;
    let at = select::document_with_field(&asset, args.file, args.path_id, class, &path)?;
    let label = select::label(&asset.documents()[at]);
    let before: Vec<String> = asset
        .documents()
        .iter()
        .map(TextDocument::to_text)
        .collect();
    let old = lookup(asset.documents()[at].val(), &path)
        .map_err(|e| anyhow!("{label}: {e}"))?
        .clone();
    let mut doc = asset.documents()[at].to_document();
    let replacement = match node_get(&doc.body, &path) {
        Some(current) => plan(&path, current, args.kind, args.value)?,
        None => return Err(not_in_text(&doc.body, &path, &label)),
    };
    if !node_set(&mut doc.body, &path, replacement) {
        bail!("{label}: `{path}` cannot be written: the field tree and the text disagree");
    }
    asset.documents_mut()[at].set_document(doc);
    let spliced = asset.documents()[at].spliced();
    let after: Vec<String> = asset
        .documents()
        .iter()
        .map(TextDocument::to_text)
        .collect();
    let documents_changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    let new = lookup(asset.documents()[at].val(), &path)
        .map_err(|e| anyhow!("{label}: the edit removed `{path}`: {e}"))?
        .clone();
    let changed = !new.identical(&old);
    // The emitter re-renders the whole document only when no span of it could be spliced.
    let (bytes_re_rendered, re_rendered) = match &spliced {
        Some(spliced) => (spliced.bytes_re_rendered, spliced.re_rendered.clone()),
        None => (
            asset.documents()[at].source().len(),
            vec!["<document>".to_owned()],
        ),
    };
    let text = asset.to_text();
    // A range-by-range write is only safe onto the very file the text was read from: any other
    // target (a new path, or an existing one `--force` replaces) is written whole.
    let editing_the_input = matches!(&target, Destination::File(path) if *path == args.file);
    // Not one byte of the input changes: leave the file alone instead of replacing it with
    // itself.
    let report = if editing_the_input && text == original {
        write::Report::untouched()
    } else {
        // Only the file the text was read from has the bytes the ranges were measured
        // against, so only it can be edited in place; any other target is written whole.
        let edits = if editing_the_input {
            write::Edits::from_text(args.file, &original, &text)
        } else {
            None
        };
        write::write_bytes(&target, text.as_bytes(), edits.as_ref())?
    };
    if args.json {
        return print_json(&json!({
            "pathId": asset.documents()[at].file_id(),
            "class": asset.documents()[at].type_name(),
            "field": path.to_string(),
            "old": value::to_json(&old),
            "new": value::to_json(&new),
            "changed": changed,
            "bytes": text.len(),
            "documentsChanged": documents_changed,
            "bytesReRendered": bytes_re_rendered,
            "reRendered": re_rendered,
            "write": report.to_json(),
        }));
    }
    // Every human line goes to stderr, in both modes: stdout is data only.
    eprintln!(
        "{label} {}: {} -> {}",
        path,
        value::show(&old),
        value::show(&new)
    );
    eprintln!(
        "wrote {} ({} bytes, {} of {} document(s) changed{})",
        target.describe(),
        text.len(),
        documents_changed,
        before.len(),
        if changed { "" } else { ", value unchanged" }
    );
    eprintln!("{}", report.human());
    if !re_rendered.is_empty() {
        eprintln!(
            "re-rendered {bytes_re_rendered} byte(s) with the emitter: {}",
            re_rendered.join(", ")
        );
    }
    Ok(())
}

/// The file to write, after the refusal rules of `--out` and `--in-place`.
fn target(args: &Args) -> Result<Destination> {
    /// A wrong invocation (the argument combination, not the asset).
    fn usage(message: impl Into<String>) -> crate::asset::error::CliError {
        crate::asset::error::CliError::usage(message)
    }

    match (args.out, args.in_place) {
        (Some(out), false) => {
            let destination = write::destination(out, args.json)?;
            if !args.force && destination.is_file() && out.exists() {
                return Err(usage(format!(
                    "{} exists: pass --force to overwrite it",
                    out.display()
                ))
                .into());
            }
            Ok(destination)
        }
        (None, true) => {
            let destination = write::in_place(args.file)?;
            let readonly = std::fs::metadata(args.file)
                .map(|meta| meta.permissions().readonly())
                .unwrap_or(false);
            if readonly {
                return Err(usage(format!(
                    "{} is read-only: pass --out <file> instead of --in-place",
                    args.file.display()
                ))
                .into());
            }
            Ok(destination)
        }
        (None, false) => Err(usage(format!(
            "pass --out <file> to write a new file, or --in-place to rewrite {}",
            args.file.display()
        ))
        .into()),
        (Some(_), true) => Err(usage("pass exactly one of --out <file> and --in-place").into()),
    }
}

/// The error for a path the field tree has but the text does not spell the same way.
///
/// The two trees disagree for the keys the text rewrites (`_typelessdata` is folded into the
/// blob field, `m_TagString` replaces the runtime `m_Tag`); saying which path it was beats
/// "missing".
fn not_in_text(body: &Node, path: &FieldPath, label: &str) -> anyhow::Error {
    let steps = path.steps();
    let parent = FieldPath::from_steps(steps[..steps.len().saturating_sub(1)].to_vec());
    if let Some(node) = node_get(body, &parent) {
        return anyhow!(
            "{label}: cannot set `{path}`: the text spells `{}` as `{}`, whose members are not \
             the field tree's",
            parent,
            one_line(node)
        );
    }
    anyhow!("{label}: `{path}` is in the field tree but not in the text (the two disagree)")
}
