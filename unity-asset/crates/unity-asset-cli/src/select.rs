//! Choosing the text documents a field command acts on.
//!
//! A text asset holds one document per object, in file order, and the field commands name one
//! by `--path-id` (the `&<file id>` of the marker) and/or `--class`. Both are optional: a file
//! with a single document needs neither. When several documents match, the error names them,
//! because the next run should not have to guess.

use anyhow::{bail, Result};
use std::path::Path;
use unity_asset::{lookup, FieldPath, TextAsset, TextDocument};

/// How many candidate documents an error names before it says how many are left.
const SHOWN: usize = 8;

/// The indices of the documents `path_id` and `class` select, in file order.
pub fn matching(asset: &TextAsset, path_id: Option<i64>, class: Option<i32>) -> Vec<usize> {
    asset
        .documents()
        .iter()
        .enumerate()
        .filter(|(_, d)| {
            path_id.is_none_or(|wanted| wanted == d.file_id())
                && class.is_none_or(|wanted| wanted == d.class_id())
        })
        .map(|(at, _)| at)
        .collect()
}

/// The index of the one document `path_id` and `class` name.
pub fn document(
    asset: &TextAsset,
    file: &Path,
    path_id: Option<i64>,
    class: Option<i32>,
) -> Result<usize> {
    if asset.documents().is_empty() {
        bail!(
            "{} has no documents: importer metadata (.meta) and empty files hold none",
            file.display()
        );
    }
    let found = matching(asset, path_id, class);
    match found.as_slice() {
        [only] => Ok(*only),
        [] => Err(none(asset, file, path_id, class)),
        many => bail!(
            "{}: {} documents match{}; name one with --path-id: {}",
            file.display(),
            many.len(),
            wanted(path_id, class),
            candidates(asset, &found)
        ),
    }
}

/// The index of the one document that both matches the selection and holds `path`.
///
/// `--path-id` and `--class` stay optional even on a multi-document file when only one of those
/// documents has the field: the field itself then names the document, which is what a caller
/// typing a full path already knows. Anything still ambiguous keeps the candidates in the error.
pub fn document_with_field(
    asset: &TextAsset,
    file: &Path,
    path_id: Option<i64>,
    class: Option<i32>,
    path: &FieldPath,
) -> Result<usize> {
    let found = matching(asset, path_id, class);
    let holding: Vec<usize> = found
        .iter()
        .copied()
        .filter(|at| {
            asset
                .documents()
                .get(*at)
                .is_some_and(|d| lookup(d.val(), path).is_ok())
        })
        .collect();
    match holding.as_slice() {
        [only] => Ok(*only),
        [] => document(asset, file, path_id, class),
        several => bail!(
            "{}: {} documents{} hold {}; name one with --path-id: {}",
            file.display(),
            several.len(),
            wanted(path_id, class),
            path,
            candidates(asset, &holding)
        ),
    }
}

/// The error for a selection that matches no document.
pub fn none(
    asset: &TextAsset,
    file: &Path,
    path_id: Option<i64>,
    class: Option<i32>,
) -> anyhow::Error {
    anyhow::anyhow!(
        "{}: no document{} (the file holds {}: {})",
        file.display(),
        wanted(path_id, class),
        asset.documents().len(),
        candidates(asset, &(0..asset.documents().len()).collect::<Vec<usize>>())
    )
}

/// `GameObject &564584836897337511`, the way an error and the text output name a document.
pub fn label(doc: &TextDocument) -> String {
    format!("{} &{}", doc.type_name(), doc.file_id())
}

/// ` with path id 5`, ` of class 1`, both, or nothing.
fn wanted(path_id: Option<i64>, class: Option<i32>) -> String {
    let mut parts = Vec::new();
    if let Some(id) = path_id {
        parts.push(format!("path id {id}"));
    }
    if let Some(id) = class {
        parts.push(format!("class {id}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" with {}", parts.join(" and "))
    }
}

/// The documents as `1 &564584836897337511 GameObject, ...`, capped at [`SHOWN`].
fn candidates(asset: &TextAsset, at: &[usize]) -> String {
    let mut out: Vec<String> = at
        .iter()
        .take(SHOWN)
        .filter_map(|i| asset.documents().get(*i))
        .map(|d| format!("{} {}", d.class_id(), label(d)))
        .collect();
    if at.len() > SHOWN {
        out.push(format!("and {} more", at.len() - SHOWN));
    }
    out.join(", ")
}
