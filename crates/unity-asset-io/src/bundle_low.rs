//! Low-level object access: name an object, read it, rename it, and see who points at it.
//!
//! These are the pieces a tool wants before deciding what to change: [`Bundle::iter_objects`] for
//! a flat list, [`Bundle::objects_named`] to find by `m_Name`, [`Bundle::references_of`] to see
//! what would break if an object went away, and [`Bundle::rename_object`] to relabel one.
//!
//! Deletion lives in [`crate::bundle_delete`]; this module only reads and renames.

use crate::bundle::Bundle;
use crate::serialized::{ObjectEntry, ObjectMut};
use crate::value::Val;
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// One object, named the way a bundle holds it: which file, and its path id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectRef {
    /// Index into [`Bundle::files`].
    pub file: usize,
    /// The object's path id inside that file.
    pub path_id: i64,
}

impl Bundle {
    /// Every object of every file, as `(file index, entry)`.
    pub fn iter_objects(&self) -> impl Iterator<Item = (usize, &ObjectEntry)> + '_ {
        self.files()
            .iter()
            .enumerate()
            .flat_map(|(file, serialized)| {
                serialized.objects().iter().map(move |entry| (file, entry))
            })
    }

    /// Every object, with the name it would be referred to by.
    pub fn object_refs(&self) -> Vec<ObjectRef> {
        self.iter_objects()
            .map(|(file, entry)| ObjectRef {
                file,
                path_id: entry.path_id,
            })
            .collect()
    }

    /// Every object of `class_id`, in file and table order.
    pub fn objects_of_class(&self, class_id: i32) -> Vec<ObjectRef> {
        self.iter_objects()
            .filter(|(_, entry)| entry.class_id == class_id)
            .map(|(file, entry)| ObjectRef {
                file,
                path_id: entry.path_id,
            })
            .collect()
    }

    /// Every object whose class is called `name` (`Mesh`, `Texture2D`, ...).
    pub fn objects_of_type(&self, name: &str) -> Vec<ObjectRef> {
        self.iter_objects()
            .filter(|(file, entry)| {
                self.files()
                    .get(*file)
                    .is_some_and(|serialized| serialized.class_name(entry.class_id) == name)
            })
            .map(|(file, entry)| ObjectRef {
                file,
                path_id: entry.path_id,
            })
            .collect()
    }

    /// How many objects of each class the whole bundle holds.
    pub fn class_counts(&self) -> BTreeMap<i32, usize> {
        let mut counts = BTreeMap::new();
        for (_, entry) in self.iter_objects() {
            *counts.entry(entry.class_id).or_insert(0) += 1;
        }
        counts
    }

    /// The name of each streamed resource (`.resS`) node.
    pub fn resource_names(&self) -> Vec<String> {
        self.resources()
            .map(|(node, _)| node.path.clone())
            .collect()
    }

    /// The object a raw `(m_FileID, m_PathID)` pair names, seen from `file`.
    pub fn resolve_pptr(&self, file: usize, file_id: i64, path_id: i64) -> Option<ObjectRef> {
        let externals = externals_of(self, file);
        resolve(file, &externals, file_id, path_id)
    }

    /// An object's fields, for writing them back with [`ObjectMut::set_val`].
    pub fn object_mut(&mut self, id: ObjectRef) -> Option<ObjectMut<'_>> {
        self.file_mut(id.file)?.object_mut(id.path_id)
    }

    /// The object table row for `id`.
    pub fn object_entry(&self, id: ObjectRef) -> Option<&ObjectEntry> {
        self.files()
            .get(id.file)?
            .objects()
            .iter()
            .find(|entry| entry.path_id == id.path_id)
    }

    /// The object's fields, read through its type tree.
    pub fn read_object(&self, id: ObjectRef) -> Result<Val> {
        let serialized = self
            .files()
            .get(id.file)
            .with_context(|| format!("no file {}", id.file))?;
        let entry = serialized
            .objects()
            .iter()
            .find(|entry| entry.path_id == id.path_id)
            .with_context(|| format!("no object {} in file {}", id.path_id, id.file))?;
        serialized.read_object(entry)
    }

    /// The class name Unity uses for the object (`GameObject`, `Mesh`, ...).
    pub fn class_of(&self, id: ObjectRef) -> Option<String> {
        let serialized = self.files().get(id.file)?;
        let entry = serialized
            .objects()
            .iter()
            .find(|entry| entry.path_id == id.path_id)?;
        Some(serialized.class_name(entry.class_id))
    }

    /// The object's `m_Name`, when it has one.
    pub fn name_of(&self, id: ObjectRef) -> Option<String> {
        let serialized = self.files().get(id.file)?;
        let entry = serialized
            .objects()
            .iter()
            .find(|entry| entry.path_id == id.path_id)?;
        serialized.object_name(entry)
    }

    /// Every object whose `m_Name` is `name`.
    ///
    /// A name is not unique: a bundle can hold several `Body` meshes. Matching is exact and
    /// case-sensitive, because the names come from the asset itself.
    pub fn objects_named(&self, name: &str) -> Vec<ObjectRef> {
        let mut found = Vec::new();
        for (file, entry) in self.iter_objects() {
            if let Some(serialized) = self.files().get(file) {
                if serialized.object_name(entry).as_deref() == Some(name) {
                    found.push(ObjectRef {
                        file,
                        path_id: entry.path_id,
                    });
                }
            }
        }
        found
    }

    /// Set an object's `m_Name`. Returns whether anything changed.
    ///
    /// Only objects that already have a string `m_Name` are renamed; changing the name of an
    /// object of a type that has none would mean editing its type tree.
    pub fn rename_object(&mut self, id: ObjectRef, name: &str) -> Result<bool> {
        let current = self.name_of(id).context("the object has no m_Name")?;
        if current == name {
            return Ok(false);
        }
        let serialized = self
            .file_mut(id.file)
            .with_context(|| format!("no file {}", id.file))?;
        let mut object = serialized
            .object_mut(id.path_id)
            .with_context(|| format!("no object {} in file {}", id.path_id, id.file))?;
        let mut value = object.read_val()?;
        if !value.set("m_Name", Val::Str(name.to_string())) {
            anyhow::bail!("the object has no m_Name");
        }
        object.set_val(&value)?;
        Ok(true)
    }

    /// The objects that hold a `PPtr` naming `id`.
    ///
    /// The list is what a tool needs before deleting or moving an object: every entry here would
    /// be pointing at nothing afterwards. An object can appear once, however many fields point
    /// at `id`.
    pub fn references_of(&self, id: ObjectRef) -> Vec<ObjectRef> {
        let mut holders = Vec::new();
        for (file, serialized) in self.files().iter().enumerate() {
            let externals = externals_of(self, file);
            for entry in serialized.objects() {
                let Ok(value) = serialized.read_object(entry) else {
                    continue;
                };
                if points_at(&value, file, &externals, id) {
                    let holder = ObjectRef {
                        file,
                        path_id: entry.path_id,
                    };
                    if !holders.contains(&holder) {
                        holders.push(holder);
                    }
                }
            }
        }
        holders
    }

    /// The `PPtr`s one object holds, as `(file, path_id)` pairs in the order they appear.
    ///
    /// Pointers into a file outside the bundle are named by their target file's index in
    /// [`Bundle::files`] only when the external resolves to a file in the bundle; the others are
    /// skipped.
    pub fn pointers_of(&self, id: ObjectRef) -> Vec<ObjectRef> {
        let Some(serialized) = self.files().get(id.file) else {
            return Vec::new();
        };
        let Some(entry) = serialized
            .objects()
            .iter()
            .find(|entry| entry.path_id == id.path_id)
        else {
            return Vec::new();
        };
        let externals = externals_of(self, id.file);
        let mut out = Vec::new();
        let Ok(value) = serialized.read_object(entry) else {
            return Vec::new();
        };
        collect_pointers(&value, id.file, &externals, &mut out);
        out
    }
}

