//! Field paths: `m_Name`, `m_SavedProperties/m_TexEnvs[0]/first`, `m_Children.2`.
//!
//! A path is the route from a document's body to one value: field names of structs separated
//! by `/` or `.`, array elements written `[i]` (or `.i`). The same walk exists twice, because
//! the crate keeps two trees for one document: the inferred field tree ([`Val`], what a reader
//! sees) and the parsed nodes ([`Node`], the exact spelling). Reading a path ([`lookup`],
//! [`lookup_mut`], [`paths_of`]) works on the field tree; writing one ([`node_set`]) works on
//! the nodes, so an edit keeps every other line of the document as Unity wrote it.
//!
//! A failed lookup does not just say "missing": it reports the deepest prefix that does exist
//! and the nearest existing sibling of the step that failed, which is what a caller needs to
//! correct a path it guessed.

use anyhow::{bail, Result};
use std::fmt;
use unity_asset_io::Val;
use unity_asset_yaml::Node;

mod suggest;

use suggest::failure;

/// One step of a field path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A field of a struct, by name.
    Field(String),
    /// An element of an array, by index.
    Index(usize),
}

/// A parsed field path: the steps from a document body to one value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldPath {
    steps: Vec<Step>,
}

impl FieldPath {
    /// Parse `text` (`m_Name`, `m_Children[2]`, `m_Father/fileID`, `m_Children.2`).
    pub fn parse(text: &str) -> Result<FieldPath> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            bail!("empty field path");
        }
        if trimmed.starts_with('.') || trimmed.starts_with('/') {
            bail!("field path {text:?} starts with a separator");
        }
        if trimmed.ends_with('.') || trimmed.ends_with('/') {
            bail!("field path {text:?} ends with a separator");
        }
        if trimmed.contains("..") || trimmed.contains("//") {
            bail!("field path {text:?} has an empty segment");
        }
        let mut steps: Vec<Step> = Vec::new();
        let mut name = String::new();
        let mut chars = trimmed.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '.' | '/' => flush(&mut name, &mut steps)?,
                '[' => {
                    flush(&mut name, &mut steps)?;
                    let mut digits = String::new();
                    loop {
                        match chars.next() {
                            Some(']') => break,
                            Some(d) if d.is_ascii_digit() => digits.push(d),
                            Some(other) => {
                                bail!("field path {text:?}: `[` takes an index, found {other:?}")
                            }
                            None => bail!("field path {text:?}: unterminated `[`"),
                        }
                    }
                    if digits.is_empty() {
                        bail!("field path {text:?}: empty `[]`");
                    }
                    steps.push(Step::Index(index(&digits, text)?));
                }
                _ => name.push(c),
            }
        }
        flush(&mut name, &mut steps)?;
        if steps.is_empty() {
            bail!("empty field path");
        }
        Ok(FieldPath { steps })
    }

    /// Build a path from steps (used by [`paths_of`]).
    pub fn from_steps(steps: Vec<Step>) -> FieldPath {
        FieldPath { steps }
    }

    /// The steps, outermost first.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// True when the path names the document body itself.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

impl fmt::Display for FieldPath {
    /// Write the path back in the `name[i]/name` form [`FieldPath::parse`] accepts.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Field(name) => {
                    if i > 0 {
                        f.write_str("/")?;
                    }
                    f.write_str(name)?;
                }
                Step::Index(at) => write!(f, "[{at}]")?,
            }
        }
        Ok(())
    }
}

fn index(digits: &str, text: &str) -> Result<usize> {
    digits
        .parse()
        .map_err(|_| anyhow::anyhow!("field path {text:?}: index {digits} is too large"))
}

/// End the current name segment, turning a bare number into an index (`m_Children.2`).
fn flush(name: &mut String, steps: &mut Vec<Step>) -> Result<()> {
    if name.is_empty() {
        return Ok(());
    }
    let taken = std::mem::take(name);
    if taken.chars().all(|c| c.is_ascii_digit()) {
        steps.push(Step::Index(index(&taken, &taken)?));
    } else {
        steps.push(Step::Field(taken));
    }
    Ok(())
}

