//! Structural comparison of two sets of Unity objects.
//!
//! `unity-asset diff` compares two text assets (or two bundles) at field-path granularity:
//! documents are paired by `(path id, class)`, and what is inside a paired document is
//! compared as values, not as text. Unity's text form spells one value in several ways —
//! `{fileID: 5}` and `{m_FileID: 0, m_PathID: 5}` are one `PPtr`, a zero is `0`, `0.0` or
//! `-0`, and `1` may be a bool — so both sides are read as [`Val`] and compared by meaning.
//! A document's fields compare as a map by name (declaration order is not a value) and an
//! array by index; a path only one side has is reported whole, at its topmost field.

use unity_asset_io::Val;

/// How deep a comparison descends before it reports the rest of a subtree as one change
/// (a guard against a pathological tree, never reached by Unity's own layout).
const MAX_DEPTH: usize = 64;

/// One document on either side: the identity it is paired by plus the field tree.
#[derive(Clone, Debug)]
pub struct Doc {
    /// The path id: the `&<id>` of the text marker, the object-table entry of a bundle.
    pub path_id: i64,
    /// The Unity class id (`137` is a `SkinnedMeshRenderer`).
    pub class_id: i32,
    /// The class name the side spells (`SkinnedMeshRenderer`).
    pub class: String,
    /// The field tree.
    pub val: Val,
}

impl Doc {
    /// A document to compare.
    pub fn new(path_id: i64, class_id: i32, class: impl Into<String>, val: Val) -> Doc {
        Doc {
            path_id,
            class_id,
            class: class.into(),
            val,
        }
    }

    /// What pairs this document with one of the other side.
    fn key(&self) -> (i64, i32) {
        (self.path_id, self.class_id)
    }
}

/// A field whose value differs between the two sides.
#[derive(Clone, Debug)]
pub struct Change {
    /// The field path, in the `m_Children[0]/m_Father` form `unity-asset paths` prints.
    pub field: String,
    /// The value on the left (old) side.
    pub old: Val,
    /// The value on the right (new) side.
    pub new: Val,
}

/// A field one side has and the other does not (the whole subtree, at the topmost path).
#[derive(Clone, Debug)]
pub struct Present {
    /// The field path, in the `m_Children[0]/m_Father` form `unity-asset paths` prints.
    pub field: String,
    /// The value there.
    pub value: Val,
}

/// The differences inside one paired document.
#[derive(Clone, Debug)]
pub struct DocDiff {
    /// The path id both sides agree on.
    pub path_id: i64,
    /// The class id both sides agree on.
    pub class_id: i32,
    /// The class name.
    pub class: String,
    /// Fields both sides have, with a different value.
    pub changed: Vec<Change>,
    /// Fields only the right (new) side has.
    pub added: Vec<Present>,
    /// Fields only the left (old) side has.
    pub removed: Vec<Present>,
}
impl DocDiff {
    /// True when the document is equal on both sides.
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }
}

/// Which kinds of difference a report keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Only {
    /// Everything.
    #[default]
    All,
    /// Documents and fields the right side has and the left does not.
    Added,
    /// Documents and fields the left side has and the right does not.
    Removed,
    /// Fields both sides have with a different value.
    Changed,
}

/// What changed between two sides.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Documents only the right (new) side holds, in its order.
    pub added: Vec<Doc>,
    /// Documents only the left (old) side holds, in its order.
    pub removed: Vec<Doc>,
    /// Paired documents that differ, in the left side's order.
    pub documents: Vec<DocDiff>,
}

/// The counts a report is summarised by (what `--json` prints under `summary`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Documents only the new side holds.
    pub documents_added: usize,
    /// Documents only the old side holds.
    pub documents_removed: usize,
    /// Paired documents that differ.
    pub documents_changed: usize,
    /// Fields both sides have with a different value.
    pub fields_changed: usize,
    /// Fields only the new side has.
    pub fields_added: usize,
    /// Fields only the old side has.
    pub fields_removed: usize,
}

impl Report {
    /// Compare two sides: `left` is the old one, `right` the new one. Documents pair by
    /// `(path id, class)` in the order they are found, so a key both sides hold twice (two
    /// SerializedFiles of one bundle) pairs the first with the first, and the surplus is
    /// reported as added or removed.
    pub fn compare(left: &[Doc], right: &[Doc]) -> Report {
        let mut paired = vec![false; right.len()];
        let mut report = Report::default();
        for old in left {
            let found = right
                .iter()
                .enumerate()
                .position(|(at, new)| !paired[at] && new.key() == old.key());
            match found {
                Some(at) => {
                    paired[at] = true;
                    let diff = document_diff(old, &right[at]);
                    if !diff.is_empty() {
                        report.documents.push(diff);
                    }
                }
                None => report.removed.push(old.clone()),
            }
        }
        for (at, new) in right.iter().enumerate() {
            if !paired[at] {
                report.added.push(new.clone());
            }
        }
        report
    }