/// Where `m_FileID` points, per file: the bundle index of each external that is in the bundle.
fn externals_of(bundle: &Bundle, file: usize) -> Vec<Option<usize>> {
    let Some(serialized) = bundle.files().get(file) else {
        return Vec::new();
    };
    serialized
        .externals()
        .iter()
        .map(|external| {
            bundle
                .files()
                .iter()
                .position(|candidate| external.path.ends_with(candidate.node_name()))
        })
        .collect()
}

/// The object a `PPtr` names, resolved the way Unity does.
fn resolve(
    from_file: usize,
    externals: &[Option<usize>],
    file_id: i64,
    path_id: i64,
) -> Option<ObjectRef> {
    let file = if file_id == 0 {
        from_file
    } else {
        let index = usize::try_from(file_id.checked_sub(1)?).ok()?;
        externals.get(index).copied().flatten()?
    };
    Some(ObjectRef { file, path_id })
}

/// Whether `value` holds a `PPtr` that names `id`.
fn points_at(value: &Val, from_file: usize, externals: &[Option<usize>], id: ObjectRef) -> bool {
    match value {
        Val::Obj(fields) => {
            if let Some((file_id, path_id)) = reference_of(fields) {
                if resolve(from_file, externals, file_id, path_id) == Some(id) {
                    return true;
                }
            }
            fields
                .iter()
                .any(|(_, field)| points_at(field, from_file, externals, id))
        }
        Val::Arr(items) => items
            .iter()
            .any(|item| points_at(item, from_file, externals, id)),
        _ => false,
    }
}