/// Why a field path does not name a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookupError {
    /// The path as the caller wrote it.
    pub path: String,
    /// The deepest prefix of it that does exist (empty for the document body).
    pub found: String,
    /// What went wrong at the step after that prefix.
    pub reason: String,
    /// The nearest existing sibling of the step that failed, when the container has one.
    pub nearest: Option<String>,
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.reason)?;
        match &self.nearest {
            Some(n) => write!(f, "; nearest existing sibling: `{n}`"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for LookupError {}

impl LookupError {
    /// A failure with no context (only reachable if a tree changed under the walk).
    fn missing(path: &FieldPath) -> LookupError {
        LookupError {
            path: path.to_string(),
            found: String::new(),
            reason: format!("`{path}` does not exist"),
            nearest: None,
        }
    }
}

/// The value `path` names in `root`.
pub fn lookup<'a>(root: &'a Val, path: &FieldPath) -> Result<&'a Val, LookupError> {
    let mut cur = root;
    for (i, step) in path.steps().iter().enumerate() {
        match step_of(cur, step) {
            Some(next) => cur = next,
            None => return Err(failure(path, &path.steps()[..i], cur, step)),
        }
    }
    Ok(cur)
}

/// Mutable access to the value `path` names in `root`.
pub fn lookup_mut<'a>(root: &'a mut Val, path: &FieldPath) -> Result<&'a mut Val, LookupError> {
    lookup(root, path)?;
    walk_mut(root, path.steps()).ok_or_else(|| LookupError::missing(path))
}

fn step_of<'a>(value: &'a Val, step: &Step) -> Option<&'a Val> {
    match step {
        Step::Field(name) => value.get(name),
        Step::Index(at) => value.as_arr()?.get(*at),
    }
}

/// Move down a tree that [`lookup`] has already validated.
fn walk_mut<'a>(cur: &'a mut Val, steps: &[Step]) -> Option<&'a mut Val> {
    let Some((step, rest)) = steps.split_first() else {
        return Some(cur);
    };
    let next = match (step, cur) {
        (Step::Field(name), Val::Obj(fields)) => fields
            .iter_mut()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v),
        (Step::Index(at), Val::Arr(items)) => items.get_mut(*at),
        _ => None,
    }?;
    walk_mut(next, rest)
}

/// Every field path of `root`, in document order, leaves and containers alike.
///
/// A reference is listed as one path (`m_Father`), never as its members
/// (`m_Father/fileID`): the dialect spells a pointer as one value. Reading such a member still
/// works ([`lookup`] walks the struct as it stands), it is just not a field of its own.
///
/// `max_depth` caps the number of steps (`Some(1)` lists the top-level fields only).
pub fn paths_of(root: &Val, max_depth: Option<usize>) -> Vec<String> {
    let mut out = Vec::new();
    let mut steps: Vec<Step> = Vec::new();
    collect(root, &mut steps, max_depth, &mut out);
    out
}

fn collect(value: &Val, steps: &mut Vec<Step>, max_depth: Option<usize>, out: &mut Vec<String>) {
    match value {
        Val::Obj(fields) => {
            for (name, child) in fields {
                steps.push(Step::Field(name.clone()));
                emit(child, steps, max_depth, out);
                steps.pop();
            }
        }
        Val::Arr(items) => {
            for (at, child) in items.iter().enumerate() {
                steps.push(Step::Index(at));
                emit(child, steps, max_depth, out);
                steps.pop();
            }
        }
        _ => {}
    }
}

fn emit(value: &Val, steps: &mut Vec<Step>, max_depth: Option<usize>, out: &mut Vec<String>) {
    if max_depth.is_some_and(|max| steps.len() > max) {
        return;
    }
    out.push(FieldPath::from_steps(steps.clone()).to_string());
    // A reference is one value, whatever its spelling (`{fileID: 9}` and
    // `{fileID: 9, guid: …, type: 3}` alike): its members are not fields of their own, so the
    // list stops at it, the same way it stops at a scalar.
    if is_reference(value) {
        return;
    }
    collect(value, steps, max_depth, out);
}

/// True for a value the text dialect spells as a reference (a mapping with a `fileID`).
fn is_reference(value: &Val) -> bool {
    value.get("fileID").is_some()
}

/// The node `path` names in a document body (the spelling tree of [`lookup`]).
pub fn node_get<'a>(body: &'a Node, path: &FieldPath) -> Option<&'a Node> {
    let mut cur = body;
    for step in path.steps() {
        cur = match step {
            Step::Field(name) => cur.get(name)?,
            Step::Index(at) => cur.as_seq()?.get(*at)?,
        };
    }
    Some(cur)
}

/// Replace the node `path` names in a document body with `value`.
///
/// `false` means the path does not exist in the nodes (the field tree and the nodes disagree,
/// which the text dialect only does for a key it rewrites, such as `_typelessdata`).
pub fn node_set(body: &mut Node, path: &FieldPath, value: Node) -> bool {
    set_at(body, path.steps(), value)
}

