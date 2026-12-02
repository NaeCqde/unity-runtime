//! `unity set`: change one field of one text document and write the file back.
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
//! The result goes to a regular file (`--out`, `--in-place`), to stdout (`--out -`), or down a
//! non-regular sink such as a named pipe or `/dev/fd/N`, which is written sequentially in one
//! pass: no seek, no temp file and rename, no reading the path back.
//!
//! The kinds the command line can write are the ones the text dialect spells without guessing:
//! `int`, `float`, `string`, `bool`, a whole struct or array from a flow literal, and a
//! reference (`{fileID: 1, guid: …, type: 2}`), which is written as the one-line flow map Unity
//! spells. Everything else fails with a reason instead of being coerced: a byte blob has no
//! scalar form, and an integral float literal would read back as an int.

use crate::classes;
use crate::input::Input;
use crate::output::print_json;
use crate::select;
use crate::value;
mod literal;
use anyhow::{anyhow, bail, Context, Result};
use literal::{one_line, plan};
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use unity_asset::{lookup, node_get, node_set, FieldPath, TextDocument};
use unity_yaml::Node;

/// The arguments of `unity set`.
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

/// Run `unity set`.
pub fn run(args: Args<'_>) -> Result<()> {
    let target = destination(&args)?;
    let input = Input::open(args.file)?;
    let class = args
        .class
        .map(|name| classes::resolve(&input, name))
        .transpose()?;
    let (_, mut asset) = input.into_asset()?;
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
    write_text(&target, &text)?;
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
        }));
    }
    // With `--out -` the document owns stdout, so the report goes to stderr.
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let say: &mut dyn Write = match target {
        Destination::Stdout => &mut stderr,
        _ => &mut stdout,
    };
    writeln!(
        say,
        "{label} {}: {} -> {}",
        path,
        value::show(&old),
        value::show(&new)
    )?;
    writeln!(
        say,
        "wrote {} ({} bytes, {} of {} document(s) changed{})",
        target.describe(),
        text.len(),
        documents_changed,
        before.len(),
        if changed { "" } else { ", value unchanged" }
    )?;
    if !re_rendered.is_empty() {
        writeln!(
            say,
            "re-rendered {bytes_re_rendered} byte(s) with the emitter: {}",
            re_rendered.join(", ")
        )?;
    }
    Ok(())
}

/// Where `set` writes its result.
enum Destination {
    /// A regular file, created or overwritten.
    File(PathBuf),
    /// A non-regular sink (a named pipe, `/dev/fd/N`, `/dev/stdout`, …): one sequential write.
    Stream(PathBuf),
    /// Standard output (`--out -`).
    Stdout,
}

impl Destination {
    /// The destination, for a message.
    fn describe(&self) -> String {
        match self {
            Destination::File(path) | Destination::Stream(path) => path.display().to_string(),
            Destination::Stdout => "stdout".to_owned(),
        }
    }
}

/// Write `text` to `destination`.
fn write_text(destination: &Destination, text: &str) -> Result<()> {
    match destination {
        Destination::File(path) => {
            std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
        }
        // A pipe has no offset to seek and nothing to rename over: one `write` call, in order,
        // and nothing is read back from the path to check it.
        Destination::Stream(path) => {
            std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
        }
        Destination::Stdout => {
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
            Ok(())
        }
    }
}

/// The file to write, after the refusal rules of `--out` and `--in-place`.
fn destination(args: &Args) -> Result<Destination> {
    match (args.out, args.in_place) {
        (Some(out), false) => {
            if out.as_os_str() == "-" {
                if args.json {
                    bail!("--json reports on stdout: pass a file to --out, not `-`");
                }
                return Ok(Destination::Stdout);
            }
            match std::fs::metadata(out) {
                Ok(meta) if meta.is_dir() => bail!("{} is a directory", out.display()),
                // A named pipe or `/dev/fd/N` is not overwritten: the bytes go down it.
                Ok(meta) if !meta.is_file() => Ok(Destination::Stream(out.to_path_buf())),
                Ok(_) if !args.force => {
                    bail!("{} exists: pass --force to overwrite it", out.display())
                }
                _ => Ok(Destination::File(out.to_path_buf())),
            }
        }
        (None, true) => {
            let meta = std::fs::metadata(args.file)
                .with_context(|| format!("reading {}", args.file.display()))?;
            if !meta.is_file() {
                bail!(
                    "{} is not a regular file: pass --out <file> instead of --in-place",
                    args.file.display()
                );
            }
            if meta.permissions().readonly() {
                bail!(
                    "{} is read-only: pass --out <file> instead of --in-place",
                    args.file.display()
                );
            }
            Ok(Destination::File(args.file.to_path_buf()))
        }
        (None, false) => bail!(
            "pass --out <file> to write a new file, or --in-place to rewrite {}",
            args.file.display()
        ),
        (Some(_), true) => bail!("pass exactly one of --out <file> and --in-place"),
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
