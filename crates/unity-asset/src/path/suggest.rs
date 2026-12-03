//! The failure of a lookup, told so that a caller can correct the path it guessed.
//!
//! A missing path is reported with the deepest prefix that does exist and the nearest existing
//! sibling of the step that failed (`nearest existing sibling: m_Name`), found by edit distance
//! over the field names of the container that was searched.

use super::{FieldPath, LookupError, Step};
use unity_asset_io::Val;

/// Describe the failure of `step` at `at` (the value the prefix `done` names).
pub(super) fn failure(path: &FieldPath, done: &[Step], at: &Val, step: &Step) -> LookupError {
    let found = FieldPath::from_steps(done.to_vec()).to_string();
    let (reason, nearest) = match step {
        Step::Field(name) => {
            let reason = match at {
                Val::Obj(_) if found.is_empty() => {
                    format!("no field `{name}` in the document body")
                }
                Val::Obj(_) => format!("no field `{name}` in `{found}`"),
                Val::Arr(items) => format!(
                    "`{}` is an array of {} item(s): `{name}` names no field",
                    label(&found),
                    items.len()
                ),
                _ => format!(
                    "`{}` is a single value, not a struct: it has no field `{name}`",
                    label(&found)
                ),
            };
            (reason, sibling(at, name, &found))
        }
        Step::Index(want) => match at {
            Val::Arr(items) => {
                let nearest = if items.is_empty() {
                    sibling_end(&found, None)
                } else {
                    sibling_end(&found, Some(items.len() - 1))
                };
                (
                    format!(
                        "index {want} is out of range: `{}` has {} item(s)",
                        label(&found),
                        items.len()
                    ),
                    nearest,
                )
            }
            _ => (
                format!(
                    "`{}` is not an array: index {want} names no element",
                    label(&found)
                ),
                None,
            ),
        },
    };
    LookupError {
        path: path.to_string(),
        found,
        reason,
        nearest,
    }
}

/// `the document` for the body itself, the path otherwise.
fn label(path: &str) -> &str {
    if path.is_empty() {
        "the document"
    } else {
        path
    }
}

/// The existing key of `at` closest to `want`, as a full path.
fn sibling(at: &Val, want: &str, prefix: &str) -> Option<String> {
    let Val::Obj(fields) = at else {
        return None;
    };
    let best = fields
        .iter()
        .map(|(name, _)| name)
        .min_by_key(|name| distance(name, want))?;
    Some(child_path(prefix, best))
}

/// The path of element `at` (the last one for `None`), or of the array itself.
fn sibling_end(prefix: &str, at: Option<usize>) -> Option<String> {
    let path = match at {
        Some(at) => child_path(prefix, &format!("[{at}]")),
        None => prefix.to_owned(),
    };
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

fn child_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else if name.starts_with('[') {
        format!("{prefix}{name}")
    } else {
        format!("{prefix}/{name}")
    }
}

/// Levenshtein distance, for the "did you mean" sibling.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if ca == *cb {
                diagonal
            } else {
                1 + diagonal.min(above).min(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}
