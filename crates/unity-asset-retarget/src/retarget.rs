//! Bundle-level retargeting: values through the rule table, type trees from the snapshots,
//! the SerializedFile header and the UnityFS container.
//!
//! [`retarget`] never modifies its input. It reads the source bundle, builds the converted
//! bytes in memory and hands them to [`write_output`], the single place in this crate (and
//! the CLI) that creates the result file. `write_output` refuses the input path outright —
//! there is no in-place mode, `--force` only overwrites an existing *output*.

use crate::check::{self, CheckSummary};
use crate::convert::convert_step;
use crate::report::{Builder, Container, Head, Report};
use crate::rules;
use crate::trees;
use crate::version::{self, Step, Version};
use anyhow::{bail, Context, Result};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use unity_asset_io::{Bundle, Compression, Edit, WriteOptions};

/// What the caller wants.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Target version.
    pub to: Version,
    /// Overwrite an existing output file.
    pub force: bool,
}

/// Convert `input` into a new bundle at `output` and return the report.
pub fn retarget(input: &Path, output: &Path, options: &Options) -> Result<Report> {
    guard(input, output, options.force)?;
    let mut bundle = Bundle::open(input).with_context(|| format!("reading {}", input.display()))?;
    let from = version::identify(&bundle)?;
    let to = options.to;
    // Adjacent steps only: a jump over the middle version is refused by `Step::between`.
    let step = if from == to {
        None
    } else {
        Some(Step::between(from, to)?)
    };
    let dir = step.and_then(Step::dir);
    let mut builder = Builder::new(
        from,
        to,
        &input.display().to_string(),
        &output.display().to_string(),
    );
    if from == to {
        builder.warn(format!(
            "the input already is a {} bundle: nothing is converted, the output is a repack of the input",
            to.label()
        ));
    }
    let before = head(&bundle);
    let files = bundle.files().len();
    let mut edits = Vec::new();
    if let Some(step) = step {
        collect(&bundle, step, to, &mut builder, &mut edits)?;
        replace_trees(&mut bundle, to, &mut builder)?;
        set_headers(&mut bundle, to)?;
        bundle
            .edit(&edits)
            .context("re-encoding the converted objects")?;
    }
    let types_replaced = replaced_count(&bundle, to, from);
    let bytes = bundle
        .to_bytes(&write_options(&bundle))
        .context("serializing the converted bundle")?;
    let written = Bundle::from_bytes(&bytes).context("re-reading the converted bundle")?;
    let after = head(&written);
    if from != to {
        builder.set_check(check::check(&written, to));
    }
    let report = builder.finish(dir, Container { before, after }, files, types_replaced);
    write_output(input, output, &bytes, options.force)?;
    Ok(report)
}