/// Collect every `PPtr` inside `value`.
fn collect_pointers(
    value: &Val,
    from_file: usize,
    externals: &[Option<usize>],
    out: &mut Vec<ObjectRef>,
) {
    match value {
        Val::Obj(fields) => {
            if let Some((file_id, path_id)) = reference_of(fields) {
                if let Some(target) = resolve(from_file, externals, file_id, path_id) {
                    out.push(target);
                }
                // A pointer is a leaf: its ids are numbers, not further pointers.
                return;
            }
            for (_, field) in fields {
                collect_pointers(field, from_file, externals, out);
            }
        }
        Val::Arr(items) => {
            for item in items {
                collect_pointers(item, from_file, externals, out);
            }
        }
        _ => {}
    }
}

/// The raw `(m_FileID, m_PathID)` of a `PPtr`, when `fields` is one.
fn reference_of(fields: &[(String, Val)]) -> Option<(i64, i64)> {
    let mut file = None;
    let mut path_id = None;
    for (name, value) in fields {
        match name.as_str() {
            "m_FileID" => file = integer(value),
            "m_PathID" => path_id = integer(value),
            _ => {}
        }
    }
    Some((file?, path_id?))
}

/// The integer a `Val` holds, if it holds one.
fn integer(value: &Val) -> Option<i64> {
    match value {
        Val::Int(v) => Some(*v),
        Val::UInt(v) => i64::try_from(*v).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pptr(file: i64, path_id: i64) -> Val {
        Val::Obj(vec![
            ("m_FileID".to_string(), Val::Int(file)),
            ("m_PathID".to_string(), Val::Int(path_id)),
        ])
    }

    fn object(name: &str, children: Vec<Val>) -> Val {
        Val::Obj(vec![
            ("m_Name".to_string(), Val::Str(name.to_string())),
            ("m_Children".to_string(), Val::Arr(children)),
        ])
    }

    #[test]
    fn a_pointer_names_the_object_it_resolves_to() {
        let value = object("x", vec![pptr(0, 7)]);
        let target = ObjectRef {
            file: 2,
            path_id: 7,
        };

        assert!(points_at(&value, 2, &[], target));
        assert!(!points_at(&value, 1, &[], target));
    }

    #[test]
    fn an_external_pointer_resolves_through_the_externals_list() {
        let value = object("x", vec![pptr(1, 7)]);
        let target = ObjectRef {
            file: 3,
            path_id: 7,
        };

        assert!(points_at(&value, 0, &[Some(3)], target));
        assert!(!points_at(&value, 0, &[None], target));
        assert!(!points_at(&value, 0, &[], target));
    }

    #[test]
    fn every_pointer_is_collected_in_order() {
        let value = object("x", vec![pptr(0, 1), pptr(0, 2)]);
        let mut out = Vec::new();
        collect_pointers(&value, 4, &[], &mut out);

        assert_eq!(
            out,
            vec![
                ObjectRef {
                    file: 4,
                    path_id: 1
                },
                ObjectRef {
                    file: 4,
                    path_id: 2
                }
            ]
        );
    }

    #[test]
    fn an_object_without_a_name_is_not_found_by_name() {
        let value = object("Body", vec![]);
        assert_eq!(
            reference_of(&[
                ("m_FileID".into(), Val::Int(0)),
                ("m_PathID".into(), Val::Int(1))
            ]),
            Some((0, 1))
        );
        assert_eq!(reference_of(&[("m_Name".into(), value)]), None);
        assert_eq!(integer(&Val::UInt(9)), Some(9));
        assert_eq!(integer(&Val::F32(9.0)), None);
    }
}