fn set_at(node: &mut Node, steps: &[Step], value: Node) -> bool {
    let Some((step, rest)) = steps.split_first() else {
        *node = value;
        return true;
    };
    match step {
        Step::Field(name) => match node.as_map_mut() {
            Some(map) => match map.iter_mut().find(|(key, _)| key == name) {
                Some(slot) => set_at(&mut slot.1, rest, value),
                None => false,
            },
            None => false,
        },
        Step::Index(at) => match node {
            Node::Seq(items) | Node::FlowSeq(items) => match items.get_mut(*at) {
                Some(slot) => set_at(slot, rest, value),
                None => false,
            },
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{lookup, lookup_mut, node_get, node_set, paths_of, FieldPath, Step};
    use unity_asset_io::Val;
    use unity_asset_yaml::Node;

    fn obj(fields: &[(&str, Val)]) -> Val {
        Val::Obj(
            fields
                .iter()
                .map(|(name, v)| ((*name).to_owned(), v.clone()))
                .collect(),
        )
    }

    fn sample() -> Val {
        obj(&[
            ("m_Name", Val::Str("Cube".into())),
            ("m_Layer", Val::Int(5)),
            (
                "m_Children",
                Val::Arr(vec![
                    obj(&[("fileID", Val::Int(11))]),
                    obj(&[("fileID", Val::Int(22))]),
                ]),
            ),
            (
                "m_TexEnvs",
                Val::Arr(vec![obj(&[(
                    "first",
                    obj(&[("name", Val::Str("_MainTex".into()))]),
                )])]),
            ),
        ])
    }

    fn path(text: &str) -> FieldPath {
        FieldPath::parse(text).expect("a valid path")
    }

    #[test]
    fn parses_both_separators_and_indices() {
        assert_eq!(path("m_Name").steps(), &[Step::Field("m_Name".into())]);
        assert_eq!(
            path("m_Children[1]").steps(),
            &[Step::Field("m_Children".into()), Step::Index(1)]
        );
        assert_eq!(path("m_Children.1").steps(), path("m_Children[1]").steps());
        assert_eq!(
            path("m_TexEnvs[0]/first.name").steps(),
            &[
                Step::Field("m_TexEnvs".into()),
                Step::Index(0),
                Step::Field("first".into()),
                Step::Field("name".into()),
            ]
        );
        assert_eq!(path("m_TexEnvs[0]/first").to_string(), "m_TexEnvs[0]/first");
        assert_eq!(path("m_Children.2").to_string(), "m_Children[2]");
    }

    #[test]
    fn rejects_broken_paths() {
        for text in [
            "",
            " ",
            "/m_Name",
            "m_Name/",
            "m_Foo//m_Bar",
            "m_Foo..m_Bar",
            "m_Foo[",
            "m_Foo[]",
            "m_Foo[x]",
        ] {
            assert!(FieldPath::parse(text).is_err(), "{text:?} should not parse");
        }
    }

    #[test]
    fn reads_scalars_arrays_and_structs() {
        let v = sample();
        assert_eq!(
            lookup(&v, &path("m_Name")).expect("m_Name"),
            &Val::Str("Cube".into())
        );
        assert_eq!(lookup(&v, &path("m_Layer")).expect("m_Layer"), &Val::Int(5));
        assert_eq!(
            lookup(&v, &path("m_Children[1]/fileID")).expect("fileID"),
            &Val::Int(22)
        );
        assert_eq!(
            lookup(&v, &path("m_TexEnvs[0]/first/name")).expect("name"),
            &Val::Str("_MainTex".into())
        );
    }

    #[test]
    fn a_missing_field_names_the_nearest_sibling() {
        let err = lookup(&sample(), &path("m_Namx")).expect_err("no m_Namx");
        assert_eq!(err.nearest.as_deref(), Some("m_Name"));
        assert!(err.reason.contains("no field `m_Namx`"), "{}", err.reason);

        let err = lookup(&sample(), &path("m_Children[0]/fileIDx")).expect_err("no fileIDx");
        assert_eq!(err.found, "m_Children[0]");
        assert_eq!(err.nearest.as_deref(), Some("m_Children[0]/fileID"));
    }

    #[test]
    fn an_out_of_range_index_names_the_last_element() {
        let err = lookup(&sample(), &path("m_Children[7]")).expect_err("no index 7");
        assert_eq!(err.nearest.as_deref(), Some("m_Children[1]"));
        assert!(
            err.reason.contains("index 7 is out of range"),
            "{}",
            err.reason
        );

        let err = lookup(&sample(), &path("m_Name/x")).expect_err("a string has no fields");
        assert!(err.reason.contains("not a struct"), "{}", err.reason);
    }

    #[test]
    fn lookup_mut_edits_in_place() {
        let mut v = sample();
        *lookup_mut(&mut v, &path("m_Children[0]/fileID")).expect("fileID") = Val::Int(99);
        assert_eq!(
            lookup(&v, &path("m_Children[0]/fileID")).expect("fileID"),
            &Val::Int(99)
        );
        assert!(lookup_mut(&mut v, &path("m_Children[9]")).is_err());
    }

    #[test]
    fn lists_paths_with_a_depth_cap() {
        let v = sample();
        assert_eq!(
            paths_of(&v, None),
            [
                "m_Name",
                "m_Layer",
                "m_Children",
                "m_Children[0]",
                "m_Children[1]",
                "m_TexEnvs",
                "m_TexEnvs[0]",
                "m_TexEnvs[0]/first",
                "m_TexEnvs[0]/first/name",
            ]
        );
        assert_eq!(
            paths_of(&v, Some(1)),
            ["m_Name", "m_Layer", "m_Children", "m_TexEnvs"]
        );
        assert_eq!(
            paths_of(&v, Some(2)),
            [
                "m_Name",
                "m_Layer",
                "m_Children",
                "m_Children[0]",
                "m_Children[1]",
                "m_TexEnvs",
                "m_TexEnvs[0]",
            ]
        );
    }

    #[test]
    fn a_reference_is_one_leaf_whatever_its_spelling() {
        let v = obj(&[
            ("m_Father", obj(&[("fileID", Val::Int(9))])),
            (
                "m_Script",
                obj(&[
                    ("fileID", Val::Int(0)),
                    ("guid", Val::Str("0".repeat(32))),
                    ("type", Val::Int(2)),
                ]),
            ),
        ]);
        assert_eq!(paths_of(&v, None), ["m_Father", "m_Script"]);
        // Its members are still readable: the walk lays out the struct as it stands.
        assert_eq!(
            lookup(&v, &path("m_Script/guid")).expect("guid"),
            &Val::Str("0".repeat(32))
        );
    }

    #[test]
    fn nodes_carry_the_same_paths() {
        let body = Node::map_from([
            ("m_Name", Node::str("Cube")),
            ("m_Layer", Node::int(5)),
            ("m_Father", Node::file_ref(7)),
        ]);
        let path = FieldPath::parse("m_Father/fileID").expect("a valid path");
        assert_eq!(node_get(&body, &path).and_then(Node::as_i64), Some(7));
        assert!(node_get(&body, &FieldPath::parse("m_Father/guid").expect("path")).is_none());
        assert!(!node_set(
            &mut body.clone(),
            &FieldPath::parse("m_Father/guid").expect("path"),
            Node::int(1)
        ));
    }

    #[test]
    fn node_set_replaces_a_leaf_and_a_struct() {
        let mut body = Node::map_from([
            ("m_Name", Node::str("Cube")),
            ("m_Father", Node::file_ref(7)),
        ]);
        assert!(node_set(&mut body, &path("m_Name"), Node::str("Sphere")));
        assert_eq!(body.get("m_Name").and_then(Node::as_str), Some("Sphere"));
        assert!(node_set(&mut body, &path("m_Father"), Node::file_ref(9)));
        assert_eq!(
            body.get("m_Father")
                .and_then(|n| n.get("fileID"))
                .and_then(Node::as_i64),
            Some(9)
        );
        assert!(node_set(&mut body, &path("m_Father/fileID"), Node::int(11)));
        assert_eq!(
            node_get(&body, &path("m_Father/fileID")).and_then(Node::as_i64),
            Some(11)
        );
    }

    #[test]
    fn a_path_inside_a_flow_map_is_reachable() {
        let body = Node::map_from([("m_Rotation", Node::flow_from([("w", Node::int(1))]))]);
        let path = FieldPath::parse("m_Rotation/w").expect("a valid path");
        let mut body = body;
        assert!(node_set(&mut body, &path, Node::float(0.5)));
        assert_eq!(
            node_get(&body, &path).and_then(Node::scalar_text),
            Some("0.5")
        );
    }
}