    /// True when nothing differs.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.documents.is_empty()
    }

    /// Keep only the kinds of difference `only` names, dropping empty documents.
    pub fn retain(&mut self, only: Only) {
        match only {
            Only::All => {}
            Only::Added => {
                self.removed.clear();
                self.documents.retain_mut(|doc| {
                    doc.changed.clear();
                    doc.removed.clear();
                    !doc.added.is_empty()
                });
            }
            Only::Removed => {
                self.added.clear();
                self.documents.retain_mut(|doc| {
                    doc.changed.clear();
                    doc.added.clear();
                    !doc.removed.is_empty()
                });
            }
            Only::Changed => {
                self.added.clear();
                self.removed.clear();
                self.documents.retain_mut(|doc| {
                    doc.added.clear();
                    doc.removed.clear();
                    !doc.changed.is_empty()
                });
            }
        }
    }

    /// The counts of what the report holds.
    pub fn summary(&self) -> Summary {
        Summary {
            documents_added: self.added.len(),
            documents_removed: self.removed.len(),
            documents_changed: self.documents.len(),
            fields_changed: self.documents.iter().map(|d| d.changed.len()).sum(),
            fields_added: self.documents.iter().map(|d| d.added.len()).sum(),
            fields_removed: self.documents.iter().map(|d| d.removed.len()).sum(),
        }
    }
}

/// The differences of one paired document.
fn document_diff(left: &Doc, right: &Doc) -> DocDiff {
    let mut out = DocDiff {
        path_id: left.path_id,
        class_id: left.class_id,
        class: left.class.clone(),
        changed: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
    };
    let mut path = Path::default();
    walk(&left.val, &right.val, &mut path, 0, &mut out);
    out
}

/// Compare two values, reporting what is below them.
fn walk(left: &Val, right: &Val, path: &mut Path, depth: usize, out: &mut DocDiff) {
    if same(left, right) {
        return;
    }
    if depth >= MAX_DEPTH {
        change(path, left, right, out);
        return;
    }
    match (left, right) {
        (Val::Obj(a), Val::Obj(b)) if left.pptr().is_none() && right.pptr().is_none() => {
            for (name, value) in a {
                path.name(name);
                match b.iter().find(|(other, _)| other == name) {
                    Some((_, pair)) => walk(value, pair, path, depth + 1, out),
                    None => out.removed.push(Present {
                        field: path.text(),
                        value: value.clone(),
                    }),
                }
                path.pop();
            }
            for (name, value) in b {
                if a.iter().any(|(other, _)| other == name) {
                    continue;
                }
                path.name(name);
                out.added.push(Present {
                    field: path.text(),
                    value: value.clone(),
                });
                path.pop();
            }
        }
        (Val::Arr(a), Val::Arr(b)) => {
            let shared = a.len().min(b.len());
            for (at, (old, new)) in a.iter().zip(b).enumerate() {
                path.index(at);
                walk(old, new, path, depth + 1, out);
                path.pop();
            }
            for (at, value) in a.iter().enumerate().skip(shared) {
                path.index(at);
                out.removed.push(Present {
                    field: path.text(),
                    value: value.clone(),
                });
                path.pop();
            }
            for (at, value) in b.iter().enumerate().skip(shared) {
                path.index(at);
                out.added.push(Present {
                    field: path.text(),
                    value: value.clone(),
                });
                path.pop();
            }
        }
        _ => change(path, left, right, out),
    }
}

/// Report the whole of `left` and `right` at `path` as one change.
fn change(path: &Path, left: &Val, right: &Val, out: &mut DocDiff) {
    out.changed.push(Change {
        field: path.text(),
        old: left.clone(),
        new: right.clone(),
    });
}

/// The field path a difference is filed under.
#[derive(Default)]
struct Path {
    text: String,
    marks: Vec<usize>,
}

impl Path {
    /// Descend into the field `name`.
    fn name(&mut self, name: &str) {
        self.marks.push(self.text.len());
        if !self.text.is_empty() {
            self.text.push('/');
        }
        self.text.push_str(name);
    }

    /// Descend into the array element `at`.
    fn index(&mut self, at: usize) {
        self.marks.push(self.text.len());
        self.text.push('[');
        self.text.push_str(&at.to_string());
        self.text.push(']');
    }