/// Read every object, convert its value and queue the re-encoded body.
fn collect(
    bundle: &Bundle,
    step: Step,
    to: Version,
    builder: &mut Builder,
    edits: &mut Vec<Edit>,
) -> Result<()> {
    for (fi, file) in bundle.files().iter().enumerate() {
        for obj in file.objects() {
            let mut value = file
                .read_object(obj)
                .with_context(|| format!("reading object {} of file {fi}", obj.path_id))?;
            let original = value.clone();
            let conversion = convert_step(obj.class_id, step, &mut value).with_context(|| {
                format!(
                    "converting {} (class {}) object {}",
                    file.class_name(obj.class_id),
                    obj.class_id,
                    obj.path_id
                )
            })?;
            let changed = !value.identical(&original);
            builder.object(obj.class_id, changed);
            builder.absorb(obj.class_id, &conversion);
            let name = file.class_name(obj.class_id);
            if step.dir().is_some() {
                // 2019.4 ↔ 2022.3: the rule table says which bodies to re-encode.
                if rules::for_class(obj.class_id).is_some() {
                    // Re-encode even when no field changed: the body must match the new tree.
                    edits.push(Edit::value(fi, obj.path_id, value));
                } else if rules::unconvertible(obj.class_id).is_some() {
                    // No value mapping exists, but the body must still be laid out with the
                    // target tree or the file cannot be read at all.
                    let tree = trees::tree(to, obj.class_id)?;
                    let conformed = crate::rebuild::conform(&tree, &original);
                    builder.warn(format!(
                        "{name} (class {}) object {}: re-encoded against the {} tree; fields that \
                         do not exist there are dropped",
                        obj.class_id,
                        obj.path_id,
                        to.label()
                    ));
                    edits.push(Edit::value(fi, obj.path_id, conformed));
                } else if !trees::has(to, obj.class_id) {
                    builder.warn(format!(
                        "{name} (class {}): no measured {} type tree; the object keeps its bytes",
                        obj.class_id,
                        to.label()
                    ));
                }
            } else if !trees::has(to, obj.class_id) {
                // 6000.0 has no value rules: the values are carried over, so a body only needs
                // re-encoding when the target tree differs — and without a measured tree it
                // cannot be, which the check then reports as unknown.
                builder.warn(format!(
                    "{name} (class {}): no measured {} type tree; the object keeps its bytes",
                    obj.class_id,
                    to.label()
                ));
            }
        }
    }
    Ok(())
}

/// Replace the type table entries of the target version.
fn replace_trees(bundle: &mut Bundle, to: Version, builder: &mut Builder) -> Result<()> {
    for fi in 0..bundle.files().len() {
        let classes: Vec<i32> = bundle.files()[fi]
            .types()
            .iter()
            .map(|t| t.class_id)
            .collect();
        for class_id in classes {
            let name = bundle.files()[fi].class_name(class_id);
            let Some(snapshot) = trees::snapshot(to, class_id) else {
                builder.warn(format!(
                    "{name} (class {class_id}): no measured {} type tree; the source tree is kept and the object may not load",
                    to.label()
                ));
                continue;
            };
            if let Some(file) = bundle.file_mut(fi) {
                file.replace_type_tree(class_id, snapshot.old_type_hash, snapshot.blob)
                    .with_context(|| format!("replacing the type tree of {name}"))?;
            }
        }
    }
    Ok(())
}

/// SerializedFile format version, engine string and the container header.
fn set_headers(bundle: &mut Bundle, to: Version) -> Result<()> {
    for index in 0..bundle.files().len() {
        if let Some(file) = bundle.file_mut(index) {
            file.set_version(to.serialized_version())?;
            file.set_unity_version(to.unity_version());
        }
    }
    let header = bundle.header_mut();
    header.version = to.bundle_format();
    header.flags = version::retarget_flags(header.flags, to);
    header.unity_revision = to.unity_version().to_owned();
    Ok(())
}

fn replaced_count(bundle: &Bundle, to: Version, from: Version) -> usize {
    if from == to {
        return 0;
    }
    // The 2019.4 ↔ 2022.3 steps rewrite a type table entry only when a value rule exists;
    // with no rule table (the 6000.0 steps) every class with a target tree is replaced.
    let value_rules = Step::between(from, to).ok().and_then(|s| s.dir()).is_some();
    bundle
        .files()
        .iter()
        .flat_map(|f| f.types())
        .filter(|t| !value_rules || rules::unconvertible(t.class_id).is_none())
        .filter(|t| trees::has(to, t.class_id))
        .count()
}

/// How the converted bundle is written: the source's block compression, and the block table
/// labelled LZ4HC, which is what both measured editors write (header flags `0x43` / `0x243`).
fn write_options(bundle: &Bundle) -> WriteOptions {
    WriteOptions {
        // The low six flag bits are the compression the block table is labelled with.
        // Unity writes `0x3` (LZ4HC) there even for uncompressed storage blocks, so the
        // table itself is compressed with LZ4 whatever the blocks use.
        info_flag_bits: Some(3),
        info_compression: Some(Compression::Lz4),
        ..WriteOptions::like(bundle)
    }
}

