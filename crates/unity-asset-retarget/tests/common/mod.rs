//! Shared helpers for the offline gates: fixtures, value flattening and differences.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use unity_asset_io::{Bundle, Val};
use unity_asset_retarget::version::Version;

/// The compression variants a fixture pair exists for.
pub const VARIANTS: [&str; 3] = ["uncompressed", "lz4", "lzma"];

/// Path of the copied fixture bundle of `variant` and `version`.
pub fn fixture(variant: &str, version: Version) -> PathBuf {
    let name = match version {
        Version::V2019 => "2019.bundle",
        Version::V2022 => "2022.bundle",
        // There is one Unity 6 fixture, and it is metadata only (`tests/unity6.rs`).
        Version::V6000 => panic!("no 6000.0 bundle fixture: use the metadata fixture"),
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(variant)
        .join(name)
}

/// Open a fixture bundle.
pub fn open(variant: &str, version: Version) -> Bundle {
    Bundle::open(fixture(variant, version)).expect("the fixture bundle opens")
}

/// Every leaf of `value` under its `/`-separated path (`items[0]/field` for arrays).
pub fn flatten(prefix: &str, value: &Val, out: &mut BTreeMap<String, Val>) {
    match value {
        Val::Obj(fields) => {
            for (name, child) in fields {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                flatten(&path, child, out);
            }
        }
        Val::Arr(items) => {
            if items.is_empty() {
                out.insert(prefix.to_owned(), Val::Arr(Vec::new()));
            }
            for (i, child) in items.iter().enumerate() {
                flatten(&format!("{prefix}[{i}]"), child, out);
            }
        }
        leaf => {
            out.insert(prefix.to_owned(), leaf.clone());
        }
    }
}

/// The flattened tree of an object.
pub fn leaves(value: &Val) -> BTreeMap<String, Val> {
    let mut out = BTreeMap::new();
    flatten("", value, &mut out);
    out
}

/// A flattened tree with the build-specific parts blanked out, ready for comparison.
///
/// Two editors building the same sources assign their own path ids, so every `m_PathID`
/// is replaced by zero and the `m_RenderDataKey` hash (a hash over those ids) is dropped:
/// neither is a version difference.
pub fn comparable(value: &Val) -> BTreeMap<String, Val> {
    let mut out = leaves(value);
    out.retain(|path, _| !path.contains("m_RenderDataKey"));
    // An offset into the `.resS` payload of this build: each editor lays the streamed
    // bytes out differently, so the number is a property of the build, not of the version.
    out.retain(|path, _| !path.ends_with("m_StreamData/offset"));
    for (path, leaf) in &mut out {
        if path.ends_with("m_PathID") {
            *leaf = Val::Int(0);
        }
    }
    out
}

/// How two flattened trees differ: `(path, left, right)` for every path that is not
/// identical on both sides, including paths present on one side only.
pub fn differences(left: &BTreeMap<String, Val>, right: &BTreeMap<String, Val>) -> Vec<Diff> {
    let mut out = Vec::new();
    for (path, value) in left {
        match right.get(path) {
            Some(other) if other.identical(value) => {}
            Some(other) => out.push(Diff {
                path: path.clone(),
                left: Some(value.clone()),
                right: Some(other.clone()),
            }),
            None => out.push(Diff {
                path: path.clone(),
                left: Some(value.clone()),
                right: None,
            }),
        }
    }
    for (path, value) in right {
        if !left.contains_key(path) {
            out.push(Diff {
                path: path.clone(),
                left: None,
                right: Some(value.clone()),
            });
        }
    }
    out
}

/// One difference between two trees.
#[derive(Clone, Debug)]
pub struct Diff {
    /// `/`-separated path.
    pub path: String,
    /// The left value, if present.
    pub left: Option<Val>,
    /// The right value, if present.
    pub right: Option<Val>,
}

impl Diff {
    /// A short rendering for assertion messages.
    pub fn describe(&self) -> String {
        let show = |v: &Option<Val>| match v {
            Some(v) => format!("{v:?}"),
            None => "<absent>".to_owned(),
        };
        format!(
            "{}: {} -> {}",
            self.path,
            show(&self.left),
            show(&self.right)
        )
    }

    /// Render a list of differences as one assertion message.
    pub fn join(diffs: &[Diff]) -> String {
        diffs
            .iter()
            .map(|d| d.describe())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The `m_Name` of an object, when the class has one.
fn name_of(value: &Val) -> Option<String> {
    match value {
        Val::Obj(fields) => fields.iter().find_map(|(n, v)| match (n.as_str(), v) {
            ("m_Name", Val::Str(s)) => Some(s.clone()),
            _ => None,
        }),
        _ => None,
    }
}

/// One object of a bundle, read into a value.
pub struct ReadObject {
    /// Unity class id.
    pub class_id: i32,
    /// Stable identity: the `m_Name` for an asset, else the name of the owning GameObject.
    pub name: String,
    /// Duplicate counter within `(class_id, name)`.
    pub ordinal: usize,
    /// The decoded object.
    pub value: Val,
}

/// The `m_PathID` a component points at through `m_GameObject`, if it has one.
fn game_object_id(value: &Val) -> Option<i64> {
    match value {
        Val::Obj(fields) => fields.iter().find_map(|(n, v)| match (n.as_str(), v) {
            ("m_GameObject", Val::Obj(link)) => {
                link.iter().find_map(|(k, id)| match (k.as_str(), id) {
                    ("m_PathID", Val::Int(id)) if *id != 0 => Some(*id),
                    _ => None,
                })
            }
            _ => None,
        }),
        _ => None,
    }
}

/// Every object of the first SerializedFile, decoded, with a stable identity.
///
/// The two editors assign different path ids to the same fixture source and do not keep
/// the objects in the same order, so an object is identified by its class and its name
/// (plus an ordinal for repeated names), never by its position or path id. A component
/// without an `m_Name` is identified by the name of the GameObject it belongs to, which is
/// what makes two prefabs comparable at all.
pub fn objects(bundle: &Bundle) -> Vec<ReadObject> {
    let mut out = Vec::new();
    let Some(file) = bundle.files().first() else {
        return out;
    };
    let mut decoded: Vec<(i64, i32, Val)> = Vec::new();
    for entry in file.objects() {
        let Ok(value) = file.read_object(entry) else {
            continue;
        };
        decoded.push((entry.path_id, entry.class_id, value));
    }
    let mut owners: BTreeMap<i64, String> = BTreeMap::new();
    for (path_id, class_id, value) in &decoded {
        if *class_id == 1 {
            owners.insert(*path_id, name_of(value).unwrap_or_default());
        }
    }
    let mut seen: BTreeMap<(i32, String), usize> = BTreeMap::new();
    for (_, class_id, value) in decoded {
        let name = match game_object_id(&value).and_then(|id| owners.get(&id).cloned()) {
            Some(owner) => owner,
            None => name_of(&value).unwrap_or_default(),
        };
        let ordinal = seen.entry((class_id, name.clone())).or_default();
        out.push(ReadObject {
            class_id,
            name,
            ordinal: *ordinal,
            value,
        });
        *ordinal += 1;
    }
    out
}

/// Object pairs of two bundles, matched by `(class_id, name, ordinal)`.
pub fn pairs(left: &Bundle, right: &Bundle) -> Vec<(ReadObject, ReadObject)> {
    let mut right_objects = objects(right);
    let mut out = Vec::new();
    for l in objects(left) {
        let found = right_objects
            .iter()
            .position(|r| r.class_id == l.class_id && r.name == l.name && r.ordinal == l.ordinal);
        match found {
            Some(i) => {
                let r = right_objects.remove(i);
                out.push((l, r));
            }
            None => out.push((
                l,
                ReadObject {
                    class_id: 0,
                    name: "<unpaired>".to_owned(),
                    ordinal: 0,
                    value: Val::Obj(Vec::new()),
                },
            )),
        }
    }
    out
}

/// Classes whose values legitimately differ between two builds of the same sources: the
/// AssetBundle table names path ids that each editor assigns at random.
pub const VOLATILE: [i32; 1] = [142];