    /// Back up one step.
    fn pop(&mut self) {
        if let Some(mark) = self.marks.pop() {
            self.text.truncate(mark);
        }
    }

    /// The path as it stands.
    fn text(&self) -> String {
        self.text.clone()
    }
}

/// True when both values mean the same thing.
fn same(left: &Val, right: &Val) -> bool {
    if is_number(left) && is_number(right) {
        return numeric(left, right);
    }
    match (left, right) {
        (Val::Bool(a), Val::Bool(b)) => a == b,
        // The text form cannot say whether `0`/`1` is an int or a bool.
        (Val::Bool(a), other) | (other, Val::Bool(a)) => flag(other) == Some(*a),
        (Val::Str(a), Val::Str(b)) => a == b,
        (Val::Bytes(a) | Val::Typeless(a), Val::Bytes(b) | Val::Typeless(b)) => a == b,
        (Val::Arr(a), Val::Arr(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
        }
        (Val::Obj(a), Val::Obj(b)) => {
            // A reference compares as the reference it is, whichever of the two spellings
            // it came in. A reference that names another file by guid is not a `PPtr`
            // (only a bundle's externals list gives its file index), so it compares as the
            // members it is spelled with.
            if let (Some(x), Some(y)) = (left.pptr(), right.pptr()) {
                return x == y;
            }
            a.len() == b.len()
                && a.iter().all(|(name, value)| {
                    b.iter()
                        .any(|(other, pair)| other == name && same(value, pair))
                })
        }
        _ => false,
    }
}

/// True for the four numeric value kinds.
fn is_number(value: &Val) -> bool {
    matches!(
        value,
        Val::Int(_) | Val::UInt(_) | Val::F32(_) | Val::F64(_)
    )
}

/// True when two numbers denote the same number (`0` and `-0`, `1` and `1.0` alike).
fn numeric(left: &Val, right: &Val) -> bool {
    match (left, right) {
        (Val::Int(a), Val::Int(b)) => a == b,
        (Val::UInt(a), Val::UInt(b)) => a == b,
        (Val::Int(a), Val::UInt(b)) => *a >= 0 && (*a as u128) == u128::from(*b),
        (Val::UInt(a), Val::Int(b)) => *b >= 0 && u128::from(*a) == (*b as u128),
        _ => as_f64(left) == as_f64(right),
    }
}

/// Any numeric value as `f64` (a widened `f32`, an exact small integer).
fn as_f64(value: &Val) -> f64 {
    match value {
        Val::F32(f) => f64::from(*f),
        Val::F64(f) => *f,
        Val::Int(i) => *i as f64,
        Val::UInt(u) => *u as f64,
        _ => f64::NAN,
    }
}

/// A value as a flag: only `0` and `1` can be `false` and `true`.
fn flag(value: &Val) -> Option<bool> {
    match value.as_i64()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An object with the given fields.
    fn obj(fields: &[(&str, Val)]) -> Val {
        Val::Obj(
            fields
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
        )
    }

    /// A string value.
    fn str_val(text: &str) -> Val {
        Val::Str(text.to_owned())
    }

    /// A document of the class these tests compare.
    fn doc(path_id: i64, val: Val) -> Doc {
        Doc::new(path_id, 137, "SkinnedMeshRenderer", val)
    }

    #[test]
    fn two_spellings_of_one_value_are_equal() {
        let text = obj(&[("m_Script", obj(&[("fileID", Val::Int(5))]))]);
        let tree = obj(&[(
            "m_Script",
            obj(&[("m_FileID", Val::Int(0)), ("m_PathID", Val::Int(5))]),
        )]);
        assert!(same(&text, &tree));
        assert!(same(&Val::F32(-0.0), &Val::Int(0)));
        assert!(same(&Val::Int(1), &Val::F64(1.0)));
        assert!(same(&Val::Bool(true), &Val::Int(1)));
        assert!(!same(&Val::Bool(true), &Val::Int(2)));
        assert!(!same(&Val::Int(1), &Val::Int(2)));
        // Field order is not a value.
        assert!(same(
            &obj(&[("x", Val::Int(1)), ("y", Val::Int(2))]),
            &obj(&[("y", Val::Int(2)), ("x", Val::Int(1))])
        ));
        // A reference into another file is not the same reference as a local one.
        let other_file = obj(&[
            ("fileID", Val::Int(5)),
            ("guid", str_val("ab")),
            ("type", Val::Int(2)),
        ]);
        assert!(!same(
            &obj(&[("m_Script", other_file)]),
            &obj(&[("m_Script", obj(&[("fileID", Val::Int(5))]))])
        ));
        assert!(same(
            &obj(&[("m_Script", obj(&[("fileID", Val::Int(0))]))]),
            &obj(&[(
                "m_Script",
                obj(&[("m_FileID", Val::Int(0)), ("m_PathID", Val::Int(0))])
            )])
        ));
    }

    #[test]
    fn a_changed_leaf_is_reported_with_its_path() {
        let left = doc(
            7,
            obj(&[("m_Name", str_val("a")), ("m_Enabled", Val::Int(1))]),
        );
        let right = doc(
            7,
            obj(&[("m_Name", str_val("b")), ("m_Enabled", Val::Int(1))]),
        );
        let report = Report::compare(&[left], &[right]);
        assert_eq!(report.documents.len(), 1);
        let diff = &report.documents[0];
        assert_eq!(
            (diff.path_id, diff.class.as_str()),
            (7, "SkinnedMeshRenderer")
        );
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].field, "m_Name");
        assert!(diff.added.is_empty() && diff.removed.is_empty());
        assert!(report.added.is_empty() && report.removed.is_empty());
    }

    #[test]
    fn nested_arrays_and_missing_fields_are_reported() {
        let left = doc(
            1,
            obj(&[
                ("m_Name", str_val("x")),
                (
                    "m_Children",
                    Val::Arr(vec![obj(&[("m_Father", Val::Int(1))])]),
                ),
                ("m_Gone", Val::Int(3)),
            ]),
        );
        let right = doc(
            1,
            obj(&[
                ("m_Name", str_val("x")),
                (
                    "m_Children",
                    Val::Arr(vec![
                        obj(&[("m_Father", Val::Int(2))]),
                        obj(&[("m_Father", Val::Int(3))]),
                    ]),
                ),
                ("m_New", Val::Int(4)),
            ]),
        );
        let report = Report::compare(&[left], &[right]);
        let diff = &report.documents[0];
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].field, "m_Children[0]/m_Father");
        let added: Vec<&str> = diff.added.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(added, ["m_Children[1]", "m_New"]);
        let removed: Vec<&str> = diff.removed.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(removed, ["m_Gone"]);
        assert_eq!(
            report.summary(),
            Summary {
                documents_added: 0,
                documents_removed: 0,
                documents_changed: 1,
                fields_changed: 1,
                fields_added: 2,
                fields_removed: 1,
            }
        );
    }

    #[test]
    fn documents_pair_by_id_and_class() {
        let left = vec![doc(1, obj(&[("m_Name", str_val("a"))])), doc(2, obj(&[]))];
        let mut game_object = doc(3, obj(&[]));
        game_object.class_id = 1;
        game_object.class = "GameObject".to_owned();
        let right = vec![
            doc(1, obj(&[("m_Name", str_val("a"))])),
            doc(3, obj(&[])),
            game_object,
        ];
        let report = Report::compare(&left, &right);
        assert!(report.documents.is_empty());
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].path_id, 2);
        assert_eq!(report.added.len(), 2);
        assert_eq!(report.added[0].path_id, 3);
        assert_eq!(report.added[1].class, "GameObject");
        assert_eq!(report.summary().documents_added, 2);
        assert_eq!(report.summary().documents_removed, 1);
    }

    #[test]
    fn retain_keeps_one_kind_of_difference() {
        let left = vec![doc(
            1,
            obj(&[("m_Name", str_val("a")), ("m_Gone", Val::Int(1))]),
        )];
        let right = vec![
            doc(1, obj(&[("m_Name", str_val("b")), ("m_New", Val::Int(2))])),
            doc(2, obj(&[])),
        ];
        let kept = |only: Only| {
            let mut report = Report::compare(&left, &right);
            report.retain(only);
            report
        };

        let added = kept(Only::Added);
        assert!(added.removed.is_empty());
        assert_eq!(added.summary().documents_added, 1);
        assert_eq!(added.summary().fields_added, 1);

        let removed = kept(Only::Removed);
        assert!(removed.added.is_empty());
        assert_eq!(removed.summary().fields_removed, 1);

        let changed = kept(Only::Changed);
        assert!(changed.added.is_empty() && changed.removed.is_empty());
        assert_eq!(changed.summary().fields_changed, 1);
        assert_eq!(changed.documents[0].changed[0].field, "m_Name");
    }

    #[test]
    fn a_deep_subtree_is_reported_once() {
        let mut deep = Val::Int(1);
        let mut other = Val::Int(2);
        for _ in 0..(MAX_DEPTH + 2) {
            deep = Val::Arr(vec![deep]);
            other = Val::Arr(vec![other]);
        }
        let report = Report::compare(&[doc(1, deep)], &[doc(1, other)]);
        assert_eq!(report.documents[0].changed.len(), 1);
    }
}