/// The header fields the report shows.
fn head(bundle: &Bundle) -> Head {
    let header = bundle.header();
    Head {
        unity_fs: header.version,
        flags: header.flags,
        serialized: bundle.files().first().map_or(0, |f| f.version()),
        unity_version: bundle
            .files()
            .first()
            .map_or_else(String::new, |f| f.unity_version().to_owned()),
    }
}

/// Refuse the input path and, without `force`, an existing output path.
pub fn guard(input: &Path, output: &Path, force: bool) -> Result<()> {
    if same_file(input, output)? {
        bail!(
            "refusing to retarget {} onto itself: the input is read-only, the result must go to a new path",
            input.display()
        );
    }
    if output.exists() && !force {
        bail!(
            "{} already exists; pass --force to overwrite the output (the input is never touched)",
            output.display()
        );
    }
    Ok(())
}

/// Whether two paths name the same file (canonically equal, or the same inode).
pub fn same_file(input: &Path, output: &Path) -> Result<bool> {
    let a = std::fs::canonicalize(input).with_context(|| format!("reading {}", input.display()))?;
    let b = if output.exists() {
        std::fs::canonicalize(output)?
    } else {
        let parent = output.parent().unwrap_or_else(|| Path::new("."));
        let name = output.file_name().context("the output has no file name")?;
        std::fs::canonicalize(parent)
            .unwrap_or_else(|_| parent.to_path_buf())
            .join(name)
    };
    if a == b {
        return Ok(true);
    }
    same_inode(input, output)
}

#[cfg(unix)]
fn same_inode(input: &Path, output: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (Ok(a), Ok(b)) = (std::fs::metadata(input), std::fs::metadata(output)) else {
        return Ok(false);
    };
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(not(unix))]
fn same_inode(_input: &Path, _output: &Path) -> Result<bool> {
    Ok(false)
}

/// The only function in this workspace that creates the retargeted bundle.
///
/// It writes to a fresh temporary file next to `output` and renames that onto `output`.
/// The input path is never opened for writing, truncated, renamed or removed; the guard
/// makes sure `output` is a different file (and a different inode) than `input`.
pub fn write_output(input: &Path, output: &Path, bytes: &[u8], force: bool) -> Result<()> {
    guard(input, output, force)?;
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
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&candidate);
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
    if let Err(e) = std::fs::rename(&temp, output) {
        let _ = std::fs::remove_file(&temp);
        return Err(e).with_context(|| format!("moving the result to {}", output.display()));
    }
    Ok(())
}

/// A retarget of a bundle already in memory, for tests: returns the bytes and the report.
pub fn retarget_bytes(input: &Path, from: Version, to: Version) -> Result<(Vec<u8>, Report)> {
    let step = Step::between(from, to)?;
    let mut bundle = Bundle::open(input)?;
    let dir = step.dir();
    let mut builder = Builder::new(from, to, &input.display().to_string(), "(memory)");
    let before = head(&bundle);
    let files = bundle.files().len();
    let mut edits = Vec::new();
    collect(&bundle, step, to, &mut builder, &mut edits)?;
    replace_trees(&mut bundle, to, &mut builder)?;
    set_headers(&mut bundle, to)?;
    let types = replaced_count(&bundle, to, from);
    bundle
        .edit(&edits)
        .context("re-encoding the converted objects")?;
    let bytes = bundle.to_bytes(&write_options(&bundle))?;
    let written = Bundle::from_bytes(&bytes)?;
    let after = head(&written);
    builder.set_check(check::check(&written, to));
    let report = builder.finish(dir, Container { before, after }, files, types);
    Ok((bytes, report))
}

/// Check a bundle without converting it.
pub fn check_path(path: &Path, at: Version) -> Result<CheckSummary> {
    let bundle = Bundle::open(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(check::check(&bundle, at))
}
