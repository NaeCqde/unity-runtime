//! Verifying a bundle against a target version without converting it (`retarget-check`).
//!
//! Three things are compared: the UnityFS container (format version, `0x200` padding flag),
//! the SerializedFile headers (format version, engine string), the type table (the measured
//! old type hash, which encodes the `serializedVersion` of every node), and every object's
//! field tree (encoded into the target's measured type tree; a missing or extra field, or a
//! field of the wrong type, makes that fail).

use crate::rules;
use crate::trees;
use crate::version::Version;
use serde_json::{json, Value};
use unity_asset_io::{Bundle, Writer};

/// One mismatch.
#[derive(Clone, Debug)]
pub struct Problem {
    /// Class name, or the pseudo-class `(container)` / `(header)` / `(type table)`.
    pub class: String,
    /// Unity class id, `-1` for header problems.
    pub class_id: i32,
    /// Object path id, `0` for header and type problems.
    pub path_id: i64,
    /// What does not match.
    pub problem: String,
}

/// The result of a check.
#[derive(Clone, Debug)]
pub struct CheckSummary {
    /// Target version.
    pub at: Version,
    /// No mismatch at all.
    pub ok: bool,
    /// Objects that encoded into the target tree.
    pub checked: usize,
    /// Objects skipped because the target tree of their class was not measured.
    pub skipped: usize,
    /// The mismatches.
    pub problems: Vec<Problem>,
}

impl CheckSummary {
    fn new(at: Version) -> CheckSummary {
        CheckSummary {
            at,
            ok: true,
            checked: 0,
            skipped: 0,
            problems: Vec::new(),
        }
    }

    fn fail(&mut self, class: impl Into<String>, class_id: i32, path_id: i64, problem: String) {
        self.ok = false;
        self.problems.push(Problem {
            class: class.into(),
            class_id,
            path_id,
            problem,
        });
    }

    /// The summary as JSON.
    pub fn to_json(&self) -> Value {
        let problems: Vec<Value> = self
            .problems
            .iter()
            .map(|p| {
                json!({
                    "class": p.class, "classId": p.class_id,
                    "pathId": p.path_id, "problem": p.problem,
                })
            })
            .collect();
        json!({
            "at": self.at.label(),
            "ok": self.ok,
            "checked": self.checked,
            "skipped": self.skipped,
            "problems": problems,
        })
    }
}

/// Check `bundle` against `at`.
pub fn check(bundle: &Bundle, at: Version) -> CheckSummary {
    let mut out = CheckSummary::new(at);
    let header = bundle.header();
    if header.version != at.bundle_format() {
        out.fail(
            "(container)",
            -1,
            0,
            format!(
                "UnityFS format {} but {} writes {}",
                header.version,
                at.label(),
                at.bundle_format()
            ),
        );
    }
    let padded = header.flags & 0x200 != 0;
    if padded != at.pads_data() {
        out.fail(
            "(container)",
            -1,
            0,
            format!(
                "flag 0x200 = {padded} but {} {} it",
                at.label(),
                if at.pads_data() { "sets" } else { "clears" }
            ),
        );
    }
    for (index, file) in bundle.files().iter().enumerate() {
        if file.version() != at.serialized_version() {
            out.fail(
                "(header)",
                -1,
                0,
                format!(
                    "file {index}: SerializedFile version {} but {} writes {}",
                    file.version(),
                    at.label(),
                    at.serialized_version()
                ),
            );
        }
        if !file.unity_version().starts_with(&at.label()[..4]) {
            out.fail(
                "(header)",
                -1,
                0,
                format!(
                    "file {index}: unityVersion `{}` is not a {} stream",
                    file.unity_version(),
                    at.label()
                ),
            );
        }
        check_types(index, file, at, &mut out);
        for obj in file.objects() {
            let name = file.class_name(obj.class_id);
            if rules::unconvertible(obj.class_id).is_some() {
                out.skipped += 1;
                continue;
            }
            let Some(snapshot) = trees::snapshot(at, obj.class_id) else {
                out.skipped += 1;
                continue;
            };
            let tree = match snapshot.tree(at) {
                Ok(tree) => tree,
                Err(e) => {
                    out.fail(name, obj.class_id, obj.path_id, format!("snapshot: {e}"));
                    continue;
                }
            };
            let value = match file.read_object(obj) {
                Ok(value) => value,
                Err(e) => {
                    out.fail(
                        name,
                        obj.class_id,
                        obj.path_id,
                        format!("unreadable in the source tree: {e}"),
                    );
                    continue;
                }
            };
            let mut w = Writer::new();
            match tree.write_root(&mut w, &value) {
                Ok(()) => out.checked += 1,
                Err(e) => out.fail(name, obj.class_id, obj.path_id, format!("{e}")),
            }
        }
    }
    out
}

fn check_types(
    index: usize,
    file: &unity_asset_io::SerializedFile,
    at: Version,
    out: &mut CheckSummary,
) {
    for t in file.types() {
        if rules::unconvertible(t.class_id).is_some() {
            continue;
        }
        let Some(snapshot) = trees::snapshot(at, t.class_id) else {
            continue;
        };
        if t.old_type_hash != snapshot.old_type_hash {
            let name = file.class_name(t.class_id);
            let hash: String = t.old_type_hash.iter().map(|b| format!("{b:02x}")).collect();
            let want: String = snapshot
                .old_type_hash
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            out.fail(
                "(type table)",
                t.class_id,
                0,
                format!(
                    "file {index}: {name} hash {hash} but {} writes {want} (node serializedVersion or field layout differs)",
                    at.label()
                ),
            );
        }
    }
}

/// Check a bundle held in memory (used by the retarget self-check).
pub fn check_bytes(bytes: &[u8], at: Version) -> anyhow::Result<CheckSummary> {
    let bundle = Bundle::from_bytes(bytes)?;
    Ok(check(&bundle, at))
}
